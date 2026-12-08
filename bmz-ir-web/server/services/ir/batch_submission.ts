import { randomUUID } from 'node:crypto'
import { and, eq, isNull, sql } from 'drizzle-orm'
import type { BatchItem } from 'drizzle-orm/batch'
import { db, schema } from 'hub:db'
import { MAX_BATCH_SCORES } from '../../../shared/constants/ir'
import { MODERATION_ERROR_MESSAGES } from '../../../shared/constants/moderation'
import type {
  IrBatchScoreError,
  IrBatchScoreResult,
  IrBatchSubmitResponse,
  IrScoreSubmission,
  IrVerificationStatus,
} from '../../../shared/types/ir'
import { deletedScoreTombstones } from '../../db/schema'
import { isDeletedScoreTriggerError, isUniqueConstraintError } from '../../utils/db_errors'
import { IrModerationError, chartStatusError, userStatusError } from '../moderation/enforcement'
import { clientVersionError, latestMinimumClientVersionQuery } from './client_version'
import {
  IrEvidenceValidationError,
  type IrRequestUser,
  type ScoreSubmissionMetadata,
  isLegacyAutoScratchScore,
  isRecord,
  normalizeDoubleOption,
  scoreSubmissionMetadata,
  validateScoreSubmission,
} from './common'
import { IrIdempotencyCollisionError, assertIdempotentSubmission } from './idempotency'
import {
  type BestScoreValuesRow,
  bestScoreCandidate,
  bestScoreKeyString,
  bestScoreUpsert,
  buildScoreInsert,
  chartUpsert,
  idempotentScoreResponse,
  reportChartMetadataDisagreement,
  selectPreviousBestsForCharts,
  updatedBestFields,
} from './submission'
import { signedEvidenceKeyId, verifySignedEvidence } from './verification'

/**
 * 1回の D1 batch（1トランザクション）で書くスコア数。
 *
 * 1件あたり score INSERT・best UPSERT と、譜面ごとの UPSERT を同じ batch に入れる。
 * D1 は1つずつ書き込むため、長いトランザクションで単発送信を待たせない大きさにする。
 */
export const BATCH_WRITE_CHUNK_SCORES = 25
/** 同時送信・同時削除と idempotency key が衝突したときに、書き込みを組み直す回数の上限。 */
const MAX_WRITE_ATTEMPTS = 3
/** 単発 API が削除済みの投稿キーへ返す 410 と同じ内容。 */
const SCORE_DELETED_ERROR: IrBatchScoreError = {
  status: 410,
  message: 'This score was previously deleted by the player',
  code: 'SCORE_DELETED',
}

export type BatchRequestErrorCode = 'INVALID_BATCH' | 'BATCH_TOO_LARGE'

/** 本文の形が不正。要求全体を 400 で拒否する。 */
export class IrBatchRequestError extends Error {
  constructor(
    readonly code: BatchRequestErrorCode,
    message: string,
  ) {
    super(message)
  }
}

/**
 * `{ "scores": [...] }` の形と件数だけを確かめる。各要素の検証は submitScoreBatch で行い、
 * 不正な要素はその要素だけを拒否する。
 */
export function batchScoreItems(body: unknown): unknown[] {
  if (!isRecord(body) || !Array.isArray(body.scores)) {
    throw new IrBatchRequestError('INVALID_BATCH', 'scores must be an array')
  }
  if (body.scores.length === 0) {
    throw new IrBatchRequestError('INVALID_BATCH', 'scores must not be empty')
  }
  if (body.scores.length > MAX_BATCH_SCORES) {
    throw new IrBatchRequestError(
      'BATCH_TOO_LARGE',
      `scores must contain at most ${MAX_BATCH_SCORES} entries`,
    )
  }
  return body.scores
}

type ValidItem = { index: number; payload: IrScoreSubmission }
type WriteItem = ValidItem & {
  metadata: ScoreSubmissionMetadata
  verification: IrVerificationStatus
  legacyAutoScratch: boolean
}
type ExistingScore = typeof schema.scores.$inferSelect
type Results = (IrBatchScoreResult | undefined)[]

