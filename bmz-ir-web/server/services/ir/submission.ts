import { randomUUID } from 'node:crypto'
import { and, desc, eq, inArray, ne, or, sql, type SQL } from 'drizzle-orm'
import type { BatchItem } from 'drizzle-orm/batch'
import { type AnySQLiteColumn, SQLiteSyncDialect } from 'drizzle-orm/sqlite-core'
import { db, schema } from 'hub:db'
import { deletedScoreTombstones } from '../../db/schema'
import {
  isDeletedScoreTriggerError,
  isScoreHistoryRevisionMismatch,
  isUniqueConstraintError,
} from '../../utils/db_errors'
import { assertCanSubmit, assertCanWriteScore } from '../moderation/enforcement'
import { assertSupportedClientVersion } from './client_version'
import { assertIdempotentSubmission } from './idempotency'
import { fillMissingMetadata } from './metadata'
import type {
  IrChartLnProfile,
  IrDoubleOption,
  IrRankingScope,
  IrRuleMode,
  IrScoreSubmission,
  IrSubmitResponse,
  IrVerificationStatus,
  LnScorePolicy,
} from '../../../shared/types/ir'

import {
  CLEAR_RANK,
  LOCAL_BACKFILL_SOURCE,
  MAX_LOCAL_BACKFILL_DELETE_BATCH_SIZE,
  type BestScoreCandidate,
  type BestScoreKey,
  type BestScoreRow,
  type ScoreSubmissionMetadata,
  IrBackfillCleanupError,
  IrDeletedScoreSubmissionError,
  IrEvidenceValidationError,
  IrScoreDeleteConflictError,
  IrScoreNotFoundError,
  type IrRequestUser,
  LEGACY_AUTO_SCRATCH_REJECTION,
  type LocalBackfillDeleteResult,
  type ScoreAttestationPayload,
  type SelfChartScoreDeleteScope,
  type SelfScoreDeleteResult,
  isLegacyAutoScratchScore,
  judgeTotal,
  normalizeDoubleOption,
  playedAtDate,
  scoreSubmissionMetadata,
} from './common'
import {
  bestRowsFromHistory,
  getRanking,
  getRankingWithPreviousRank,
  rowToBestScoreRow,
} from './ranking'
import {
  resolveVerification,
  stableStringify,
  verificationStatusForSignedSubmission,
} from './verification'

export async function attestScore(
  user: IrRequestUser,
  scoreId: string,
  payload: ScoreAttestationPayload,
): Promise<{ score_id: string; verification: IrVerificationStatus }> {
  if (payload.score_id !== scoreId) {
    throw new IrEvidenceValidationError('score_id does not match the request path')
  }
  await assertCanWriteScore(user.id, scoreId)
  const attestationVerification = await resolveVerification(user.id, payload)
  if (attestationVerification === 'unverified') {
    throw new IrEvidenceValidationError('score attestation evidence is required')
  }

  const score = await db.query.scores.findFirst({
    columns: { evidence: true, playOptions: true },
    where: and(eq(schema.scores.id, scoreId), eq(schema.scores.playerId, user.id)),
  })
  if (!score) {
    throw new IrScoreNotFoundError('score not found')
  }

  const verification = verificationStatusForSignedSubmission({ play_options: score.playOptions })
  const evidence = { ...score.evidence, attestation: payload.evidence }
  await db.batch([
    db
      .update(schema.scores)
      .set({ evidence, verification })
      .where(and(eq(schema.scores.id, scoreId), eq(schema.scores.playerId, user.id))),
    db
      .update(schema.bestScores)
      .set({ verification, updatedAt: new Date() })
      .where(and(eq(schema.bestScores.scoreId, scoreId), eq(schema.bestScores.playerId, user.id))),
  ])
  return { score_id: scoreId, verification }
}

export async function submitScore(
  user: IrRequestUser,
  payload: IrScoreSubmission,
  rankingScopes: IrRankingScope[],
  rankingLimit: number,
): Promise<IrSubmitResponse> {
  const { doubleOption, appliedDoubleOption, sourceKind } = scoreSubmissionMetadata(
    payload.play_options,
  )
  // Kept as history, but never a best or a ranking entry. Old clients ignore
  // `accepted`, so they finish the job instead of retrying it.
  const legacyAutoScratch = isLegacyAutoScratchScore(doubleOption, sourceKind, payload.play_options)

  // ユーザー・譜面の状態は idempotency key の確認より先に判定する。BAN・ブロック前に
  // 保存済みのスコアを再送しても、成功応答やランキングを返さない。
  await assertCanSubmit(user.id, [payload.chart.sha256])

  // 本人がWebから明示的に削除した投稿キーは再送で復活させない。
  if (await isDeletedScoreIdempotencyKey(user.id, payload.idempotency_key)) {
    throw new IrDeletedScoreSubmissionError('This score was previously deleted by the player')
  }

  // 同一 idempotency key の再送は、投稿時のバージョンや evidence 形式が古くても
  // 保存済み score を成功として返す。初回送信の検証・保存には到達させない。
  const existing = await findIdempotentScore(user.id, payload.idempotency_key)
  if (existing) {
    assertIdempotentSubmission(existing, user.id, payload)
    let previousBestExScore: number | null | undefined
    try {
      previousBestExScore = await fetchPreviousBestExScoreExcluding(user.id, payload, existing.id)
    } catch (error) {
      console.error('failed to rebuild previous IR rank for idempotent score', error)
    }
    const rankings = await submissionRankings(
      user,
      payload,
      rankingScopes,
      rankingLimit,
      doubleOption,
      previousBestExScore,
    )
    return idempotentScoreResponse(existing, rankings)
  }

  await assertSupportedClientVersion(payload.client)
  const verification = await resolveVerification(user.id, payload)
  await upsertChart(payload, doubleOption)

  const scoreId = randomUUID()
  // best 更新と同一 batch で atomic に書くため、DB default に任せず
  // アプリ側で受信時刻を確定させる。
  const serverReceivedAt = new Date()
  const scoreInsert = buildScoreInsert(user.id, payload, {
    metadata: { doubleOption, appliedDoubleOption, sourceKind },
    verification,
    scoreId,
    serverReceivedAt,
    legacyAutoScratch,
  })
  const candidate = bestScoreCandidate(scoreInsert)
  const score = { id: scoreId, serverReceivedAt }
  const previousBestQuery = selectPreviousBest(user.id, payload)
  const best = bestScoreUpsert(user.id, payload, scoreId, verification, candidate)
  let previous: Awaited<typeof previousBestQuery>[number] | undefined
  let updated: typeof previous
  try {
    // The response and the writes must use the same previous best under concurrent submissions.
    if (legacyAutoScratch) {
      const [before] = await db.batch([
        previousBestQuery,
        db.insert(schema.scores).values(scoreInsert),
      ])
      previous = before[0]
    } else {
      const [before, , after] = await db.batch([
        previousBestQuery,
        db.insert(schema.scores).values(scoreInsert),
        best,
      ])
      previous = before[0]
      updated = after[0]
    }
  } catch (error) {
    if (isDeletedScoreTriggerError(error)) {
      throw new IrDeletedScoreSubmissionError('This score was previously deleted by the player')
    }
    if (!isUniqueConstraintError(error)) {
      throw error
    }
    // 初回送信が同時に確定した競合。既存 score を返すだけにして、
    // 再送 payload で best score を再計算・上書きしない。
    const existing = await findIdempotentScore(user.id, payload.idempotency_key)
    if (!existing) {
      throw new Error('failed to insert score', { cause: error })
    }
    assertIdempotentSubmission(existing, user.id, payload)
    let previousBestExScore: number | null | undefined
    try {
      previousBestExScore = await fetchPreviousBestExScoreExcluding(user.id, payload, existing.id)
    } catch (rankingError) {
      console.error('failed to rebuild previous IR rank after concurrent submission', rankingError)
    }
    const rankings = await submissionRankings(
      user,
      payload,
      rankingScopes,
      rankingLimit,
      doubleOption,
      previousBestExScore,
    )
    return idempotentScoreResponse(existing, rankings)
  }
  const previousBest = previous
    ? {
        clear_type: previous.clear_type,
        ex_score: previous.ex_score,
        max_combo: previous.max_combo,
        min_bp: previous.min_bp,
        min_cb: previous.min_cb,
      }
    : null

  const rankings = await submissionRankings(
    user,
    payload,
    rankingScopes,
    rankingLimit,
    doubleOption,
    previousBest?.ex_score ?? null,
  )

  return {
    accepted: !legacyAutoScratch,
    score_id: score.id,
    ...bestScoreChanges(previous, updated),
    server_received_at: score.serverReceivedAt.toISOString(),
    previous_best: previousBest,
    rankings: Object.keys(rankings).length > 0 ? rankings : undefined,
  }
}

