import { afterAll, beforeEach, describe, expect, mock, spyOn, test } from 'bun:test'
import { createClient } from '@libsql/client'
import { createHash, generateKeyPairSync, sign, type KeyObject } from 'node:crypto'
import { readdir, readFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { drizzle } from 'drizzle-orm/libsql'
import { and, eq } from 'drizzle-orm'
import { createApp, createRouter, defineEventHandler, getHeader, toNodeListener } from 'h3'
import requestBodyMiddleware from '../../middleware/00.request-body'
import * as schema from '../../db/schema'
import { MAX_REQUEST_BODY_BYTES } from '../../../shared/utils/request_body_limit'
import type {
  IrBatchScoreResult,
  IrBatchSubmitResponse,
  IrScoreSubmission,
  IrSubmitResponse,
} from '../../../shared/types/ir'

// Isolated in-memory SQL database. The real rate limiter, routes and services run against it.
const client = createClient({ url: 'file::memory:' })
const db = drizzle(client, {
  schema,
  logger: {
    logQuery(query, params) {
      if (params.length > 100) {
        throw new RangeError(`D1 bind limit exceeded (${params.length}): ${query}`)
      }
    },
  },
})
mock.module('hub:db', () => ({ db, schema }))
mock.module('../../utils/auth', () => ({
  requireIrUser: async (event: Parameters<typeof getHeader>[0]) => ({
    id: getHeader(event, 'x-test-user') ?? 'player',
  }),
}))
Object.assign(globalThis, { defineEventHandler })
const { default: batchHandler } = await import('../../api/v1/scores/batch.post')
const { default: scoreHandler } = await import('../../api/v1/scores.post')
const { BATCH_WRITE_CHUNK_SCORES, submitScoreBatch } = await import('./batch_submission')
const { attestScore, deleteLocalBackfillScores, deleteSelfScoreById, submitScore } =
  await import('./submission')
const { parseRankingQuery, validateScoreSubmission } = await import('./common')
const { bestRowsFromHistory, getRanking, rowToBestScoreRow } = await import('./ranking')
const { canonicalSubmissionJson, stableStringify } = await import('./verification')
const { SCORE_SUBMIT_BURST_LIMIT, SCORE_SUBMIT_RATE_LIMIT, RATE_LIMIT_WINDOW_MS } =
  await import('../../utils/rate_limit')

const migrations = new URL('../../../../server/db/migrations/sqlite/', import.meta.url)
for (const name of (await readdir(migrations)).filter((name) => name.endsWith('.sql')).sort()) {
  await client.executeMultiple(await readFile(new URL(name, migrations), 'utf8'))
}
await db.insert(schema.users).values([
  { id: 'player', email: 'test@example.invalid', passwordHash: '' },
  { id: 'second', email: 'second@example.invalid', passwordHash: '' },
])
await db.insert(schema.profiles).values([{ id: 'player' }, { id: 'second' }])
const user = { id: 'player' }

const router = createRouter()
  .post('/api/v1/scores/batch', batchHandler)
  .post('/api/v1/scores', scoreHandler)
const server = createServer(toNodeListener(createApp().use(requestBodyMiddleware).use(router)))
await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
const { port } = server.address() as { port: number }

afterAll(async () => {
  await new Promise((resolve) => server.close(resolve))
  client.close()
})
beforeEach(async () => {
  await db.delete(schema.bestScores)
  await db.delete(schema.scores)
  await db.delete(schema.charts)
  await db.delete(schema.authRateLimits)
  await db.delete(schema.userModeration)
  await db.delete(schema.chartModeration)
  await db.delete(schema.irClientVersionPolicies)
  await db.delete(schema.deviceKeys)
  await db.delete(schema.deletedScoreTombstones)
})

function submission(key: string, chart = 'a'): IrScoreSubmission {
  const counts = { pgreat: 0, great: 0, good: 0, bad: 0, poor: 0, empty_poor: 0 }
  return {
    client: { name: 'bmz', version: '0.5.5', platform: 'windows' },
    chart: { sha256: chart.repeat(64).slice(0, 64), title: `chart ${chart}` },
    rule: {
      play_mode: 'normal',
      key_mode: '7k',
      gauge: 'normal',
      ln_policy: 'ForceLn',
      effective_ln_mode: 'ln',
      rule_mode: 'Beatoraja',
      judge_algorithm: 'combo',
      scoring: 'bms_ex_score_v1',
    },
    result: {
      clear: 'clear',
      played_at: 1_700_000_000,
      judges: { fast: { ...counts, pgreat: 100 }, slow: counts },
      ex_score: 200,
      max_combo: 100,
      notes: 100,
      min_bp: 0,
      min_cb: 0,
    },
    play_options: { device_type: 'keyboard' },
    idempotency_key: key,
  }
}

/** ex / clear / BP / CB / combo をそれぞれ変えたスコア。 */
function played(
  key: string,
  values: { ex: number; clear?: string; bp?: number; cb?: number; combo?: number },
  chart = 'a',
) {
  const payload = submission(key, chart)
  const bad = values.bp ?? 0
  payload.result.judges.fast.pgreat = Math.floor(values.ex / 2)
  payload.result.judges.fast.great = values.ex % 2
  payload.result.judges.fast.bad = values.cb ?? bad
  payload.result.judges.fast.empty_poor = bad - (values.cb ?? bad)
  payload.result.ex_score = values.ex
  payload.result.clear = values.clear ?? 'clear'
  payload.result.max_combo = values.combo ?? 100
  payload.result.min_bp = bad
  payload.result.min_cb = values.cb ?? bad
  payload.result.played_at = Number(payload.result.played_at) + values.ex
  return payload
}

async function post(path: string, body: unknown, userId = 'player', raw?: string) {
  return fetch(`http://127.0.0.1:${port}${path}`, {
    method: 'POST',
    body: raw ?? JSON.stringify(body),
    headers: { 'content-type': 'application/json', 'x-test-user': userId },
  })
}

async function postBatch(scores: unknown[], userId = 'player') {
  const response = await post('/api/v1/scores/batch', { scores }, userId)
  return {
    status: response.status,
    headers: response.headers,
    body: (await response.json()) as IrBatchSubmitResponse & {
      statusCode?: number
      data?: { code?: string; max_scores?: number }
    },
  }
}

async function scoreRows() {
  return db.select().from(schema.scores)
}

/** スコア ID を idempotency key に置き換え、受信時刻など送り方で変わる値を除いた DB の状態。 */
async function comparableState() {
  const scores = await db.select().from(schema.scores)
  const keyById = new Map(scores.map((row) => [row.id, row.idempotencyKey]))
  const byKey = (id: string | null) => (id ? keyById.get(id) : id)
  const bests = await db.select().from(schema.bestScores)
  const charts = await db.select().from(schema.charts)
  return {
    scores: scores
      .map(({ id: _id, serverReceivedAt: _received, createdAt: _created, ...row }) => row)
      .sort((a, b) => a.idempotencyKey.localeCompare(b.idempotencyKey)),
    bests: bests
      .map(
        ({
          id: _id,
          serverReceivedAt: _received,
          updatedAt: _updated,
          scoreId,
          bestExScoreId,
          bestClearScoreId,
          bestMaxComboScoreId,
          bestMinBpScoreId,
          bestMinCbScoreId,
          ...row
        }) => ({
          ...row,
          score: byKey(scoreId),
          ex: byKey(bestExScoreId),
          clear: byKey(bestClearScoreId),
          combo: byKey(bestMaxComboScoreId),
          bp: byKey(bestMinBpScoreId),
          cb: byKey(bestMinCbScoreId),
        }),
      )
      .sort((a, b) => stableStringify(a).localeCompare(stableStringify(b))),
    charts: charts
      .map(({ createdAt: _created, updatedAt: _updated, ...row }) => row)
      .sort((a, b) => a.sha256.localeCompare(b.sha256)),
  }
}

/**
 * best が保存済みの履歴から作り直した値と一致し、各 provenance ID がその値を出したスコアを指す。
 * 同値の場合も、履歴から再構築した各項目の参照先と一致する。
 */
async function expectBestsMatchHistory() {
  const history = await db.select().from(schema.scores).where(eq(schema.scores.accepted, true))
  const rebuilt = bestRowsFromHistory(
    history.map((row) => ({
      ...rowToBestScoreRow({
        player_id: row.playerId,
        chart_sha256: row.chartSha256,
        score_id: row.id,
        ex_score: row.exScore,
        clear_type: row.clearType,
        clear_rank: row.clearRank,
        max_combo: row.maxCombo,
        min_bp: row.minBp,
        min_cb: row.minCb,
        device_type: row.deviceType,
        gauge: row.gauge,
        ln_policy: row.lnPolicy,
        effective_ln_mode: row.effectiveLnMode,
        double_option: row.doubleOption,
        rule_mode: row.ruleMode,
        scoring: row.scoring,
        played_at: row.playedAt,
        server_received_at: row.serverReceivedAt,
        verification: row.verification,
      }),
      id: row.id,
    })),
  )
  const stored = await db.select().from(schema.bestScores)
  const values = (row: {
    player: string
    chart: string
    ex: number
    clear: number
    combo: number
    bp: number
    cb: number
  }) => stableStringify(row)
  expect(
    stored
      .map((row) =>
        values({
          player: row.playerId,
          chart: row.chartSha256,
          ex: row.exScore,
          clear: row.clearRank,
          combo: row.maxCombo,
          bp: row.minBp,
          cb: row.minCb,
        }),
      )
      .sort(),
  ).toEqual(
    rebuilt
      .map((row) =>
        values({
          player: row.player_id,
          chart: row.chart_sha256,
          ex: row.ex_score,
          clear: row.clear_rank,
          combo: row.max_combo,
          bp: row.min_bp,
          cb: row.min_cb,
        }),
      )
      .sort(),
  )
  const scoreById = new Map(history.map((row) => [row.id, row]))
  const byRepresentative = new Map(rebuilt.map((row) => [row.score_id, row]))
  for (const best of stored) {
    expect(byRepresentative.get(best.scoreId)).toMatchObject({
      best_ex_score_id: best.bestExScoreId,
      best_clear_score_id: best.bestClearScoreId,
      best_max_combo_score_id: best.bestMaxComboScoreId,
      best_min_bp_score_id: best.bestMinBpScoreId,
      best_min_cb_score_id: best.bestMinCbScoreId,
    })
    expect(scoreById.get(best.bestExScoreId)?.exScore).toBe(best.exScore)
    expect(scoreById.get(best.bestClearScoreId)?.clearRank).toBe(best.clearRank)
    expect(scoreById.get(best.bestMaxComboScoreId)?.maxCombo).toBe(best.maxCombo)
    expect(scoreById.get(best.bestMinBpScoreId)?.minBp).toBe(best.minBp)
    expect(scoreById.get(best.bestMinCbScoreId)?.minCb).toBe(best.minCb)
  }
}

function signer() {
  const keys = generateKeyPairSync('ed25519')
  const publicKey = keys.publicKey.export({ format: 'der', type: 'spki' }).subarray(-32)
  return { privateKey: keys.privateKey, publicKeyHex: publicKey.toString('hex') }
}

function signed<T extends { evidence?: Record<string, unknown> }>(
  payload: T,
  keyId: string,
  privateKey: KeyObject,
): T {
  const hash = createHash('sha256').update(canonicalSubmissionJson(payload)).digest()
  payload.evidence = {
    schema: 'bmz-score-evidence-v1',
    public_key_id: keyId,
    canonical_hash: hash.toString('hex'),
    client_signature: sign(null, hash, privateKey).toString('base64url'),
  }
  return payload
}

function counterHash(value: string) {
  return createHash('sha256').update(value).digest('hex')
}

async function counters() {
  return (await db.select().from(schema.authRateLimits)).map((row) => ({
    action: row.action,
    scope: row.scope,
    attempts: row.attempts,
  }))
}

describe('batch request shape', () => {
  test('registers 1, several and 50 scores and returns results in request order', async () => {
    const one = await postBatch([submission('one', 'e')])
    expect(one.status).toBe(200)
    expect(one.body.results).toEqual([
      {
        index: 0,
        idempotency_key: 'one',
        status: 'created',
        accepted: true,
        score_id: expect.any(String),
        best_updated: true,
        updated_fields: {
          ex_score: true,
          clear: true,
          max_combo: true,
          min_bp: true,
          min_cb: true,
        },
        server_received_at: expect.any(String),
      },
    ])
    expect(one.body).not.toHaveProperty('rankings')

    const fifty = Array.from({ length: 50 }, (_, i) =>
      submission(`fifty-${i}`, (i % 16).toString(16)),
    )
    const response = await postBatch(fifty)
    expect(response.status).toBe(200)
    expect(response.body.results.map((result) => [result.index, result.status])).toEqual(
      fifty.map((_, i) => [i, 'created']),
    )
    expect(response.body.results.map((result) => result.idempotency_key)).toEqual(
      fifty.map((payload) => payload.idempotency_key),
    )
    const stored = await scoreRows()
    expect(stored).toHaveLength(51)
    for (const result of response.body.results) {
      expect(stored.find((row) => row.id === result.score_id)?.idempotencyKey).toBe(
        result.idempotency_key!,
      )
    }
  })

  test('rejects more than 50 scores or a malformed body as a whole without saving', async () => {
    const tooMany = await postBatch(
      Array.from({ length: 51 }, (_, i) => submission(`too-many-${i}`)),
    )
    expect(tooMany.status).toBe(400)
    expect(tooMany.body.data).toEqual({ code: 'BATCH_TOO_LARGE', max_scores: 50 })

    for (const body of [{ scores: [] }, {}, { scores: {} }, []]) {
      const response = await post('/api/v1/scores/batch', body)
      expect(response.status).toBe(400)
      expect(((await response.json()) as { data: { code: string } }).data.code).toBe(
        'INVALID_BATCH',
      )
    }
    const invalidJson = await post('/api/v1/scores/batch', undefined, 'player', '{"scores": [')
    expect(invalidJson.status).toBe(400)
    expect(await scoreRows()).toEqual([])
  })

  test('keeps the 256 KiB request body limit including the batch wrapper', async () => {
    for (const extra of [0, 1]) {
      const scores = Array.from({ length: 20 }, (_, i) => ({
        ...submission(`body-${extra}-${i}`),
        evidence: { padding: '' },
      }))
      const padding = MAX_REQUEST_BODY_BYTES + extra - Buffer.byteLength(JSON.stringify({ scores }))
      // 1件の evidence の上限（16 KiB）を超えないよう、各スコアに分けて埋める。
      const each = Math.floor(padding / scores.length)
      scores.forEach((payload, i) => {
        payload.evidence.padding = 'x'.repeat(each + (i === 0 ? padding - each * scores.length : 0))
      })
      const body = JSON.stringify({ scores })
      expect(Buffer.byteLength(body)).toBe(MAX_REQUEST_BODY_BYTES + extra)
      const response = await post('/api/v1/scores/batch', undefined, 'player', body)
      expect(response.status).toBe(extra ? 413 : 200)
    }
    expect(await scoreRows()).toHaveLength(20)
  })
})

describe('per-score results', () => {
  test('rejects invalid items individually and saves the rest', async () => {
    const missingKey = submission('unused') as Partial<IrScoreSubmission>
    delete missingKey.idempotency_key
    const badJudges = submission('bad-judges')
    badJudges.result.ex_score = 999
    const response = await postBatch([
      submission('valid-1'),
      missingKey,
      7,
      badJudges,
      submission('valid-2'),
    ])
    expect(response.status).toBe(200)
    expect(
      response.body.results.map((result) => [
        result.index,
        result.idempotency_key,
        result.status,
        result.error?.status,
        result.error?.code,
      ]),
    ).toEqual([
      [0, 'valid-1', 'created', undefined, undefined],
      [1, null, 'rejected', 400, 'INVALID_PAYLOAD'],
      [2, null, 'rejected', 400, 'INVALID_PAYLOAD'],
      [3, 'bad-judges', 'rejected', 400, 'INVALID_PAYLOAD'],
      [4, 'valid-2', 'created', undefined, undefined],
    ])
    expect((await scoreRows()).map((row) => row.idempotencyKey).sort()).toEqual([
      'valid-1',
      'valid-2',
    ])
  })

  test('resends return the stored score and a changed payload is a conflict', async () => {
    const original = await submitScore(user, validateScoreSubmission(submission('resend')), [], 10)
    const resend = submission('resend')
    resend.client.version = '0.6.0'
    resend.evidence = { regenerated: true }
    const changed = submission('resend')
    changed.result.max_combo = 99

    const first = await postBatch([resend])
    expect(first.body.results[0]).toEqual({
      index: 0,
      idempotency_key: 'resend',
      status: 'existing',
      accepted: true,
      score_id: original.score_id,
      best_updated: false,
      updated_fields: {
        ex_score: false,
        clear: false,
        max_combo: false,
        min_bp: false,
        min_cb: false,
      },
      server_received_at: original.server_received_at,
    })
    const conflict = await postBatch([changed])
    expect(conflict.body.results[0]).toMatchObject({
      status: 'rejected',
      error: { status: 409, code: 'IDEMPOTENCY_CONFLICT' },
    })
    expect(await scoreRows()).toHaveLength(1)
  })

  test('a key repeated in one batch is handled like a later resend', async () => {
    const changed = submission('dup-b')
    changed.result.max_combo = 99
    const response = await postBatch([
      submission('dup-a'),
      submission('dup-b'),
      submission('dup-a'),
      changed,
      submission('dup-c'),
    ])
    const [a, b, aAgain, bChanged, c] = response.body.results
    expect([a?.status, b?.status, aAgain?.status, bChanged?.status, c?.status]).toEqual([
      'created',
      'created',
      'existing',
      'rejected',
      'created',
    ])
    expect(aAgain?.score_id).toBe(a?.score_id)
    expect(bChanged?.error?.code).toBe('IDEMPOTENCY_CONFLICT')
    expect((await scoreRows()).map((row) => row.idempotencyKey).sort()).toEqual([
      'dup-a',
      'dup-b',
      'dup-c',
    ])
  })

  test('keeps an unmarked BATTLE AS score as history only', async () => {
    const legacy = submission('legacy-as')
    legacy.play_options.double_option = 'battle_auto_scratch'
    legacy.play_options.applied_double_option = 'battle_auto_scratch'
    const response = await postBatch([legacy, submission('normal')])
    expect(response.body.results[0]).toMatchObject({
      status: 'created',
      accepted: false,
      best_updated: false,
    })
    expect(response.body.results[1]).toMatchObject({ status: 'created', accepted: true })
    expect((await scoreRows()).map((row) => [row.idempotencyKey, row.accepted]).sort()).toEqual([
      ['legacy-as', false],
      ['normal', true],
    ])
    expect(await db.select().from(schema.bestScores)).toHaveLength(1)
    const retry = await postBatch([legacy])
    expect(retry.body.results[0]).toMatchObject({ status: 'existing', accepted: false })
  })

  test('breaks exact ties in one batch by score ID for every source', async () => {
    const batch = await submitScoreBatch(
      user,
      ['first', 'second', 'third'].map((key) => submission(key)),
    )
    const [winner, , loser] = batch.results.map((row) => row.score_id!).sort()
    expect(batch.results.map((row) => row.best_updated)).toEqual([true, false, false])
    const expected = {
      scoreId: winner,
      bestExScoreId: winner,
      bestClearScoreId: winner,
      bestMaxComboScoreId: winner,
      bestMinBpScoreId: winner,
      bestMinCbScoreId: winner,
    }
    expect((await db.select().from(schema.bestScores))[0]).toMatchObject(expected)
    await deleteSelfScoreById(user, loser!)
    expect((await db.select().from(schema.bestScores))[0]).toMatchObject(expected)
    await expectBestsMatchHistory()
  })

  test('compares missing play times numerically and migrates only stale sources once', async () => {
    const save = (score: IrScoreSubmission) =>
      submitScore(user, validateScoreSubmission(score), [], 10)
    const recent = submission('recent')
    recent.result.played_at = Math.floor(Date.now() / 1000) + 60
    const recentId = (await save(recent)).score_id!
    const earlier = submission('early')
    earlier.result.played_at = null
    earlier.play_options.device_type = 'controller'
    const winner = (await save(earlier)).score_id!
    const other = submission('other', 'b')
    await save(other)
    const rows = () => db.select().from(schema.bestScores).orderBy(schema.bestScores.chartSha256)
    const expected = await rows()
    expect(expected[0]).toMatchObject({
      scoreId: winner,
      bestClearScoreId: winner,
      deviceType: 'controller',
    })
    await expectBestsMatchHistory()
    await db
      .update(schema.bestScores)
      .set({
        scoreId: recentId,
        bestExScoreId: recentId,
        bestClearScoreId: recentId,
        bestMaxComboScoreId: winner,
        bestMinBpScoreId: winner,
        bestMinCbScoreId: winner,
        deviceType: 'keyboard',
        playedAt: new Date(1),
        serverReceivedAt: new Date(2),
      })
      .where(eq(schema.bestScores.scoreId, winner))
    const repair = await readFile(new URL('0028_resolve_best_score_ties.sql', migrations), 'utf8')
    await client.executeMultiple(repair)
    const repaired = await rows()
    expect(repaired[0]).toEqual({ ...expected[0], updatedAt: repaired[0]!.updatedAt })
    expect(repaired[1]).toEqual(expected[1]!)
    await client.executeMultiple(repair)
    expect(await rows()).toEqual(repaired)
    await expectBestsMatchHistory()
    await deleteSelfScoreById(user, recentId)
    expect((await rows())[0]).toMatchObject({ scoreId: winner, bestClearScoreId: winner })
  })

  test('breaks EX ties using the actual play before and after deleting a higher score', async () => {
    for (const [index, order] of ['abc', 'acb', 'bac', 'bca', 'cab', 'cba'].entries()) {
      const chart = String(index)
      const plays = [
        played(chart + 'a', { ex: 160, clear: 'easy_clear', bp: 5 }, chart),
        played(chart + 'b', { ex: 140, clear: 'hard_clear', bp: 1 }, chart),
        played(chart + 'c', { ex: 160, clear: 'clear', bp: 4 }, chart),
      ]
      const batch = await submitScoreBatch(
        user,
        Array.from(order, (id) => plays['abc'.indexOf(id)]),
      )
      const winner = batch.results[order.indexOf('c')]!
      const lamp = batch.results[order.indexOf('b')]!
      if (winner.status !== 'created' || lamp.status !== 'created')
        throw new Error('expected scores')
      const expected = {
        scoreId: winner.score_id,
        bestExScoreId: winner.score_id,
        bestClearScoreId: lamp.score_id,
        bestMinBpScoreId: lamp.score_id,
      }
      const best = async () =>
        (
          await db
            .select()
            .from(schema.bestScores)
            .where(eq(schema.bestScores.chartSha256, chart.repeat(64)))
        )[0]
      expect(await best()).toMatchObject(expected)
      const higher = played(chart + 'higher', { ex: 180 }, chart)
      const saved = await submitScore(user, validateScoreSubmission(higher), [], 10)
      await deleteSelfScoreById(user, saved.score_id!)
      expect(await best()).toMatchObject(expected)
    }
  })

  test('repairs a legacy EX representative before comparing later tied submissions', async () => {
    const save = (score: IrScoreSubmission) =>
      submitScore(user, validateScoreSubmission(score), [], 10)
    const first = await save(played('first', { ex: 160, clear: 'easy_clear', bp: 8 }))
    await save(played('lamp', { ex: 140, clear: 'hard_clear', bp: 1 }))
    const winner = played('winner', { ex: 160, clear: 'clear', bp: 4 })
    winner.play_options.device_type = 'controller'
    winner.result.played_at = Number(winner.result.played_at) + 1
    const saved = await save(winner)
    const other = played('other', { ex: 160, clear: 'hard_clear', bp: 0 })
    other.rule.ln_policy = 'ForceCn'
    other.rule.effective_ln_mode = 'cn'
    await save(other)
    const bests = () => db.select().from(schema.bestScores).orderBy(schema.bestScores.lnPolicy)
    const expected = await bests()
    // The old upsert retained the first representative after seeing the independent lamp.
    await db
      .update(schema.bestScores)
      .set({
        scoreId: first.score_id!,
        bestExScoreId: first.score_id!,
        deviceType: 'keyboard',
        playedAt: null,
        serverReceivedAt: new Date(0),
      })
      .where(eq(schema.bestScores.scoreId, saved.score_id!))
    const repair = await readFile(
      new URL('0027_repair_best_score_representatives.sql', migrations),
      'utf8',
    )
    await client.executeMultiple(repair)
    const repaired = await bests()
    expect(repaired.map(({ updatedAt: _, ...row }) => row)).toEqual(
      expected.map(({ updatedAt: _, ...row }) => row),
    )
    await client.executeMultiple(repair)
    expect(await bests()).toEqual(repaired)
    await save(played('later', { ex: 160, clear: 'clear', bp: 6 }))
    expect(await bests()).toEqual(repaired)
  })

  test('uses the lamp play time across rules even when the EX representative came later', async () => {
    const firstLamp = played('first-lamp', { ex: 110, clear: 'hard_clear', combo: 90 })
    const otherLamp = played('other-lamp', { ex: 140, clear: 'hard_clear', combo: 90 })
    otherLamp.rule.ln_policy = 'ForceCn'
    otherLamp.rule.effective_ln_mode = 'cn'
    const ex = played('ex', { ex: 160, clear: 'clear', combo: 80 })
    const batch = await submitScoreBatch(user, [ex, otherLamp, firstLamp])
    const read = async () =>
      (await getRanking(user, ex.chart.sha256, parseRankingQuery({}))).ranking
    const cached = await read()
    expect(cached.entries[0]!.score.source_score_ids).toMatchObject({
      ex_score: batch.results[0]!.score_id,
      clear: batch.results[2]!.score_id,
      max_combo: batch.results
        .slice(1)
        .map((row) => row.score_id!)
        .sort()[0],
    })
    await db.delete(schema.bestScores)
    expect(await read()).toEqual(cached)
  })

  test('keeps independent bests out of single submission and cross-rule tie breaks', async () => {
    const save = (score: IrScoreSubmission) =>
      submitScore(user, validateScoreSubmission(score), [], 10)
    await save(played('first', { ex: 160, clear: 'easy_clear', bp: 6 }))
    const lamp = await save(played('lamp', { ex: 140, clear: 'hard_clear', bp: 1 }))
    const better = await save(played('better', { ex: 160, clear: 'easy_clear', bp: 4 }))
    expect((await db.select().from(schema.bestScores))[0]?.scoreId).toBe(better.score_id)
    const other = played('other', { ex: 160, clear: 'clear', bp: 5 })
    other.rule.ln_policy = 'ForceCn'
    other.rule.effective_ln_mode = 'cn'
    const winner = await save(other)
    const { ranking } = await getRanking(user, other.chart.sha256, parseRankingQuery({}))
    expect(ranking.entries[0]?.score).toMatchObject({
      score_id: winner.score_id,
      source_score_ids: { ex_score: winner.score_id, clear: lamp.score_id },
    })
  })

  test('matches the final state and results of sequential single submissions', async () => {
    const legacy = played('mix-legacy', { ex: 150 })
    legacy.play_options.double_option = 'battle_auto_scratch'
    legacy.play_options.applied_double_option = 'battle_auto_scratch'
    const other = submission('mix-other', 'b')
    other.play_options.double_option = 'flip'
    const sequence = [
      played('mix-1', { ex: 150, clear: 'easy_clear', bp: 10, cb: 6, combo: 40 }),
      played('mix-2', { ex: 140, clear: 'hard_clear', bp: 12, cb: 4, combo: 30 }),
      played('mix-3', { ex: 150, clear: 'easy_clear', bp: 8, cb: 7, combo: 50 }),
      other,
      played('mix-4', { ex: 160, clear: 'failed', bp: 20, cb: 9, combo: 20 }),
      legacy,
      played('mix-1', { ex: 150, clear: 'easy_clear', bp: 10, cb: 6, combo: 40 }),
      played('mix-5', { ex: 160, clear: 'clear', bp: 3, cb: 2, combo: 99 }, 'b'),
      played('mix-6', { ex: 120, clear: 'ex_hard_clear', bp: 1, cb: 1, combo: 100 }),
    ]
    sequence[3]!.chart.title = 'other metadata'

    const single: IrSubmitResponse[] = []
    for (const payload of sequence) {
      single.push(
        await submitScore(user, validateScoreSubmission(structuredClone(payload)), [], 10),
      )
    }
    const expected = await comparableState()

    await db.delete(schema.bestScores)
    await db.delete(schema.scores)
    await db.delete(schema.charts)
    const batch = await submitScoreBatch(user, structuredClone(sequence))
    expect(await comparableState()).toEqual(expected)
    await expectBestsMatchHistory()

    const project = (result: IrSubmitResponse | IrBatchScoreResult) => ({
      accepted: result.accepted,
      best_updated: result.best_updated,
      updated_fields: result.updated_fields,
    })
    expect(batch.results.map(project)).toEqual(single.map(project))
    expect(batch.results.map((result) => result.status)).toEqual([
      'created',
      'created',
      'created',
      'created',
      'created',
      'created',
      'existing',
      'created',
      'created',
    ])
    expect(batch.results[6]?.score_id).toBe(batch.results[0]?.score_id)
  })

  test('rejects invalid play times without losing valid scores in either write chunk', async () => {
    const scores = Array.from({ length: BATCH_WRITE_CHUNK_SCORES + 4 }, (_, i) =>
      submission(`time-${i}`),
    )
    scores[0]!.result.played_at = 'not-a-date'
    scores[BATCH_WRITE_CHUNK_SCORES + 1]!.result.played_at = 9e12
    const { status, body } = await postBatch(scores)
    expect(status).toBe(200)
    for (const [index, score] of scores.entries()) {
      const result = body.results[index]!
      expect(result.idempotency_key).toBe(score.idempotency_key)
      if (index === 0 || index === BATCH_WRITE_CHUNK_SCORES + 1) {
        expect(result.status).toBe('rejected')
        expect(result.error?.status).toBe(400)
        expect(result.error?.message).toContain('result.played_at')
      } else {
        expect(result.status).toBe('created')
      }
    }
    expect(await scoreRows()).toHaveLength(scores.length - 2)
    await expectBestsMatchHistory()
  })

  test('splits writes into chunks and keeps bests ordered across them', async () => {
    const scores = Array.from({ length: BATCH_WRITE_CHUNK_SCORES * 2 }, (_, i) =>
      played(`chunk-${i}`, { ex: 100 + ((i * 37) % 50), bp: (i * 7) % 11, combo: (i * 13) % 90 }),
    )
    const response = await submitScoreBatch(user, scores)
    expect(response.results.every((result) => result.status === 'created')).toBe(true)
    await expectBestsMatchHistory()
  })
})

describe('verification, moderation and client version', () => {
  test('verifies each signature with the player’s active device keys', async () => {
    const own = signer()
    const revoked = signer()
    const foreign = signer()
    await db.insert(schema.deviceKeys).values([
      { id: 'own', playerId: 'player', publicKey: own.publicKeyHex },
      { id: 'revoked', playerId: 'player', publicKey: revoked.publicKeyHex, revokedAt: new Date() },
      { id: 'foreign', playerId: 'second', publicKey: foreign.publicKeyHex },
    ])
    const backfill = submission('sig-backfill')
    backfill.play_options.submission_source = 'local_backfill'
    const tampered = signed(submission('sig-tampered'), 'own', own.privateKey)
    tampered.result.max_combo = 99
    const wrongKey = signed(submission('sig-wrong'), 'own', foreign.privateKey)
    const response = await submitScoreBatch(user, [
      signed(submission('sig-play'), 'own', own.privateKey),
      signed(backfill, 'own', own.privateKey),
      tampered,
      wrongKey,
      signed(submission('sig-revoked'), 'revoked', revoked.privateKey),
      signed(submission('sig-foreign'), 'foreign', foreign.privateKey),
      { ...submission('sig-malformed'), evidence: { client_signature: 1 } },
      submission('sig-none'),
    ])
    expect(
      response.results.map((result) => [result.idempotency_key, result.status, result.error?.code]),
    ).toEqual([
      ['sig-play', 'created', undefined],
      ['sig-backfill', 'created', undefined],
      ['sig-tampered', 'rejected', 'INVALID_EVIDENCE'],
      ['sig-wrong', 'rejected', 'INVALID_EVIDENCE'],
      ['sig-revoked', 'rejected', 'INVALID_EVIDENCE'],
      ['sig-foreign', 'rejected', 'INVALID_EVIDENCE'],
      ['sig-malformed', 'rejected', 'INVALID_EVIDENCE'],
      ['sig-none', 'created', undefined],
    ])
    expect((await scoreRows()).map((row) => [row.idempotencyKey, row.verification]).sort()).toEqual(
      [
        ['sig-backfill', 'signed_backfill'],
        ['sig-none', 'unverified'],
        ['sig-play', 'verified_play'],
      ],
    )
  })

  test('a suspended account is rejected as a whole and a blocked chart per score', async () => {
    await submitScore(user, validateScoreSubmission(submission('hidden-old', 'c')), [], 10)
    await db.insert(schema.chartModeration).values([
      {
        chartSha256: 'b'.repeat(64),
        status: 'blocked',
        lastChangeId: 'test',
        updatedBy: 'admin',
        updatedAt: new Date(),
      },
      {
        chartSha256: 'c'.repeat(64),
        status: 'hidden',
        lastChangeId: 'test',
        updatedBy: 'admin',
        updatedAt: new Date(),
      },
    ])
    const response = await postBatch([
      submission('allowed', 'a'),
      submission('blocked', 'b'),
      submission('hidden-old', 'c'),
    ])
    expect(
      response.body.results.map((result) => [
        result.status,
        result.error?.status,
        result.error?.code,
      ]),
    ).toEqual([
      ['created', undefined, undefined],
      ['rejected', 403, 'CHART_BLOCKED'],
      ['rejected', 403, 'CHART_HIDDEN'],
    ])

    await db.insert(schema.userModeration).values({
      userId: 'player',
      status: 'submit_suspended',
      lastChangeId: 'test',
      updatedBy: 'admin',
      updatedAt: new Date(),
    })
    const suspended = await postBatch([submission('allowed'), submission('after-suspension')])
    expect(suspended.status).toBe(403)
    expect(suspended.body.data?.code).toBe('ACCOUNT_SUSPENDED')
    expect((await scoreRows()).map((row) => row.idempotencyKey).sort()).toEqual([
      'allowed',
      'hidden-old',
    ])
  })

  test('applies the minimum BMZ Player version per score after the resend check', async () => {
    await submitScore(user, validateScoreSubmission(submission('old-saved')), [], 10)
    await db.insert(schema.irClientVersionPolicies).values({
      revision: 1,
      minimumVersion: '0.6.0',
      updatedBy: 'player',
      updatedAt: new Date(),
    })
    const other = submission('other-client')
    other.client = { name: 'other', version: '0.1.0', platform: 'linux' }
    const current = submission('current')
    current.client.version = '0.6.0'
    const response = await submitScoreBatch(user, [
      submission('old-saved'),
      submission('old-new'),
      other,
      current,
    ])
    expect(response.results.map((result) => [result.status, result.error])).toEqual([
      ['existing', undefined],
      [
        'rejected',
        {
          status: 422,
          message: 'BMZ Player v0.6.0 or later is required for score submission',
          code: 'CLIENT_VERSION_UNSUPPORTED',
          minimum_version: '0.6.0',
        },
      ],
      ['created', undefined],
      ['created', undefined],
    ])
  })
})

describe('concurrency and failures', () => {
  test('concurrent single and batch submissions store each key once', async () => {
    const keys = Array.from({ length: 30 }, (_, i) =>
      played(`race-${i}`, { ex: 100 + i, bp: 30 - i }),
    )
    const [first, second, ...singles] = await Promise.all([
      submitScoreBatch(user, keys.slice(0, 20)),
      submitScoreBatch(user, keys.slice(10, 30)),
      ...[5, 15, 25].map((i) =>
        submitScore(user, validateScoreSubmission(structuredClone(keys[i]!)), [], 10),
      ),
    ])
    const stored = await scoreRows()
    expect(stored.map((row) => row.idempotencyKey).sort()).toEqual(
      keys.map((payload) => payload.idempotency_key).sort(),
    )
    const idByKey = new Map(stored.map((row) => [row.idempotencyKey, row.id]))
    for (const result of [...first!.results, ...second!.results]) {
      expect(['created', 'existing']).toContain(result.status)
      expect(result.score_id).toBe(idByKey.get(result.idempotency_key!)!)
    }
    for (const [n, response] of singles.entries()) {
      expect(response.score_id).toBe(idByKey.get(`race-${[5, 15, 25][n]}`)!)
    }
    await expectBestsMatchHistory()
  })

  test('retries the remaining scores when another request saved one of the keys first', async () => {
    const original = db.batch.bind(db)
    let raced = false
    let calls = 0
    const batch = spyOn(db, 'batch').mockImplementation((async (statements: never) => {
      // 読み取りの後、最初の書き込みの直前に別の要求が同じ key を確定させる。
      if (++calls === 2) {
        raced = true
        await submitScore(user, validateScoreSubmission(played('lost-race', { ex: 180 })), [], 10)
      }
      return original(statements)
    }) as typeof db.batch)
    try {
      const response = await submitScoreBatch(user, [
        played('won-race', { ex: 170 }),
        played('lost-race', { ex: 180 }),
        played('after-race', { ex: 190 }),
      ])
      expect(response.results.map((result) => result.status)).toEqual([
        'created',
        'existing',
        'created',
      ])
    } finally {
      batch.mockRestore()
    }
    expect(raced).toBe(true)
    expect((await scoreRows()).map((row) => row.idempotencyKey).sort()).toEqual([
      'after-race',
      'lost-race',
      'won-race',
    ])
    await expectBestsMatchHistory()
  })

  test('rejects scores the player deleted and saves the rest of the batch', async () => {
    const deleted = played('deleted-key', { ex: 190 })
    const stored = await submitScore(user, validateScoreSubmission(deleted), [], 10)
    await deleteSelfScoreById(user, stored.score_id!)

    const { status, body } = await postBatch([
      played('before-delete', { ex: 150 }),
      deleted,
      played('new-play', { ex: 160 }),
    ])

    expect(status).toBe(200)
    expect(body.results.map((result) => result.status)).toEqual(['created', 'rejected', 'created'])
    expect(body.results[1]).toEqual({
      index: 1,
      idempotency_key: 'deleted-key',
      status: 'rejected',
      error: {
        status: 410,
        message: 'This score was previously deleted by the player',
        code: 'SCORE_DELETED',
      },
    })
    expect((await scoreRows()).map((row) => row.idempotencyKey).sort()).toEqual([
      'before-delete',
      'new-play',
    ])
    await expectBestsMatchHistory()
    // 単発 API と同じ判定になり、同じバッチを送り直しても削除済みの投稿は復活しない。
    expect((await post('/api/v1/scores', deleted)).status).toBe(410)
    const again = await postBatch([deleted, played('before-delete', { ex: 150 })])
    expect(again.body.results.map((result) => result.status)).toEqual(['rejected', 'existing'])
    expect(await scoreRows()).toHaveLength(2)
  })

  test('a deletion between the checks and the write rejects only the deleted score', async () => {
    const deleted = played('deleted-during-write', { ex: 180 })
    const original = db.batch.bind(db)
    let raced = false
    let calls = 0
    const batch = spyOn(db, 'batch').mockImplementation((async (statements: never) => {
      // 読み取りの後、最初の書き込みの直前に、同じ key の投稿が別の要求で確定して削除される。
      if (++calls === 2) {
        raced = true
        const stored = await submitScore(user, validateScoreSubmission(deleted), [], 10)
        await deleteSelfScoreById(user, stored.score_id!)
      }
      return original(statements)
    }) as typeof db.batch)
    let response: IrBatchSubmitResponse
    try {
      response = await submitScoreBatch(user, [
        played('kept-before', { ex: 170 }),
        deleted,
        played('kept-after', { ex: 190 }),
      ])
    } finally {
      batch.mockRestore()
    }
    expect(raced).toBe(true)
    expect(response.results.map((result) => result.status)).toEqual([
      'created',
      'rejected',
      'created',
    ])
    expect(response.results[1]!.status === 'rejected' && response.results[1]!.error.code).toBe(
      'SCORE_DELETED',
    )
    expect((await scoreRows()).map((row) => row.idempotencyKey).sort()).toEqual([
      'kept-after',
      'kept-before',
    ])
    await expectBestsMatchHistory()
  })

  test('a failed write returns temporary failures for the scores that were not saved', async () => {
    const original = db.batch.bind(db)
    // 読み取り → 1つ目の chunk → 2つ目の chunk の順に呼ばれる。2つ目の chunk だけを失敗させる。
    let calls = 0
    const batch = spyOn(db, 'batch').mockImplementation((async (statements: never) => {
      if (++calls === 3) {
        throw new Error('D1_ERROR: storage temporarily unavailable')
      }
      return original(statements)
    }) as typeof db.batch)
    const error = spyOn(console, 'error').mockImplementation(() => {})
    const scores = Array.from({ length: BATCH_WRITE_CHUNK_SCORES + 5 }, (_, i) =>
      submission(`partial-${i}`, (i % 16).toString(16)),
    )
    let response
    try {
      response = await submitScoreBatch(user, scores)
    } finally {
      batch.mockRestore()
      error.mockRestore()
    }
    const statuses = response.results.map((result) => result.status)
    expect(statuses.slice(0, BATCH_WRITE_CHUNK_SCORES).every((s) => s === 'created')).toBe(true)
    expect(response.results.slice(BATCH_WRITE_CHUNK_SCORES)).toEqual(
      scores.slice(BATCH_WRITE_CHUNK_SCORES).map((payload, i) => ({
        index: BATCH_WRITE_CHUNK_SCORES + i,
        idempotency_key: payload.idempotency_key,
        status: 'failed',
        error: {
          status: 503,
          message: 'score was not saved; retry with the same idempotency key',
          code: 'TEMPORARY_FAILURE',
        },
      })),
    )
    expect(await scoreRows()).toHaveLength(BATCH_WRITE_CHUNK_SCORES)
    const retry = await submitScoreBatch(user, scores)
    expect(retry.results.map((result) => result.status)).toEqual(
      scores.map((_, i) => (i < BATCH_WRITE_CHUNK_SCORES ? 'existing' : 'created')),
    )
  })

  test('local backfill cleanup and batch submissions keep bests consistent with history', async () => {
    const backfills = Array.from({ length: 6 }, (_, i) => {
      const payload = played(`cleanup-${i}`, { ex: 150 + i, bp: 10 - i })
      payload.play_options.submission_source = 'local_backfill'
      return payload
    })
    const saved = await submitScoreBatch(user, backfills)
    const ids = saved.results.map((result) => result.score_id!)
    const [cleanup, batch] = await Promise.all([
      deleteLocalBackfillScores(user, ids.slice(0, 4)),
      submitScoreBatch(
        user,
        Array.from({ length: 10 }, (_, i) => played(`cleanup-new-${i}`, { ex: 140 + i * 3 })),
      ),
    ])
    expect(cleanup.deleted_score_ids.sort()).toEqual(ids.slice(0, 4).sort())
    expect(batch.results.every((result) => result.status === 'created')).toBe(true)
    expect(await scoreRows()).toHaveLength(12)
    await expectBestsMatchHistory()
  })

  test('attestation of a batch score updates its best verification', async () => {
    const own = signer()
    await db.insert(schema.deviceKeys).values({
      id: 'attest',
      playerId: 'player',
      publicKey: own.publicKeyHex,
    })
    const response = await submitScoreBatch(user, [played('attested', { ex: 190 })])
    const scoreId = response.results[0]!.score_id!
    const [attestation] = await Promise.all([
      attestScore(
        user,
        scoreId,
        signed(
          { score_id: scoreId, purpose: 'score_attestation' as const, evidence: {} },
          'attest',
          own.privateKey,
        ),
      ),
      submitScoreBatch(user, [played('attest-lower', { ex: 100 })]),
    ])
    expect(attestation.verification).toBe('verified_play')
    const [best] = await db
      .select()
      .from(schema.bestScores)
      .where(and(eq(schema.bestScores.playerId, 'player')))
    expect(best).toMatchObject({ scoreId, verification: 'verified_play' })
  })
})

describe('score submission rate limit', () => {
  test('counts scores, not requests, including invalid and repeated items', async () => {
    const response = await postBatch([
      submission('count-1'),
      submission('count-1'),
      { invalid: true },
      submission('count-2'),
    ])
    expect(response.status).toBe(200)
    expect((await counters()).sort((a, b) => a.action.localeCompare(b.action))).toEqual([
      { action: 'score_submit', scope: 'user', attempts: 4 },
      { action: 'score_submit', scope: 'ip', attempts: 4 },
      { action: 'score_submit_burst', scope: 'user', attempts: 4 },
    ])
    const single = await post('/api/v1/scores', submission('count-3'))
    expect(single.status).toBe(200)
    expect(
      (await counters()).filter((row) => row.action === 'score_submit').map((row) => row.attempts),
    ).toEqual([5, 5])
  })

  test('shares the 15-minute budget with the single API and saves nothing when limited', async () => {
    const windowStart = new Date(
      Math.floor(Date.now() / RATE_LIMIT_WINDOW_MS) * RATE_LIMIT_WINDOW_MS,
    )
    await db.insert(schema.authRateLimits).values({
      action: 'score_submit',
      scope: 'user',
      scopeHash: counterHash('player'),
      windowStart,
      attempts: SCORE_SUBMIT_RATE_LIMIT.user - 3,
      updatedAt: new Date(),
    })
    const limited = await postBatch([
      submission('limit-1'),
      submission('limit-2'),
      submission('limit-3'),
      submission('limit-4'),
    ])
    expect(limited.status).toBe(429)
    const retryAfter = Number(limited.headers.get('retry-after'))
    expect(retryAfter).toBeGreaterThanOrEqual(1)
    expect(retryAfter).toBeLessThanOrEqual(RATE_LIMIT_WINDOW_MS / 1000)
    const single = await post('/api/v1/scores', submission('limit-single'))
    expect(single.status).toBe(429)
    expect(await scoreRows()).toEqual([])

    // 別のユーザーは同じ IP の予算が残る限り送れる。
    const other = await postBatch([submission('other-user')], 'second')
    expect(other.status).toBe(200)
  })

  test('limits short bursts of batch submissions', async () => {
    const now = Date.now()
    await db.insert(schema.authRateLimits).values({
      action: 'score_submit_burst',
      scope: 'user',
      scopeHash: counterHash('player'),
      windowStart: new Date(
        Math.floor(now / SCORE_SUBMIT_BURST_LIMIT.windowMs) * SCORE_SUBMIT_BURST_LIMIT.windowMs,
      ),
      attempts: SCORE_SUBMIT_BURST_LIMIT.user - 1,
      updatedAt: new Date(now),
    })
    const limited = await postBatch([submission('burst-1'), submission('burst-2')])
    expect(limited.status).toBe(429)
    expect(Number(limited.headers.get('retry-after'))).toBeLessThanOrEqual(60)
    expect(await scoreRows()).toEqual([])
  })

  test('prunes expired counters once per user window instead of on every submission', async () => {
    const expired = () =>
      db.insert(schema.authRateLimits).values({
        action: 'login',
        scope: 'ip',
        scopeHash: `expired-${Math.random()}`,
        windowStart: new Date(0),
        attempts: 1,
        updatedAt: new Date(Date.now() - RATE_LIMIT_WINDOW_MS * 5),
      })
    await expired()
    await postBatch([submission('prune-1')])
    expect((await counters()).some((row) => row.action === 'login')).toBe(false)
    await expired()
    await postBatch([submission('prune-2')])
    await post('/api/v1/scores', submission('prune-3'))
    expect((await counters()).some((row) => row.action === 'login')).toBe(true)
  })
})

test('a 50-score batch uses a fixed number of database round trips', async () => {
  const execute = spyOn(client, 'execute')
  const batch = spyOn(client, 'batch')
  try {
    const response = await postBatch(
      Array.from({ length: 50 }, (_, i) => submission(`trips-${i}`, (i % 8).toString(16))),
    )
    expect(response.status).toBe(200)
    // rate limit（1）、期限切れの削除（1）、読み取り（1）、書き込み（50 / 25 = 2）。
    expect({ execute: execute.mock.calls.length, batch: batch.mock.calls.length }).toEqual({
      execute: 1,
      batch: 4,
    })
  } finally {
    execute.mockRestore()
    batch.mockRestore()
  }
})