/**
 * スコアをまとめて登録する。各スコアの結果は、同じ順に単発 API へ送った場合と同じ規則で決める。
 *
 * - 認可・ユーザー/譜面のモデレーション・最低バージョン・device key・idempotency の確認は
 *   1回の読み取り batch にまとめる。
 * - 判定の順序は単発 API と同じ（譜面の状態 → 削除済みの投稿キー → 既存 key → 最低バージョン → 署名）。
 * - 履歴と best は同じトランザクションで書き、同じ譜面が続いても順に best を更新する。
 * - ランキングと previous_best は返さない。
 *
 * ユーザーが送信停止・BAN なら IrModerationError を投げ、要求全体を拒否する。
 */
export async function submitScoreBatch(
  user: IrRequestUser,
  rawItems: unknown[],
): Promise<IrBatchSubmitResponse> {
  const results: Results = Array.from({ length: rawItems.length })
  const valid: ValidItem[] = []
  rawItems.forEach((raw, index) => {
    try {
      valid.push({ index, payload: validateScoreSubmission(raw) })
    } catch (error) {
      results[index] = rejected(index, rawIdempotencyKey(raw), {
        status: 400,
        message: error instanceof Error ? error.message : 'invalid score payload',
        code: 'INVALID_PAYLOAD',
      })
    }
  })
  if (valid.length > 0) {
    await submitValidScores(user.id, valid, results)
  }
  return {
    results: results.map(
      (result, index) => result ?? temporaryFailure(index, rawIdempotencyKey(rawItems[index])),
    ),
  }
}