async function submissionRankings(
  user: IrRequestUser,
  payload: IrScoreSubmission,
  rankingScopes: IrRankingScope[],
  rankingLimit: number,
  doubleOption: IrDoubleOption,
  previousBestExScore: number | null | undefined,
): Promise<NonNullable<IrSubmitResponse['rankings']>> {
  const rankings: NonNullable<IrSubmitResponse['rankings']> = {}
  for (const scope of rankingScopes) {
    try {
      const query = {
        scope,
        limit: rankingLimit,
        offset: 0,
        lnPolicy: payload.rule.ln_policy,
        doubleOption,
        ruleMode: payload.rule.rule_mode,
        scoring: payload.rule.scoring,
      }
      if (previousBestExScore === undefined) {
        rankings[scope] = {
          succeeded: true,
          data: await getRanking(user, payload.chart.sha256, query),
        }
      } else {
        const result = await getRankingWithPreviousRank(
          user,
          payload.chart.sha256,
          query,
          previousBestExScore,
        )
        rankings[scope] = {
          succeeded: true,
          previous_rank: result.previousRank,
          data: result.data,
        }
      }
    } catch (error) {
      rankings[scope] = {
        succeeded: false,
        error: error instanceof Error ? error.message : 'ranking failed',
      }
    }
  }
  return rankings
}

/**
 * 古い local_backfill 行を本人だけが削除するための保守API。
 *
 * score_history の再importで正しい metadata を持つ行を作り直す用途に限定し、
 * 通常プレイや別プレイヤーのscoreを削除できないようにする。
 */
export async function deleteLocalBackfillScores(
  user: IrRequestUser,
  requestedScoreIds: string[],
): Promise<LocalBackfillDeleteResult> {
  const scoreIds = [...new Set(requestedScoreIds.map((id) => id.trim()).filter(Boolean))]
  if (scoreIds.length === 0) {
    throw new IrBackfillCleanupError('score_ids must not be empty')
  }
  if (scoreIds.length > MAX_LOCAL_BACKFILL_DELETE_BATCH_SIZE) {
    throw new IrBackfillCleanupError(
      `score_ids must contain at most ${MAX_LOCAL_BACKFILL_DELETE_BATCH_SIZE} entries`,
    )
  }

  for (let attempt = 0; attempt < 3; attempt += 1) {
    const profile = await db.query.profiles.findFirst({
      columns: { scoreHistoryRevision: true },
      where: eq(schema.profiles.id, user.id),
    })
    if (!profile) throw new IrBackfillCleanupError('profile no longer exists')
    try {
      return await deleteLocalBackfillSnapshot(user.id, scoreIds, profile.scoreHistoryRevision)
    } catch (error) {
      if (!isScoreHistoryRevisionMismatch(error)) throw error
    }
  }
  throw new IrBackfillCleanupError('score history changed during cleanup; retry the request')
}

async function deleteLocalBackfillSnapshot(
  playerId: string,
  scoreIds: string[],
  revision: number,
): Promise<LocalBackfillDeleteResult> {
  const rows = await db
    .select({
      id: schema.scores.id,
      chart_sha256: schema.scores.chartSha256,
      ln_policy: schema.scores.lnPolicy,
      double_option: schema.scores.doubleOption,
      rule_mode: schema.scores.ruleMode,
      scoring: schema.scores.scoring,
      play_options: schema.scores.playOptions,
    })
    .from(schema.scores)
    .where(and(eq(schema.scores.playerId, playerId), inArray(schema.scores.id, scoreIds)))

  const foundIds = new Set(rows.map((row) => row.id))
  const { localBackfillRows, retainedScoreIds } = partitionLocalBackfillRows(rows)
  const deletedScoreIds = localBackfillRows.map((row) => row.id)
  if (deletedScoreIds.length === 0) {
    return {
      deleted_score_ids: [],
      missing_score_ids: scoreIds.filter((id) => !foundIds.has(id)),
      retained_score_ids: retainedScoreIds,
    }
  }
  const affectedKeys = uniqueBestScoreKeys(localBackfillRows)
  const affectedConditions = affectedKeys.map(bestScoreKeyCondition)
  const affectedWhere = and(eq(schema.bestScores.playerId, playerId), or(...affectedConditions))
  const remainingWhere = and(
    eq(schema.scores.playerId, playerId),
    eq(schema.scores.accepted, true),
    or(...affectedKeys.map(scoreHistoryKeyCondition)),
  )

  const deletedScoreIdSet = new Set(deletedScoreIds)
  const remainingRows = await db
    .select({
      id: schema.scores.id,
      player_id: schema.scores.playerId,
      chart_sha256: schema.scores.chartSha256,
      ex_score: schema.scores.exScore,
      clear_type: schema.scores.clearType,
      clear_rank: schema.scores.clearRank,
      max_combo: schema.scores.maxCombo,
      min_bp: schema.scores.minBp,
      min_cb: schema.scores.minCb,
      device_type: schema.scores.deviceType,
      gauge: schema.scores.gauge,
      ln_policy: schema.scores.lnPolicy,
      effective_ln_mode: schema.scores.effectiveLnMode,
      double_option: schema.scores.doubleOption,
      rule_mode: schema.scores.ruleMode,
      scoring: schema.scores.scoring,
      played_at: schema.scores.playedAt,
      server_received_at: schema.scores.serverReceivedAt,
      verification: schema.scores.verification,
    })
    .from(schema.scores)
    .where(remainingWhere)

  const rebuilt = bestRowsFromHistory(
    remainingRows
      .filter((row) => !deletedScoreIdSet.has(row.id))
      .map((row) => ({ ...rowToBestScoreRow({ ...row, score_id: row.id }), id: row.id })),
  )
  const updatedAt = new Date()
  const profiles = schema.profiles
  const statements = [
    // Score writes advance the revision inside their own transaction. A stale
    // snapshot fails the NOT NULL constraint and rolls back the entire D1 batch.
    db
      .update(profiles)
      .set({
        scoreHistoryRevision: sql`case when ${profiles.scoreHistoryRevision} = ${revision}
          then ${profiles.scoreHistoryRevision} else null end`,
      })
      .where(eq(profiles.id, playerId)),
    db.delete(schema.bestScores).where(affectedWhere),
    db
      .delete(schema.scores)
      .where(and(eq(schema.scores.playerId, playerId), inArray(schema.scores.id, deletedScoreIds))),
    ...rebuilt.map((row) =>
      db.insert(schema.bestScores).values({
        id: randomUUID(),
        playerId: row.player_id,
        chartSha256: row.chart_sha256,
        scoreId: row.score_id,
        bestExScoreId: row.best_ex_score_id,
        bestClearScoreId: row.best_clear_score_id,
        bestMaxComboScoreId: row.best_max_combo_score_id,
        bestMinBpScoreId: row.best_min_bp_score_id,
        bestMinCbScoreId: row.best_min_cb_score_id,
        exScore: row.ex_score,
        clearType: row.clear_type,
        clearRank: row.clear_rank,
        maxCombo: row.max_combo,
        minBp: row.min_bp,
        minCb: row.min_cb,
        deviceType: row.device_type,
        doubleOption: row.double_option,
        gauge: row.gauge,
        lnPolicy: row.ln_policy,
        effectiveLnMode: row.effective_ln_mode,
        ruleMode: row.rule_mode,
        scoring: row.scoring,
        playedAt: row.played_at ? new Date(row.played_at) : null,
        serverReceivedAt: row.server_received_at,
        // Attestation does not invalidate the history snapshot. Read its latest value here.
        verification: sql`(${db
          .select({ verification: schema.scores.verification })
          .from(schema.scores)
          .where(eq(schema.scores.id, row.score_id))})`,
        updatedAt,
      }),
    ),
  ] as [BatchItem<'sqlite'>, ...BatchItem<'sqlite'>[]]
  await db.batch(statements)

  return {
    deleted_score_ids: deletedScoreIds,
    missing_score_ids: scoreIds.filter((id) => !foundIds.has(id)),
    retained_score_ids: retainedScoreIds,
  }
}

/**
 * 本人による単一スコア（score_id）の明示的削除。
 * 削除した投稿キーの tombstone を原子的に記録し、残存 accepted 履歴から独立した各 BEST を再計算する。
 */
export async function deleteSelfScoreById(
  user: IrRequestUser,
  requestedScoreId: string,
): Promise<SelfScoreDeleteResult> {
  const scoreId = requestedScoreId.trim()
  if (!scoreId) {
    throw new IrScoreNotFoundError('score not found')
  }
  for (let attempt = 0; attempt < 3; attempt += 1) {
    const profile = await db.query.profiles.findFirst({
      columns: { scoreHistoryRevision: true },
      where: eq(schema.profiles.id, user.id),
    })
    if (!profile) {
      throw new IrScoreDeleteConflictError('profile no longer exists')
    }
    try {
      return await deleteSelfScoreByIdSnapshot(user.id, scoreId, profile.scoreHistoryRevision)
    } catch (error) {
      if (!isScoreHistoryRevisionMismatch(error)) throw error
    }
  }
  throw new IrScoreDeleteConflictError('score history changed during deletion; retry the request')
}

async function deleteSelfScoreByIdSnapshot(
  playerId: string,
  scoreId: string,
  revision: number,
): Promise<SelfScoreDeleteResult> {
  const [target] = await db
    .select({
      id: schema.scores.id,
      idempotency_key: schema.scores.idempotencyKey,
      chart_sha256: schema.scores.chartSha256,
      ln_policy: schema.scores.lnPolicy,
      double_option: schema.scores.doubleOption,
      rule_mode: schema.scores.ruleMode,
      scoring: schema.scores.scoring,
    })
    .from(schema.scores)
    .where(and(eq(schema.scores.playerId, playerId), eq(schema.scores.id, scoreId)))
    .limit(1)

  if (!target) {
    throw new IrScoreNotFoundError('score not found')
  }

  const key: BestScoreKey = {
    chartSha256: target.chart_sha256,
    lnPolicy: target.ln_policy as LnScorePolicy,
    doubleOption: target.double_option,
    ruleMode: target.rule_mode,
    scoring: target.scoring as 'bms_ex_score_v1',
  }
  const affectedWhere = and(eq(schema.bestScores.playerId, playerId), bestScoreKeyCondition(key))
  const remainingWhere = and(
    eq(schema.scores.playerId, playerId),
    eq(schema.scores.accepted, true),
    scoreHistoryKeyCondition(key),
  )

  const remainingRows = await db
    .select({
      id: schema.scores.id,
      player_id: schema.scores.playerId,
      chart_sha256: schema.scores.chartSha256,
      ex_score: schema.scores.exScore,
      clear_type: schema.scores.clearType,
      clear_rank: schema.scores.clearRank,
      max_combo: schema.scores.maxCombo,
      min_bp: schema.scores.minBp,
      min_cb: schema.scores.minCb,
      device_type: schema.scores.deviceType,
      gauge: schema.scores.gauge,
      ln_policy: schema.scores.lnPolicy,
      effective_ln_mode: schema.scores.effectiveLnMode,
      double_option: schema.scores.doubleOption,
      rule_mode: schema.scores.ruleMode,
      scoring: schema.scores.scoring,
      played_at: schema.scores.playedAt,
      server_received_at: schema.scores.serverReceivedAt,
      verification: schema.scores.verification,
    })
    .from(schema.scores)
    .where(remainingWhere)

  const rebuilt = bestRowsFromHistory(
    remainingRows
      .filter((row) => row.id !== target.id)
      .map((row) => ({ ...rowToBestScoreRow({ ...row, score_id: row.id }), id: row.id })),
  )
  const now = new Date()
  const profiles = schema.profiles
  const statements: BatchItem<'sqlite'>[] = [
    db
      .update(profiles)
      .set({
        scoreHistoryRevision: sql`case when ${profiles.scoreHistoryRevision} = ${revision}
          then ${profiles.scoreHistoryRevision} else null end`,
      })
      .where(eq(profiles.id, playerId)),
  ]
  if (target.idempotency_key) {
    statements.push(
      db
        .insert(deletedScoreTombstones)
        .values({
          playerId,
          idempotencyKey: target.idempotency_key,
          deletedAt: now,
        })
        .onConflictDoNothing(),
    )
  }
  statements.push(
    db.delete(schema.bestScores).where(affectedWhere),
    db
      .delete(schema.scores)
      .where(and(eq(schema.scores.playerId, playerId), eq(schema.scores.id, target.id))),
    ...rebuilt.map((row) => buildRebuiltBestScoreInsert(row, now)),
  )

  await db.batch(statements as [BatchItem<'sqlite'>, ...BatchItem<'sqlite'>[]])

  return {
    deleted_count: 1,
    deleted_score_ids: [target.id],
    chart_sha256: target.chart_sha256,
  }
}