async function submitValidScores(playerId: string, valid: ValidItem[], results: Results) {
  const segments = segmentsWithoutRepeatedKeys(valid)
  const chartList = JSON.stringify([...new Set(valid.map((item) => item.payload.chart.sha256))])
  const keyIdList = JSON.stringify([
    ...new Set(
      valid.flatMap((item) => {
        try {
          return signedEvidenceKeyId(item.payload) ?? []
        } catch {
          return []
        }
      }),
    ),
  ])

  const [userRows, chartRows, policyRows, keyRows, deletedRows, firstExisting] = await db.batch([
    db
      .select({ status: schema.userModeration.status })
      .from(schema.userModeration)
      .where(eq(schema.userModeration.userId, playerId))
      .limit(1),
    db
      .select({
        sha256: schema.chartModeration.chartSha256,
        status: schema.chartModeration.status,
      })
      .from(schema.chartModeration)
      .where(
        sql`${schema.chartModeration.chartSha256} in (select value from json_each(${chartList}))`,
      ),
    latestMinimumClientVersionQuery(),
    db
      .select({ id: schema.deviceKeys.id, publicKey: schema.deviceKeys.publicKey })
      .from(schema.deviceKeys)
      .where(
        and(
          eq(schema.deviceKeys.playerId, playerId),
          isNull(schema.deviceKeys.revokedAt),
          sql`${schema.deviceKeys.id} in (select value from json_each(${keyIdList}))`,
        ),
      ),
    deletedKeysQuery(playerId, valid),
    existingScoresQuery(playerId, segments[0]!),
  ])

  const userError = userStatusError(userRows[0]?.status ?? 'active')
  if (userError) {
    throw new IrModerationError(userError)
  }
  const chartStatuses = new Map(chartRows.map((row) => [row.sha256, row.status]))
  const minimumVersion = policyRows[0]?.minimumVersion
  const publicKeys = new Map(keyRows.map((row) => [row.id, row.publicKey]))
  // 削除の取り消しは無いため、要求の最初に読んだ削除済みキーは後の区間にも使える。
  // 読んだ後の削除は、書き込み時のトリガーで検出する（writeScores）。
  const deletedKeys = new Set(deletedRows.map((row) => row.idempotencyKey))

  for (const [segmentIndex, segment] of segments.entries()) {
    const existingRows =
      segmentIndex === 0 ? firstExisting : await existingScoresQuery(playerId, segment)
    const existingByKey = new Map(existingRows.map((row) => [row.idempotencyKey, row]))
    const writes: WriteItem[] = []
    for (const item of segment) {
      const { index, payload } = item
      const key = payload.idempotency_key
      // 単発 API と同じく、譜面の状態は既存スコアの確認より先に判定する。
      const chartError = chartStatusError(chartStatuses.get(payload.chart.sha256))
      if (chartError) {
        results[index] = rejected(index, key, {
          status: 403,
          message: MODERATION_ERROR_MESSAGES[chartError],
          code: chartError,
        })
        continue
      }
      // 本人が Web から削除した投稿キーは、再送で復活させない（単発 API と同じ 410）。
      if (deletedKeys.has(key)) {
        results[index] = rejected(index, key, SCORE_DELETED_ERROR)
        continue
      }
      const existing = existingByKey.get(key)
      if (existing) {
        results[index] = existingResult(playerId, item, existing)
        continue
      }
      const versionError = clientVersionError(payload.client, minimumVersion)
      if (versionError) {
        results[index] = rejected(index, key, {
          status: 422,
          message: versionError.message,
          code: 'CLIENT_VERSION_UNSUPPORTED',
          minimum_version: versionError.minimumVersion,
        })
        continue
      }
      let verification: IrVerificationStatus
      try {
        const keyId = signedEvidenceKeyId(payload)
        verification =
          keyId === null ? 'unverified' : verifySignedEvidence(payload, publicKeys.get(keyId))
      } catch (error) {
        if (!(error instanceof IrEvidenceValidationError)) throw error
        results[index] = rejected(index, key, {
          status: 400,
          message: error.message,
          code: 'INVALID_EVIDENCE',
        })
        continue
      }
      const metadata = scoreSubmissionMetadata(payload.play_options)
      writes.push({
        ...item,
        metadata,
        verification,
        // 履歴には残すが、best とランキングには使わない（単発 API と同じ）。
        legacyAutoScratch: isLegacyAutoScratchScore(
          metadata.doubleOption,
          metadata.sourceKind,
          payload.play_options,
        ),
      })
    }
    if (!(await writeScores(playerId, writes, results))) {
      // 保存できなかった時点で残りを処理せず、一時的な失敗として返す。
      return
    }
  }
}

/**
 * 同じ idempotency key が2回目に現れた位置で区切る。後の区間は前の区間の保存後に
 * 既存スコアを引き直し、単発 API へ順に送った場合と同じく再送として扱う。
 */
function segmentsWithoutRepeatedKeys(items: ValidItem[]): ValidItem[][] {
  const segments: ValidItem[][] = [[]]
  let keys = new Set<string>()
  for (const item of items) {
    const key = item.payload.idempotency_key
    if (keys.has(key)) {
      segments.push([])
      keys = new Set()
    }
    keys.add(key)
    segments.at(-1)!.push(item)
  }
  return segments
}

function existingScoresQuery(playerId: string, items: ValidItem[]) {
  const keys = JSON.stringify(items.map((item) => item.payload.idempotency_key))
  return db
    .select()
    .from(schema.scores)
    .where(
      and(
        eq(schema.scores.playerId, playerId),
        sql`${schema.scores.idempotencyKey} in (select value from json_each(${keys}))`,
      ),
    )
}

function deletedKeysQuery(playerId: string, items: ValidItem[]) {
  const keys = JSON.stringify(
    items.map((item) => item.payload.idempotency_key).filter((key) => key !== ''),
  )
  return db
    .select({ idempotencyKey: deletedScoreTombstones.idempotencyKey })
    .from(deletedScoreTombstones)
    .where(
      and(
        eq(deletedScoreTombstones.playerId, playerId),
        sql`${deletedScoreTombstones.idempotencyKey} in (select value from json_each(${keys}))`,
      ),
    )
}

function existingResult(
  playerId: string,
  item: ValidItem,
  existing: ExistingScore,
): IrBatchScoreResult {
  const key = item.payload.idempotency_key
  try {
    assertIdempotentSubmission(existing, playerId, item.payload)
  } catch (error) {
    if (!(error instanceof IrIdempotencyCollisionError)) throw error
    return rejected(item.index, key, {
      status: 409,
      message: error.message,
      code: 'IDEMPOTENCY_CONFLICT',
    })
  }
  const response = idempotentScoreResponse(existing)
  return {
    index: item.index,
    idempotency_key: key,
    status: 'existing',
    accepted: response.accepted,
    score_id: response.score_id,
    best_updated: response.best_updated,
    updated_fields: response.updated_fields,
    server_received_at: response.server_received_at,
  }
}

/** 書き込みを chunk ごとに行う。保存できなかったら false を返す。 */
async function writeScores(
  playerId: string,
  items: WriteItem[],
  results: Results,
): Promise<boolean> {
  for (let offset = 0; offset < items.length; offset += BATCH_WRITE_CHUNK_SCORES) {
    let pending = items.slice(offset, offset + BATCH_WRITE_CHUNK_SCORES)
    for (let attempt = 1; pending.length > 0; attempt += 1) {
      try {
        writeResults(await writeChunk(playerId, pending), results)
        pending = []
      } catch (error) {
        const conflict = isUniqueConstraintError(error) || isDeletedScoreTriggerError(error)
        if (!conflict || attempt >= MAX_WRITE_ATTEMPTS) {
          console.error('failed to save IR score batch', error)
          return false
        }
        // 同じ key の初回送信が別の要求で先に確定した、または読み取りの後に本人が削除した。
        // D1 の batch は全体がロールバックされるため、既存・削除済みになったスコアだけを
        // 外して書き直す。
        try {
          const before = pending.length
          pending = await excludeConcurrentChanges(playerId, pending, results)
          if (pending.length === before) {
            console.error('failed to save IR score batch', error)
            return false
          }
        } catch (lookupError) {
          console.error('failed to resolve concurrent IR score submissions', lookupError)
          return false
        }
      }
    }
  }
  return true
}

/**
 * 書き込みの衝突の後に、削除済み・既存になったスコアの結果を決め、残りを返す。
 * 判定の順序は単発 API と同じ（削除済みの投稿キー → 既存 key）。
 */
async function excludeConcurrentChanges(
  playerId: string,
  pending: WriteItem[],
  results: Results,
): Promise<WriteItem[]> {
  const [deletedRows, existingRows] = await db.batch([
    deletedKeysQuery(playerId, pending),
    existingScoresQuery(playerId, pending),
  ])
  const deletedKeys = new Set(deletedRows.map((row) => row.idempotencyKey))
  const existingByKey = new Map(existingRows.map((row) => [row.idempotencyKey, row]))
  return pending.filter((item) => {
    const key = item.payload.idempotency_key
    if (deletedKeys.has(key)) {
      results[item.index] = rejected(item.index, key, SCORE_DELETED_ERROR)
      return false
    }
    const existing = existingByKey.get(key)
    if (existing) {
      results[item.index] = existingResult(playerId, item, existing)
      return false
    }
    return true
  })
}

type ChunkResult = { item: WriteItem; result: IrBatchScoreResult }

/**
 * 1つの D1 batch で、譜面の UPSERT・score の INSERT・best の UPSERT を順に書く。
 *
 * 先頭で読む best は同じトランザクションの書き込み前の値で、各スコアの直前の best
 * （単発 API の previous）を順に再現して `updated_fields` を作る。
 */