function selectHistoryRevision(playerId: string) {
  return db
    .select({ revision: schema.profiles.scoreHistoryRevision })
    .from(schema.profiles)
    .where(eq(schema.profiles.id, playerId))
}

/**
 * 本人による譜面単位（明示的単一区分 or 全区分）のスコア一括削除。
 * 大量履歴でも D1 の bind 上限（100）を超えないよう、集合単位の SQL で tombstone 記録と削除を原子的に実行する。
 */
export async function deleteSelfChartScores(
  user: IrRequestUser,
  chartSha256: string,
  scope: SelfChartScoreDeleteScope,
  revision: number,
): Promise<SelfScoreDeleteResult> {
  const playerId = user.id
  const scoreWhere =
    scope.scope === 'all_buckets'
      ? and(eq(schema.scores.playerId, playerId), eq(schema.scores.chartSha256, chartSha256))
      : and(
          eq(schema.scores.playerId, playerId),
          eq(schema.scores.chartSha256, chartSha256),
          eq(schema.scores.lnPolicy, scope.ln_policy),
          eq(schema.scores.doubleOption, scope.double_option),
          eq(schema.scores.ruleMode, scope.rule_mode),
          eq(schema.scores.scoring, scope.scoring),
        )

  const bestWhere =
    scope.scope === 'all_buckets'
      ? and(
          eq(schema.bestScores.playerId, playerId),
          eq(schema.bestScores.chartSha256, chartSha256),
        )
      : and(
          eq(schema.bestScores.playerId, playerId),
          eq(schema.bestScores.chartSha256, chartSha256),
          eq(schema.bestScores.lnPolicy, scope.ln_policy),
          eq(schema.bestScores.doubleOption, scope.double_option),
          eq(schema.bestScores.ruleMode, scope.rule_mode),
          eq(schema.bestScores.scoring, scope.scoring),
        )

  const [countRow] = await db
    .select({
      total: sql<number>`count(*)`,
      revision: sql<number>`(${selectHistoryRevision(playerId)})`,
    })
    .from(schema.scores)
    .where(scoreWhere)
  if (countRow?.revision !== revision) {
    throw new IrScoreDeleteConflictError('score history changed since confirmation')
  }
  const deletedCount = Number(countRow.total)
  if (deletedCount === 0) return { deleted_count: 0, chart_sha256: chartSha256 }

  const profiles = schema.profiles
  // D1 batch requires a bindable query builder. Use the exact deletion predicate
  // so that only keys belonging to the selected scope are retired.
  const insertTombstones = db
    .insert(deletedScoreTombstones)
    .select(
      db
        .select({
          playerId: schema.scores.playerId,
          idempotencyKey: schema.scores.idempotencyKey,
          deletedAt: sql<number>`${Date.now()}`.as('deleted_at'),
        })
        .from(schema.scores)
        .where(and(scoreWhere, ne(schema.scores.idempotencyKey, ''))),
    )
    .onConflictDoNothing()

  const statements = [
    db
      .update(profiles)
      .set({
        scoreHistoryRevision: sql`case when ${profiles.scoreHistoryRevision} = ${revision}
          then ${profiles.scoreHistoryRevision} else null end`,
      })
      .where(eq(profiles.id, playerId)),
    insertTombstones,
    db.delete(schema.bestScores).where(bestWhere),
    db.delete(schema.scores).where(scoreWhere),
  ] as [BatchItem<'sqlite'>, ...BatchItem<'sqlite'>[]]

  try {
    await db.batch(statements)
  } catch (error) {
    if (!isScoreHistoryRevisionMismatch(error)) throw error
    // Never retry with a revision the player did not confirm.
    throw new IrScoreDeleteConflictError('score history changed since confirmation')
  }
  return { deleted_count: deletedCount, chart_sha256: chartSha256 }
}

function buildRebuiltBestScoreInsert(row: BestScoreRow, updatedAt: Date) {
  return db.insert(schema.bestScores).values({
    id: randomUUID(),
    playerId: row.player_id,
    chartSha256: row.chart_sha256,
    scoreId: row.score_id,
    bestExScoreId: row.best_ex_score_id,
    bestClearScoreId: row.best_clear_score_id,
    bestMaxComboScoreId: row.best_max_combo_score_id,
    bestMinBpScoreId: row.best_min_bp_score_id,
    bestMinCbScoreId: row.best_min_cb_score_id,
    exScore: row.ex_score,
    clearType: row.clear_type,
    clearRank: row.clear_rank,
    maxCombo: row.max_combo,
    minBp: row.min_bp,
    minCb: row.min_cb,
    deviceType: row.device_type,
    doubleOption: row.double_option,
    gauge: row.gauge,
    lnPolicy: row.ln_policy,
    effectiveLnMode: row.effective_ln_mode,
    ruleMode: row.rule_mode,
    scoring: row.scoring,
    playedAt: row.played_at ? new Date(row.played_at) : null,
    serverReceivedAt: row.server_received_at,
    // Attestation does not invalidate the history snapshot. Read its latest value here.
    verification: sql`(${db
      .select({ verification: schema.scores.verification })
      .from(schema.scores)
      .where(eq(schema.scores.id, row.score_id))})`,
    updatedAt,
  })
}