async function writeChunk(playerId: string, items: WriteItem[]): Promise<ChunkResult[]> {
  // 同じ chunk のスコアは同じ受信時刻にする（履歴の順序は best の比較に使わない）。
  const serverReceivedAt = new Date()
  const plans = items.map((item) => {
    const scoreId = randomUUID()
    const scoreInsert = buildScoreInsert(playerId, item.payload, {
      metadata: item.metadata,
      verification: item.verification,
      scoreId,
      serverReceivedAt,
      legacyAutoScratch: item.legacyAutoScratch,
    })
    return {
      item,
      scoreId,
      scoreInsert,
      best: item.legacyAutoScratch
        ? null
        : bestScoreUpsert(
            playerId,
            item.payload,
            scoreId,
            item.verification,
            bestScoreCandidate(scoreInsert),
          ),
      bestKey: bestScoreKeyString({
        chart_sha256: item.payload.chart.sha256,
        ln_policy: item.payload.rule.ln_policy,
        scoring: item.payload.rule.scoring,
        double_option: normalizeDoubleOption(item.payload.play_options.double_option),
        rule_mode: item.payload.rule.rule_mode,
      }),
    }
  })
  // 同じ譜面・同じ metadata の UPSERT は2回目以降に行を変えないため、1つにまとめる。
  const charts = [
    ...new Map(
      items
        .map((item) => chartUpsert(item.payload, item.metadata.doubleOption))
        .map((chart) => [chart.fingerprint, chart] as const),
    ).values(),
  ]
  const statements = [
    selectPreviousBestsForCharts(playerId, [...new Set(charts.map((chart) => chart.sha256))]),
    ...charts.map((chart) => chart.query),
    ...plans.flatMap((plan) => [
      db.insert(schema.scores).values(plan.scoreInsert),
      ...(plan.best ? [plan.best] : []),
    ]),
  ] as [BatchItem<'sqlite'>, ...BatchItem<'sqlite'>[]]
  const rows = (await db.batch(statements)) as unknown[][]

  const bests = new Map(
    (rows[0] as (BestScoreValuesRow & Parameters<typeof bestScoreKeyString>[0])[]).map((row) => [
      bestScoreKeyString(row),
      row as BestScoreValuesRow,
    ]),
  )
  charts.forEach((chart, i) =>
    reportChartMetadataDisagreement(
      chart,
      rows[1 + i]![0] as Parameters<typeof reportChartMetadataDisagreement>[1],
    ),
  )
  let cursor = 1 + charts.length
  return plans.map((plan) => {
    cursor += 1
    let updated: BestScoreValuesRow | undefined
    if (plan.best) {
      updated = rows[cursor]![0] as BestScoreValuesRow | undefined
      cursor += 1
    }
    const previous = bests.get(plan.bestKey)
    if (updated) {
      bests.set(plan.bestKey, updated)
    }
    return {
      item: plan.item,
      result: {
        index: plan.item.index,
        idempotency_key: plan.item.payload.idempotency_key,
        status: 'created',
        accepted: !plan.item.legacyAutoScratch,
        score_id: plan.scoreId,
        best_updated: updated !== undefined,
        updated_fields: updatedBestFields(previous, updated),
        server_received_at: serverReceivedAt.toISOString(),
      },
    }
  })
}

function writeResults(chunk: ChunkResult[], results: Results) {
  for (const { item, result } of chunk) {
    results[item.index] = result
  }
}

function rejected(
  index: number,
  idempotencyKey: string | null,
  error: IrBatchScoreError,
): IrBatchScoreResult {
  return { index, idempotency_key: idempotencyKey, status: 'rejected', error }
}

function temporaryFailure(index: number, idempotencyKey: string | null): IrBatchScoreResult {
  return {
    index,
    idempotency_key: idempotencyKey,
    status: 'failed',
    error: {
      status: 503,
      message: 'score was not saved; retry with the same idempotency key',
      code: 'TEMPORARY_FAILURE',
    },
  }
}

function rawIdempotencyKey(raw: unknown): string | null {
  return isRecord(raw) && typeof raw.idempotency_key === 'string' ? raw.idempotency_key : null
}