async function isDeletedScoreIdempotencyKey(
  playerId: string,
  idempotencyKey: string,
): Promise<boolean> {
  if (!idempotencyKey) return false
  const [row] = await db
    .select({ idempotencyKey: deletedScoreTombstones.idempotencyKey })
    .from(deletedScoreTombstones)
    .where(
      and(
        eq(deletedScoreTombstones.playerId, playerId),
        eq(deletedScoreTombstones.idempotencyKey, idempotencyKey),
      ),
    )
    .limit(1)
  return Boolean(row)
}

export interface SelfChartScoreDeleteBucketSummary {
  ln_policy: LnScorePolicy
  double_option: IrDoubleOption
  rule_mode: IrRuleMode
  scoring: 'bms_ex_score_v1'
  count: number
}

export interface SelfChartScoreDeleteSummary {
  chart_sha256: string
  revision: number
  total_count: number
  buckets: SelfChartScoreDeleteBucketSummary[]
}

export async function getSelfChartScoreDeleteSummary(
  user: IrRequestUser,
  chartSha256: string,
): Promise<SelfChartScoreDeleteSummary> {
  // Read the revision and counts in one transaction, including for an empty chart.
  const [profiles, rows] = await db.batch([
    selectHistoryRevision(user.id),
    db
      .select({
        ln_policy: schema.scores.lnPolicy,
        double_option: schema.scores.doubleOption,
        rule_mode: schema.scores.ruleMode,
        scoring: schema.scores.scoring,
        count: sql<number>`count(*)`,
      })
      .from(schema.scores)
      // Match deleteSelfChartScores() exactly, including accepted=false history rows.
      .where(and(eq(schema.scores.playerId, user.id), eq(schema.scores.chartSha256, chartSha256)))
      .groupBy(
        schema.scores.lnPolicy,
        schema.scores.doubleOption,
        schema.scores.ruleMode,
        schema.scores.scoring,
      ),
  ])
  const profile = profiles[0]
  if (!profile) throw new IrScoreDeleteConflictError('profile no longer exists')

  const buckets: SelfChartScoreDeleteBucketSummary[] = rows.map((row) => ({
    ln_policy: row.ln_policy as LnScorePolicy,
    double_option: row.double_option as IrDoubleOption,
    rule_mode: row.rule_mode as IrRuleMode,
    scoring: row.scoring as 'bms_ex_score_v1',
    count: Number(row.count ?? 0),
  }))
  const totalCount = buckets.reduce((sum, bucket) => sum + bucket.count, 0)
  return {
    chart_sha256: chartSha256,
    revision: profile.revision,
    total_count: totalCount,
    buckets,
  }
}

export function partitionLocalBackfillRows<
  TRow extends { id: string; play_options: Record<string, unknown> | null },
>(rows: TRow[]): { localBackfillRows: TRow[]; retainedScoreIds: string[] } {
  const localBackfillRows = rows.filter(
    (row) => row.play_options?.submission_source === LOCAL_BACKFILL_SOURCE,
  )
  return {
    localBackfillRows,
    // Legacy cleanup candidates can include a locally linked, verified normal play.
    // Never delete it remotely merely because its local score_history row was reimported.
    retainedScoreIds: rows
      .filter((row) => row.play_options?.submission_source !== LOCAL_BACKFILL_SOURCE)
      .map((row) => row.id),
  }
}

export function uniqueBestScoreKeys(
  rows: Array<{
    chart_sha256: string
    ln_policy: string
    double_option: string
    rule_mode: string
    scoring: string
  }>,
): BestScoreKey[] {
  const keys = new Map<string, BestScoreKey>()
  for (const row of rows) {
    const key: BestScoreKey = {
      chartSha256: row.chart_sha256,
      lnPolicy: row.ln_policy as LnScorePolicy,
      doubleOption: row.double_option as IrDoubleOption,
      ruleMode: row.rule_mode as IrRuleMode,
      scoring: row.scoring as 'bms_ex_score_v1',
    }
    keys.set(
      [key.chartSha256, key.lnPolicy, key.doubleOption, key.ruleMode, key.scoring].join('\u0000'),
      key,
    )
  }
  return [...keys.values()]
}

export function bestScoreKeyCondition(key: BestScoreKey) {
  return and(
    eq(schema.bestScores.chartSha256, key.chartSha256),
    eq(schema.bestScores.lnPolicy, key.lnPolicy),
    eq(schema.bestScores.doubleOption, key.doubleOption),
    eq(schema.bestScores.ruleMode, key.ruleMode),
    eq(schema.bestScores.scoring, key.scoring),
  )
}

export function scoreHistoryKeyCondition(key: BestScoreKey) {
  return and(
    eq(schema.scores.chartSha256, key.chartSha256),
    eq(schema.scores.lnPolicy, key.lnPolicy),
    eq(schema.scores.doubleOption, key.doubleOption),
    eq(schema.scores.ruleMode, key.ruleMode),
    eq(schema.scores.scoring, key.scoring),
  )
}

export async function findIdempotentScore(playerId: string, idempotencyKey: string) {
  return db.query.scores.findFirst({
    where: and(
      eq(schema.scores.playerId, playerId),
      eq(schema.scores.idempotencyKey, idempotencyKey),
    ),
  })
}

export function idempotentScoreResponse(
  score: {
    id: string
    serverReceivedAt: Date
    accepted?: boolean
  },
  rankings?: IrSubmitResponse['rankings'],
): IrSubmitResponse {
  return {
    accepted: score.accepted ?? true,
    score_id: score.id,
    best_updated: false,
    updated_fields: {
      ex_score: false,
      clear: false,
      max_combo: false,
      min_bp: false,
      min_cb: false,
    },
    server_received_at: score.serverReceivedAt.toISOString(),
    rankings: rankings && Object.keys(rankings).length > 0 ? rankings : undefined,
  }
}

/** 保存する score 行。単曲・バッチで同じ値を作る。 */
export function buildScoreInsert(
  playerId: string,
  payload: IrScoreSubmission,
  options: {
    metadata: ScoreSubmissionMetadata
    verification: IrVerificationStatus
    scoreId: string
    serverReceivedAt: Date
    legacyAutoScratch: boolean
  },
) {
  const { doubleOption, appliedDoubleOption, sourceKind } = options.metadata
  const bp =
    judgeTotal(payload, 'bad') + judgeTotal(payload, 'poor') + judgeTotal(payload, 'empty_poor')
  const cb = judgeTotal(payload, 'bad') + judgeTotal(payload, 'poor')
  const clearRank = CLEAR_RANK[payload.result.clear] ?? 0
  return {
    id: options.scoreId,
    playerId,
    chartSha256: payload.chart.sha256,
    clientName: payload.client.name,
    clientVersion: payload.client.version,
    platform: payload.client.platform,
    playMode: payload.rule.play_mode,
    keyMode: payload.rule.key_mode,
    gauge: payload.rule.gauge,
    lnPolicy: payload.rule.ln_policy,
    effectiveLnMode: payload.rule.effective_ln_mode,
    ruleMode: payload.rule.rule_mode,
    judgeAlgorithm: payload.rule.judge_algorithm,
    scoring: payload.rule.scoring,
    clearType: payload.result.clear,
    clearRank,
    playedAt: playedAtDate(payload.result.played_at),
    durationMs: payload.result.duration_ms ?? null,
    judges: payload.result.judges,
    exScore: payload.result.ex_score,
    avgJudgeMs: payload.result.avg_judge_ms ?? null,
    maxCombo: payload.result.max_combo,
    notes: payload.result.notes,
    passNotes: payload.result.pass_notes ?? payload.result.notes,
    bp,
    cb,
    minBp: payload.result.min_bp,
    minCb: payload.result.min_cb,
    deviceType: payload.play_options.device_type,
    doubleOption,
    appliedDoubleOption,
    sourceKind,
    playOptions: {
      ...payload.play_options,
      double_option: doubleOption,
      applied_double_option: appliedDoubleOption,
      source_kind: sourceKind,
    } as Record<string, unknown>,
    replayHash: payload.replay?.hash ?? null,
    replayFormat: payload.replay?.format ?? null,
    replayUploadIntent: payload.replay?.upload_intent ?? null,
    evidence: payload.evidence ?? {},
    verification: options.verification,
    accepted: !options.legacyAutoScratch,
    rejectionReason: options.legacyAutoScratch ? LEGACY_AUTO_SCRATCH_REJECTION : null,
    idempotencyKey: payload.idempotency_key,
    serverReceivedAt: options.serverReceivedAt,
  }
}

export function bestScoreCandidate(score: ReturnType<typeof buildScoreInsert>): BestScoreCandidate {
  return {
    ex_score: score.exScore,
    clear_rank: score.clearRank,
    max_combo: score.maxCombo,
    min_bp: score.minBp,
    min_cb: score.minCb,
    server_received_at: score.serverReceivedAt,
  }
}

export type BestScoreValuesRow = {
  [K in keyof typeof bestScoreValues]: (typeof bestScoreValues)[K]['_']['data']
}

/** best の UPSERT 前後の値から、値の更新だけを報告する。同点の参照先だけの変更は除く。 */
export function bestScoreChanges(
  previous: BestScoreValuesRow | undefined,
  updated: BestScoreValuesRow | undefined,
): Pick<IrSubmitResponse, 'best_updated' | 'updated_fields'> {
  const fields = {
    ex_score: !!updated && (!previous || updated.ex_score > previous.ex_score),
    clear: !!updated && (!previous || updated.clear_rank > previous.clear_rank),
    max_combo: !!updated && (!previous || updated.max_combo > previous.max_combo),
    min_bp: !!updated && (!previous || updated.min_bp < previous.min_bp),
    min_cb: !!updated && (!previous || updated.min_cb < previous.min_cb),
  }
  return { best_updated: Object.values(fields).some(Boolean), updated_fields: fields }
}

/**
 * 指定した譜面の、本人の全 best。バッチの書き込みと同じ D1 batch の先頭で読み、
 * 各 UPSERT の直前の値（単曲APIの previous）を順に再現する。
 * 譜面一覧は JSON 1 つで渡し、bind 数を件数に依存させない。
 */
export function selectPreviousBestsForCharts(playerId: string, chartSha256List: string[]) {
  const table = schema.bestScores
  return db
    .select({
      ...bestScoreValues,
      chart_sha256: table.chartSha256,
      ln_policy: table.lnPolicy,
      scoring: table.scoring,
      double_option: table.doubleOption,
      rule_mode: table.ruleMode,
    })
    .from(table)
    .where(
      and(
        eq(table.playerId, playerId),
        sql`${table.chartSha256} in (select value from json_each(${JSON.stringify(chartSha256List)}))`,
      ),
    )
}

export function bestScoreKeyString(key: {
  chart_sha256: string
  ln_policy: string
  scoring: string
  double_option: string
  rule_mode: string
}): string {
  return [key.chart_sha256, key.ln_policy, key.scoring, key.double_option, key.rule_mode].join(
    '\u0000',
  )
}

async function upsertChart(payload: IrScoreSubmission, doubleOption: IrDoubleOption) {
  const chart = chartUpsert(payload, doubleOption)
  const [stored] = await chart.query
  reportChartMetadataDisagreement(chart, stored)
}

/**
 * 譜面の UPSERT。単曲・バッチの両方で同じ文と規則を使う。
 *
 * `fingerprint` が同じ UPSERT は2回目以降に行を変えない（空欄の補完と OR の flag は冪等）。
 * バッチではこれで同じ譜面の同一 metadata の文を1つにまとめる。
 */
export function chartUpsert(payload: IrScoreSubmission, doubleOption: IrDoubleOption) {
  const profile: Partial<IrChartLnProfile> = payload.chart.ln_profile ?? {}
  const notes = payload.chart.notes ?? {}
  const features = payload.chart.features ?? {}
  const reported = {
    level: payload.chart.level,
    total: payload.chart.total,
    judgeRank: payload.chart.judge,
    minBpm: payload.chart.bpm?.min,
    maxBpm: payload.chart.bpm?.max,
    notes: notes.total ?? payload.result.notes,
    lnNotes: notes.ln,
    cnNotes: notes.cn,
    hcnNotes: notes.hcn,
    hlnNotes: notes.hln,
    mineNotes: notes.mine,
    hasStop: features.stop,
    hasUndefinedLn: profile.has_undefined_ln,
    hasDefinedLn: profile.has_defined_ln,
    hasDefinedCn: profile.has_defined_cn,
    hasDefinedHcn: profile.has_defined_hcn,
    hasDefinedHln: profile.has_defined_hln,
    hasLn: features.ln ?? profile.has_defined_ln ?? profile.has_undefined_ln,
    hasCn: features.cn ?? profile.has_defined_cn,
    hasHcn: features.hcn ?? profile.has_defined_hcn,
    hasHln: features.hln ?? profile.has_defined_hln,
    hasMine: features.mine,
  }
  const values = {
    ...reported,
    sha256: payload.chart.sha256,
    md5: payload.chart.md5 ?? null,
    title: payload.chart.title ?? '',
    subtitle: payload.chart.subtitle ?? null,
    genre: payload.chart.genre ?? null,
    artist: payload.chart.artist ?? null,
    subartists: payload.chart.subartists ?? [],
    mode: payload.chart.mode ?? payload.rule.key_mode ?? 'unknown',
    difficulty: payload.chart.difficulty ?? null,
    lnNotes: reported.lnNotes ?? 0,
    cnNotes: reported.cnNotes ?? 0,
    hcnNotes: reported.hcnNotes ?? 0,
    hlnNotes: reported.hlnNotes ?? 0,
    mineNotes: reported.mineNotes ?? 0,
    hasRandom: features.random ?? false,
    hasStop: reported.hasStop ?? false,
    hasUndefinedLn: reported.hasUndefinedLn ?? false,
    hasDefinedLn: reported.hasDefinedLn ?? false,
    hasDefinedCn: reported.hasDefinedCn ?? false,
    hasDefinedHcn: reported.hasDefinedHcn ?? false,
    hasDefinedHln: reported.hasDefinedHln ?? false,
    hasLn: reported.hasLn ?? false,
    hasCn: reported.hasCn ?? false,
    hasHcn: reported.hasHcn ?? false,
    hasHln: reported.hasHln ?? false,
    hasConditional: features.conditional ?? false,
    // Interpretation of the original source belongs to the chart. Selected/converted
    // features and diagnostics belong to the signed evidence of each individual play.
    kaleid: payload.chart.kaleid
      ? {
          version: payload.chart.kaleid.version,
          declared: { ...payload.chart.kaleid.declared },
          source: { ...payload.chart.kaleid.source },
        }
      : {},
    hasMine: reported.hasMine ?? false,
    sourceUrl: payload.chart.urls?.source ?? null,
    appendUrl: payload.chart.urls?.append ?? null,
    headers: {},
    updatedAt: new Date(),
  }

  const charts = schema.charts
  const fillBlanks =
    doubleOption === 'off' && payload.play_options.submission_source !== LOCAL_BACKFILL_SOURCE
  const blanks = fillBlanks
    ? {
        md5: fillMissingMetadata(charts.md5),
        title: fillMissingMetadata(charts.title),
        subtitle: fillMissingMetadata(charts.subtitle),
        genre: fillMissingMetadata(charts.genre),
        artist: fillMissingMetadata(charts.artist),
        subartists: fillMissingMetadata(charts.subartists),
        mode: fillMissingMetadata(charts.mode),
        level: fillMissingMetadata(charts.level),
        difficulty: fillMissingMetadata(charts.difficulty),
        total: fillMissingMetadata(charts.total),
        judgeRank: fillMissingMetadata(charts.judgeRank),
        minBpm: fillMissingMetadata(charts.minBpm),
        maxBpm: fillMissingMetadata(charts.maxBpm),
        sourceUrl: fillMissingMetadata(charts.sourceUrl),
        appendUrl: fillMissingMetadata(charts.appendUrl),
      }
    : {}
  const query = db
    .insert(charts)
    .values(values)
    .onConflictDoUpdate({
      target: charts.sha256,
      set: {
        ...blanks,
        hasRandom: sql`${charts.hasRandom} or excluded.has_random`,
        hasConditional: sql`${charts.hasConditional} or excluded.has_conditional`,
        hasDefinedHln: sql`${charts.hasDefinedHln} or excluded.has_defined_hln`,
        hasHln: sql`${charts.hasHln} or excluded.has_hln`,
        kaleid: sql`case when coalesce(json_extract(${charts.kaleid}, '$.version'), 0) = 0
          then excluded.kaleid else json_remove(${charts.kaleid}, '$.effective', '$.diagnostics') end`,
      },
    })
    .returning({
      level: charts.level,
      total: charts.total,
      judgeRank: charts.judgeRank,
      minBpm: charts.minBpm,
      maxBpm: charts.maxBpm,
      notes: charts.notes,
      lnNotes: charts.lnNotes,
      cnNotes: charts.cnNotes,
      hcnNotes: charts.hcnNotes,
      hlnNotes: charts.hlnNotes,
      mineNotes: charts.mineNotes,
      hasStop: charts.hasStop,
      hasUndefinedLn: charts.hasUndefinedLn,
      hasDefinedLn: charts.hasDefinedLn,
      hasDefinedCn: charts.hasDefinedCn,
      hasDefinedHcn: charts.hasDefinedHcn,
      hasDefinedHln: charts.hasDefinedHln,
      hasLn: charts.hasLn,
      hasCn: charts.hasCn,
      hasHcn: charts.hasHcn,
      hasHln: charts.hasHln,
      hasConditional: charts.hasConditional,
      hasMine: charts.hasMine,
      hasRandom: charts.hasRandom,
    })
  const stable: Record<string, unknown> = { ...values }
  delete stable.updatedAt
  return {
    query,
    sha256: values.sha256,
    reported,
    fingerprint: stableStringify({ fillBlanks, values: stable }),
  }
}

export function reportChartMetadataDisagreement(
  chart: Pick<ReturnType<typeof chartUpsert>, 'sha256' | 'reported'>,
  stored: Awaited<ReturnType<typeof chartUpsert>['query']>[number] | undefined,
) {
  const { reported } = chart
  if (stored && !stored.hasRandom && !stored.hasConditional) {
    const fields = (Object.keys(reported) as (keyof typeof reported)[]).filter(
      (key) => reported[key] != null && reported[key] !== stored[key],
    )
    if (fields.length > 0) {
      console.warn('IR chart metadata disagrees with stored values', {
        sha256: chart.sha256,
        fields,
      })
    }
  }
}

export const bestScoreValues = {
  clear_type: schema.bestScores.clearType,
  clear_rank: schema.bestScores.clearRank,
  ex_score: schema.bestScores.exScore,
  max_combo: schema.bestScores.maxCombo,
  min_bp: schema.bestScores.minBp,
  min_cb: schema.bestScores.minCb,
}

function selectPreviousBest(playerId: string, payload: IrScoreSubmission) {
  const table = schema.bestScores
  return db
    .select(bestScoreValues)
    .from(table)
    .where(
      and(
        eq(table.playerId, playerId),
        eq(table.chartSha256, payload.chart.sha256),
        eq(table.lnPolicy, payload.rule.ln_policy),
        eq(table.scoring, payload.rule.scoring),
        eq(table.doubleOption, normalizeDoubleOption(payload.play_options.double_option)),
        eq(table.ruleMode, payload.rule.rule_mode),
      ),
    )
    .limit(1)
}

export async function fetchPreviousBestExScoreExcluding(
  playerId: string,
  payload: IrScoreSubmission,
  excludedScoreId: string,
): Promise<number | null> {
  const rows = await db
    .select({ ex_score: schema.scores.exScore })
    .from(schema.scores)
    .where(
      and(
        eq(schema.scores.playerId, playerId),
        eq(schema.scores.chartSha256, payload.chart.sha256),
        eq(schema.scores.lnPolicy, payload.rule.ln_policy),
        eq(schema.scores.scoring, payload.rule.scoring),
        eq(schema.scores.doubleOption, normalizeDoubleOption(payload.play_options.double_option)),
        eq(schema.scores.ruleMode, payload.rule.rule_mode),
        eq(schema.scores.accepted, true),
        ne(schema.scores.id, excludedScoreId),
      ),
    )
    .orderBy(desc(schema.scores.exScore))
    .limit(1)
  return rows[0]?.ex_score ?? null
}

export function bestScoreUpsert(
  playerId: string,
  payload: IrScoreSubmission,
  scoreId: string,
  verification: string,
  candidate: BestScoreCandidate,
) {
  const verificationStatus = verification as IrVerificationStatus
  const playedAt = playedAtDate(payload.result.played_at)
  const values = {
    id: randomUUID(),
    playerId,
    chartSha256: payload.chart.sha256,
    scoreId,
    bestExScoreId: scoreId,
    bestClearScoreId: scoreId,
    bestMaxComboScoreId: scoreId,
    bestMinBpScoreId: scoreId,
    bestMinCbScoreId: scoreId,
    exScore: candidate.ex_score,
    clearType: payload.result.clear,
    clearRank: candidate.clear_rank,
    maxCombo: candidate.max_combo,
    minBp: candidate.min_bp,
    minCb: candidate.min_cb,
    deviceType: payload.play_options.device_type,
    doubleOption: normalizeDoubleOption(payload.play_options.double_option),
    gauge: payload.rule.gauge,
    lnPolicy: payload.rule.ln_policy,
    effectiveLnMode: payload.rule.effective_ln_mode,
    ruleMode: payload.rule.rule_mode,
    scoring: payload.rule.scoring,
    playedAt,
    serverReceivedAt: candidate.server_received_at,
    verification: verificationStatus,
  }
  const conflict = bestScoreConflictSql()
  return db
    .insert(schema.bestScores)
    .values(values)
    .onConflictDoUpdate({
      target: [
        schema.bestScores.playerId,
        schema.bestScores.chartSha256,
        schema.bestScores.lnPolicy,
        schema.bestScores.scoring,
        schema.bestScores.doubleOption,
        schema.bestScores.ruleMode,
      ],
      set: {
        ...Object.fromEntries(
          Object.entries(conflict.set).map(([column, text]) => [column, sql.raw(text)]),
        ),
        updatedAt: new Date(),
      },
      setWhere: sql.raw(conflict.setWhere),
    })
    .returning(bestScoreValues)
}

type BestScoreConflictSql = { set: Record<string, string>; setWhere: string }
let bestScoreConflict: BestScoreConflictSql | undefined

/**
 * best の UPSERT の競合時の式（値を含まない）を1回だけ SQL 文字列にする。
 *
 * 同じ条件式を何度も使う大きな式で、要求ごとに組み立て直すと CPU を使う
 * （バッチでは1要求に最大 50 件分）。生成される SQL は組み立て直した場合と同じ。
 */
function bestScoreConflictSql(): BestScoreConflictSql {
  if (bestScoreConflict) {
    return bestScoreConflict
  }
  // Advance the values and provenance IDs in the same write.
  const table = schema.bestScores
  // Compare the actual play and use numeric timestamps in the same order as
  // the ranking query and bestRowsFromHistory. A complete tie goes to the lower ID.
  const rankingWins = sql`(excluded.ex_score > ${table.exScore} or
    (excluded.ex_score = ${table.exScore} and
      (-excluded.clear_rank, excluded.min_bp, excluded.min_cb, -excluded.max_combo,
       coalesce(excluded.played_at, excluded.server_received_at), excluded.score_id) <
      (select -s.clear_rank, s.min_bp, s.min_cb, -s.max_combo, coalesce(s.played_at, s.server_received_at), s.id
       from scores s where s.id = ${table.scoreId})))`
  const clearWins = sql`(excluded.clear_rank > ${table.clearRank} or
    (excluded.clear_rank = ${table.clearRank} and
      (coalesce(excluded.played_at, excluded.server_received_at), -excluded.ex_score, excluded.score_id) <
      (select coalesce(s.played_at, s.server_received_at), -s.ex_score, s.id
       from scores s where s.id = coalesce(${table.bestClearScoreId}, ${table.scoreId}))))`
  const receivedFirst = (sourceId: AnySQLiteColumn) =>
    sql`(excluded.server_received_at, excluded.score_id) <
        (select s.server_received_at, s.id from scores s where s.id = coalesce(${sourceId}, ${table.scoreId}))`
  const comboWins = sql`(excluded.max_combo > ${table.maxCombo} or
    (excluded.max_combo = ${table.maxCombo} and ${receivedFirst(table.bestMaxComboScoreId)}))`
  const bpWins = sql`(excluded.min_bp < ${table.minBp} or
    (excluded.min_bp = ${table.minBp} and ${receivedFirst(table.bestMinBpScoreId)}))`
  const cbWins = sql`(excluded.min_cb < ${table.minCb} or
    (excluded.min_cb = ${table.minCb} and ${receivedFirst(table.bestMinCbScoreId)}))`
  const choose = (condition: SQL, column: AnySQLiteColumn) =>
    sql`case when ${condition} then excluded.${sql.identifier(column.name)} else ${column} end`
  const set: Record<string, SQL> = {
    scoreId: choose(rankingWins, table.scoreId),
    bestExScoreId: choose(rankingWins, table.bestExScoreId),
    bestClearScoreId: choose(clearWins, table.bestClearScoreId),
    bestMaxComboScoreId: choose(comboWins, table.bestMaxComboScoreId),
    bestMinBpScoreId: choose(bpWins, table.bestMinBpScoreId),
    bestMinCbScoreId: choose(cbWins, table.bestMinCbScoreId),
    exScore: choose(rankingWins, table.exScore),
    clearType: choose(clearWins, table.clearType),
    clearRank: choose(clearWins, table.clearRank),
    maxCombo: choose(comboWins, table.maxCombo),
    minBp: choose(bpWins, table.minBp),
    minCb: choose(cbWins, table.minCb),
    deviceType: choose(rankingWins, table.deviceType),
    gauge: choose(rankingWins, table.gauge),
    effectiveLnMode: choose(rankingWins, table.effectiveLnMode),
    playedAt: choose(rankingWins, table.playedAt),
    serverReceivedAt: choose(rankingWins, table.serverReceivedAt),
    verification: choose(rankingWins, table.verification),
  }
  const dialect = new SQLiteSyncDialect()
  const render = (fragment: SQL) => {
    const query = dialect.sqlToQuery(fragment)
    if (query.params.length > 0) {
      throw new Error('best score conflict SQL must not have parameters')
    }
    return query.sql
  }
  bestScoreConflict = {
    set: Object.fromEntries(
      Object.entries(set).map(([column, fragment]) => [column, render(fragment)]),
    ),
    setWhere: render(or(rankingWins, clearWins, comboWins, bpWins, cbWins)!),
  }
  return bestScoreConflict
}
