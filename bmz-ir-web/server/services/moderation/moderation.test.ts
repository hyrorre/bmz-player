import { afterAll, afterEach, beforeEach, describe, expect, mock, spyOn, test } from 'bun:test'
import { createClient } from '@libsql/client'
import { drizzle } from 'drizzle-orm/libsql'
import { and, eq, isNull } from 'drizzle-orm'
import { SQLiteRaw } from 'drizzle-orm/sqlite-core/query-builders/raw'
import * as h3 from 'h3'
import type { H3Event } from 'h3'
import { readdir, readFile } from 'node:fs/promises'
import * as schema from '../../db/schema'
import type { IrScoreSubmission } from '../../../shared/types/ir'

// 実際の migration を適用した in-memory SQLite で、認証・送信・公開読み取り・管理操作を通して確認する。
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
// 本番の D1 の batch は、bind できるクエリビルダーしか受け付けない。libsql は `db.run(sql)` の
// raw query も batch に載せられてしまうため、テストでも D1 と同じ制約を課す。
const libsqlBatch = db.batch.bind(db)
db.batch = ((statements: Parameters<typeof db.batch>[0]) => {
  for (const statement of statements) {
    if (statement instanceof SQLiteRaw) {
      throw new TypeError('D1 batch cannot bind raw SQL statements')
    }
  }
  return libsqlBatch(statements)
}) as typeof db.batch
mock.module('hub:db', () => ({ db, schema }))
const deleteBlob = mock(async () => {})
mock.module('hub:blob', () => ({ blob: { delete: deleteBlob, del: deleteBlob } }))

const runtimeConfig = {
  ir: { adminUserIds: 'admin', providerKey: 'bmz-test' },
  session: { name: 'bmz-session' },
}
Object.assign(globalThis, {
  defineEventHandler: (handler: unknown) => handler,
  getRouterParam: h3.getRouterParam,
  getRequestURL: h3.getRequestURL,
  getHeader: h3.getHeader,
  readBody: h3.readBody,
  createError: h3.createError,
  useRuntimeConfig: () => runtimeConfig,
  getUserSession: async () => ({}),
  setUserSession: async () => undefined,
  clearUserSession: async () => undefined,
  verifyPassword: async (hash: string, password: string) => hash === `hash:${password}`,
  hashPassword: async (password: string) => `hash:${password}`,
})

const migrations = new URL('../../../../server/db/migrations/sqlite/', import.meta.url)
for (const name of (await readdir(migrations)).filter((name) => name.endsWith('.sql')).sort()) {
  await client.executeMultiple(await readFile(new URL(name, migrations), 'utf8'))
}

const { submitScore } = await import('../ir/submission')
const { getRanking, parseRankingQuery } = await import('../ir')
const { submitCourseScore, computeCourseHash } = await import('../course_ir')
const { loadDailyReport } = await import('../daily_report')
const { loadRivalComparison, loadRivalLists, rivalTargetExists } = await import('../rivals')
const { lookupChartSha256ByMd5 } = await import('../charts')
const {
  createAuthTokens,
  findUserByAccessToken,
  findUserByWebSession,
  hashToken,
  listUserSessions,
  revokeToken,
  revokeUserSessionById,
  revokeUserSessions,
  revokeWebSession,
  rotateRefreshToken,
} = await import('../../utils/auth_tokens')
const { resolveIrUser, requireIrUser } = await import('../../utils/auth')
const { requireIrAdmin } = await import('../../utils/admin')
const { IrModerationError, assertCanSubmit } = await import('./enforcement')
const {
  changeChartModeration,
  changeUserModeration,
  getChartModerationDetail,
  listAuditLogs,
  parsePage,
  searchCharts,
  searchUsers,
} = await import('./admin')
const loginHandler = (await import('../../api/v1/auth/login.post')).default as Handler
const refreshHandler = (await import('../../api/v1/auth/refresh.post')).default as Handler
const logoutHandler = (await import('../../api/v1/auth/logout.post')).default as Handler
const registerHandler = (await import('../../api/v1/auth/register.post')).default as Handler
const scoresPostHandler = (await import('../../api/v1/scores.post')).default as Handler
const batchHandler = (await import('../../api/v1/scores/batch.post')).default as Handler
const replayUrlHandler = (await import('../../api/v1/scores/[id]/replay/upload-url.post'))
  .default as Handler
const replayUploadHandler = (await import('../../api/v1/scores/[id]/replay/upload.put'))
  .default as Handler
const ownScoresHandler = (await import('../../api/v1/me/scores.get')).default as Handler
const accountDeleteHandler = (await import('../../api/v1/account/index.delete')).default as Handler
const chartDeleteHandler = (await import('../../api/v1/charts/[sha256]/self-scores.delete'))
  .default as Handler
const chartDeleteSummaryHandler = (
  await import('../../api/v1/charts/[sha256]/self-scores-summary.get')
).default as Handler
const { __test: difficultyTest } = await import('../difficulty_tables')
const courseScoresPostHandler = (await import('../../api/v1/course-scores.post')).default as Handler
const clientVersionGetHandler = (await import('../../api/v1/admin/client-version.get'))
  .default as Handler
const clientVersionPutHandler = (await import('../../api/v1/admin/client-version.put'))
  .default as Handler
const chartsIndexHandler = (await import('../../api/v1/charts/index.get')).default as Handler
const difficultyTablesHandler = (await import('../../api/v1/difficulty-tables.get'))
  .default as Handler
const analysisHandler = (await import('../../api/v1/analysis/index.get')).default as Handler
const analysisChartsHandler = (await import('../../api/v1/analysis/charts.get')).default as Handler
const chartDetailHandler = (await import('../../api/v1/charts/[sha256]/index.get'))
  .default as Handler
const playersIndexHandler = (await import('../../api/v1/players/index.get')).default as Handler
const rivalScoresHandler = (await import('../../api/v1/rivals/[playerId]/scores.get'))
  .default as Handler
const playerDetailHandler = (await import('../../api/v1/players/[id]/index.get')).default as Handler
const scoreDetailHandler = (await import('../../api/v1/scores/[id]/index.get')).default as Handler
const scoreDeleteHandler = (await import('../../api/v1/scores/[id]/index.delete'))
  .default as Handler
const replayHandler = (await import('../../api/v1/scores/[id]/replay/index.get')).default as Handler
const courseRankingHandler = (await import('../../api/v1/courses/[hash]/ranking.get'))
  .default as Handler
const courseSelfScoresHandler = (await import('../../api/v1/courses/[hash]/self-scores.get'))
  .default as Handler
const coursesIndexHandler = (await import('../../api/v1/courses/index.get')).default as Handler
const courseDetailHandler = (await import('../../api/v1/courses/[hash]/index.get'))
  .default as Handler
const userStatusHandler = (await import('../../api/v1/admin/moderation/users/[id]/status.post'))
  .default as Handler
const chartStatusHandler = (await import('../../api/v1/admin/moderation/charts/status.post'))
  .default as Handler
const userChartsHandler = (await import('../../api/v1/admin/moderation/users/[id]/charts.get'))
  .default as Handler
const auditLogsHandler = (await import('../../api/v1/admin/moderation/audit-logs.get'))
  .default as Handler
const meHandler = (await import('../../api/v1/me.get')).default as Handler

// 応答の形はテストごとに検証するため、ハンドラーの戻り値は緩く扱う。
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Handler = (event: H3Event) => Promise<any>

const CHART_A = 'a'.repeat(64)
const CHART_B = 'b'.repeat(64)
const MD5_B = 'b'.repeat(32)
const ADMIN_IDS = new Set(['admin'])

afterAll(() => client.close())

beforeEach(async () => {
  difficultyTest.clearOptionsCache()
  deleteBlob.mockClear()
  await db.delete(schema.replayBlobDeletions)
  // 監査ログは追記専用 (DELETE トリガーで拒否) なので、テスト間の初期化は他のテーブルだけ行う。
  await db.delete(schema.replayObjects)
  await db.delete(schema.rivalRelationships)
  await db.delete(schema.bestCourseScores)
  await db.delete(schema.courseScores)
  await db.delete(schema.irCourses)
  await db.delete(schema.bestScores)
  await db.delete(schema.scores)
  await db.delete(schema.charts)
  await db.delete(schema.difficultyTableEntries)
  await db.delete(schema.difficultyTables)
  await db.delete(schema.userModeration)
  await db.delete(schema.chartModeration)
  await db.delete(schema.irClientVersionPolicies)
  await db.delete(schema.authRateLimits)
  await db.delete(schema.sessions)
  await db.delete(schema.profiles)
  await db.delete(schema.users)
  for (const id of ['admin', 'alice', 'bob', 'carol']) {
    await db
      .insert(schema.users)
      .values({ id, email: `${id}@example.invalid`, passwordHash: `hash:${id}-password` })
    await db.insert(schema.profiles).values({ id, displayName: id.toUpperCase() })
  }
})

function event(options: {
  method?: string
  path?: string
  params?: Record<string, string>
  body?: Record<string, unknown>
  token?: string
  headers?: Record<string, string>
}): H3Event {
  const headers: Record<string, string> = { host: 'ir.example.invalid', ...options.headers }
  if (options.token) headers.authorization = `Bearer ${options.token}`
  if (options.body) headers['content-type'] = 'application/json'
  return {
    method: options.method ?? 'GET',
    path: options.path ?? '/',
    context: { params: options.params ?? {} },
    node: {
      req: {
        method: options.method ?? 'GET',
        url: options.path ?? '/',
        headers,
        body: options.body,
        socket: { remoteAddress: '127.0.0.1' },
      },
      res: { setHeader() {}, getHeader() {} },
    },
  } as unknown as H3Event
}

async function expectHttpError(promise: Promise<unknown>, statusCode: number, code?: string) {
  try {
    await promise
  } catch (error) {
    const httpError = error as { statusCode?: number; data?: { code?: string } }
    expect(httpError.statusCode).toBe(statusCode)
    if (code) expect(httpError.data?.code).toBe(code)
    return
  }
  throw new Error(`expected HTTP ${statusCode}`)
}

test('score 400 logs only the rejection category and normalized release', async () => {
  const { accessToken: token } = await createAuthTokens('alice')
  const log = spyOn(console, 'warn').mockImplementation(() => {})
  try {
    const payload = submission({ key: 'private-key' })
    payload.client.version = 'v0.5.4+private-build'
    payload.result.ex_score -= 1
    const post = (body: Record<string, unknown>) =>
      scoresPostHandler(event({ token, method: 'POST', body }))
    await expectHttpError(post({ ...payload }), 400)
    await expectHttpError(post({ client: { version: 'private-value' } }), 400)
    await expectHttpError(
      post({
        ...submission({ key: 'bad-evidence' }),
        evidence: { client_signature: 'private-signature' },
      }),
      400,
    )
    expect(log.mock.calls).toEqual([
      ['IR score rejected', { reason: 'ex_score_mismatch', clientVersion: '0.5.4' }],
      ['IR score rejected', { reason: 'payload', clientVersion: 'unknown' }],
      ['IR score rejected', { reason: 'evidence', clientVersion: '0.3.0' }],
    ])
  } finally {
    log.mockRestore()
  }
})

test('score deletion requires same-origin evidence for cookie sessions only', async () => {
  const web = await createAuthTokens('alice')
  const session = { user: { id: 'alice' }, secure: { sessionGroupId: web.sessionGroupId } }
  const original = (globalThis as Record<string, unknown>).getUserSession
  Object.assign(globalThis, { getUserSession: async () => session })
  const remove = (id: string, headers: Record<string, string>) => {
    const request = event({ method: 'DELETE', params: { id } })
    Object.assign(request.node.req.headers, headers)
    return scoreDeleteHandler(request)
  }
  try {
    const user = { id: 'alice' }
    const { score_id: id } = await submitScore(user, submission({ key: 'cookie' }), [], 10)
    const params = { sha256: CHART_A }
    const { player_id, revision } = await chartDeleteSummaryHandler(event({ params }))
    const body = { scope: 'all_buckets', player_id, revision }
    await expectHttpError(chartDeleteHandler(event({ method: 'DELETE', params, body })), 403)
    await expectHttpError(remove(id!, {}), 403)
    await expectHttpError(remove(id!, { authorization: 'Bearer ' }), 403)
    await expectHttpError(remove(id!, { 'sec-fetch-site': 'none' }), 403)
    await expectHttpError(
      remove(id!, { origin: 'http://other.example.invalid', 'sec-fetch-site': 'same-origin' }),
      403,
    )
    await expectHttpError(remove(id!, { referer: 'invalid' }), 403)
    await expectHttpError(remove(id!, { 'sec-fetch-site': 'cross-site' }), 403)
    expect(await db.select().from(schema.scores)).toHaveLength(1)
    await remove(id!, { origin: 'http://ir.example.invalid' })

    const desktop = await createAuthTokens('alice', { clientType: 'desktop' })
    const accepted: Record<string, string>[] = [
      { referer: 'http://ir.example.invalid/charts' },
      { 'sec-fetch-site': 'same-origin' },
      { authorization: `Bearer ${desktop.accessToken}` },
    ]
    for (const [index, headers] of accepted.entries()) {
      const score = await submitScore(user, submission({ key: `accepted-${index}` }), [], 10)
      await remove(score.score_id!, headers)
    }
    expect(await db.select().from(schema.scores)).toHaveLength(0)
  } finally {
    Object.assign(globalThis, { getUserSession: original })
  }
})

describe('cookie-authenticated mutations', () => {
  const origin = 'http://ir.example.invalid'
  const original = (globalThis as Record<string, unknown>).getUserSession
  beforeEach(async () => {
    const { sessionGroupId } = await createAuthTokens('admin')
    const session = { user: { id: 'admin' }, secure: { sessionGroupId } }
    Object.assign(globalThis, { getUserSession: async () => session })
  })
  afterEach(() => {
    Object.assign(globalThis, { getUserSession: original })
  })

  test('only reads and authenticated Bearer requests can omit origin evidence', async () => {
    for (const method of ['GET', 'HEAD', 'OPTIONS']) {
      expect((await requireIrUser(event({ method }))).id).toBe('admin')
    }
    const { accessToken: token } = await createAuthTokens('alice', { clientType: 'desktop' })
    for (const method of ['POST', 'PUT', 'PATCH', 'DELETE']) {
      await expectHttpError(requireIrUser(event({ method })), 403)
      await expectHttpError(requireIrUser(event({ method, token: ' ' })), 403)
      await expectHttpError(requireIrUser(event({ method, token: 'invalid' })), 401)
      expect((await requireIrUser(event({ method, token }))).id).toBe('alice')
      expect((await requireIrUser(event({ method, headers: { origin } }))).id).toBe('admin')
    }
  })

  test('a conflicting source cannot be rescued by another header', async () => {
    for (const headers of [
      { origin, 'sec-fetch-site': 'same-site' },
      { origin, 'sec-fetch-site': 'cross-site' },
      { origin: 'null', referer: origin },
      { origin: origin + ':8080', 'sec-fetch-site': 'same-origin' },
      { referer: 'https://ir.example.invalid/path', 'sec-fetch-site': 'same-origin' },
    ]) {
      await expectHttpError(requireIrUser(event({ method: 'POST', headers })), 403)
    }
  })

  test('score submissions stop before consuming quota or writing scores', async () => {
    const post = (body: Record<string, unknown>) => event({ method: 'POST', body })
    await expectHttpError(scoresPostHandler(post({ ...submission() })), 403)
    await expectHttpError(batchHandler(post({ scores: [submission()] })), 403)
    await expectHttpError(courseScoresPostHandler(post(coursePayload([CHART_A], 'csrf'))), 403)
    expect(await db.select().from(schema.authRateLimits)).toHaveLength(0)
    expect(await db.select().from(schema.scores)).toHaveLength(0)
    expect(await db.select().from(schema.courseScores)).toHaveLength(0)
    await batchHandler(
      event({ method: 'POST', headers: { origin }, body: { scores: [submission()] } }),
    )
    expect(await db.select().from(schema.scores)).toHaveLength(1)
  })

  test('replay requests cannot prepare an upload or start a write', async () => {
    const payload = submission()
    payload.replay = { hash: 'a'.repeat(64), format: 'bmz-replay-v1' }
    const { score_id: id } = await submitScore({ id: 'admin' }, payload, [], 10)
    const params = { id: id! }
    await expectHttpError(replayUrlHandler(event({ method: 'POST', params })), 403)
    await expectHttpError(replayUploadHandler(event({ method: 'PUT', params })), 403)
    expect(await db.select().from(schema.authRateLimits)).toHaveLength(0)
    expect(await db.select().from(schema.replayObjects)).toHaveLength(0)
  })

  test('admin changes are rejected before policy or audit writes', async () => {
    const logs = await db.select().from(schema.moderationAuditLogs)
    const body = { minimum_version: '0.5.4', expected_revision: 0 }
    await expectHttpError(clientVersionPutHandler(event({ method: 'PUT', body })), 403)
    await expectHttpError(
      userStatusHandler(
        event({
          method: 'POST',
          params: { id: 'alice' },
          body: { status: 'banned', reason: 'test', expected_revision: 0 },
        }),
      ),
      403,
    )
    expect(await db.select().from(schema.irClientVersionPolicies)).toHaveLength(0)
    expect(await db.select().from(schema.userModeration)).toHaveLength(0)
    expect(await db.select().from(schema.moderationAuditLogs)).toEqual(logs)
    await clientVersionPutHandler(event({ method: 'PUT', headers: { origin }, body }))
    expect(await db.select().from(schema.irClientVersionPolicies)).toHaveLength(1)
  })
})

test('chart deletion rejects another account’s confirmation even at the same revision', async () => {
  const { accessToken: alice } = await createAuthTokens('alice')
  const { accessToken: bob } = await createAuthTokens('bob')
  const params = { sha256: CHART_A }
  await submitScore({ id: 'alice' }, submission({ key: 'alice-play' }), [], 10)
  await submitScore({ id: 'bob' }, submission({ key: 'bob-play' }), [], 10)
  const preview = await chartDeleteSummaryHandler(event({ token: alice, params }))
  const other = await chartDeleteSummaryHandler(event({ token: bob, params }))
  expect(preview.revision).toBe(other.revision)
  const options = { token: bob, method: 'DELETE', params }
  for (const scope of [
    { scope: 'all_buckets' },
    {
      scope: 'bucket',
      ln_policy: 'ForceLn',
      double_option: 'off',
      rule_mode: 'Beatoraja',
      scoring: 'bms_ex_score_v1',
    },
  ]) {
    const body = { ...scope, player_id: preview.player_id, revision: preview.revision }
    await expectHttpError(chartDeleteHandler(event({ ...options, body })), 409)
  }
  expect(preview.player_id).toBe('alice')
  expect(other.player_id).toBe('bob')
  expect(await db.select().from(schema.scores)).toHaveLength(2)
  expect(await db.select().from(schema.bestScores)).toHaveLength(2)
  expect(await db.select().from(schema.deletedScoreTombstones)).toHaveLength(0)
  expect(await chartDeleteSummaryHandler(event({ token: bob, params }))).toEqual(other)
})

test('chart and account DELETE require a body and keep ownership and password checks', async () => {
  const { accessToken: token } = await createAuthTokens('alice')
  const payload = submission({ key: 'delete-route' })
  await submitScore({ id: 'alice' }, payload, [], 10)
  const { player_id, revision } = await chartDeleteSummaryHandler(
    event({ token, params: { sha256: CHART_A } }),
  )
  await submitScore({ id: 'bob' }, submission({ key: 'other-owner' }), [], 10)
  const options = { token, method: 'DELETE', params: { sha256: CHART_A } }
  await expectHttpError(chartDeleteHandler(event(options)), 400)
  await expectHttpError(
    chartDeleteHandler(event({ ...options, body: { scope: 'all_buckets', player_id } })),
    400,
  )
  await expectHttpError(
    chartDeleteHandler(event({ ...options, body: { scope: 'all_buckets', revision } })),
    400,
  )
  await expectHttpError(
    chartDeleteHandler(
      event({ ...options, body: { scope: 'all_buckets', player_id, revision: revision - 1 } }),
    ),
    409,
  )
  await chartDeleteHandler(
    event({ ...options, body: { scope: 'all_buckets', player_id, revision } }),
  )
  expect((await db.select().from(schema.scores)).map((row) => row.playerId)).toEqual(['bob'])
  await expectHttpError(
    scoresPostHandler(event({ token, method: 'POST', body: { ...payload } })),
    410,
    'SCORE_DELETED',
  )
  await expectHttpError(accountDeleteHandler(event(options)), 400)
  await expectHttpError(
    accountDeleteHandler(event({ ...options, body: { current_password: 'wrong' } })),
    401,
  )
  expect(
    await accountDeleteHandler(event({ ...options, body: { current_password: 'alice-password' } })),
  ).toEqual({ deleted: true })
  expect(await db.query.users.findFirst({ where: eq(schema.users.id, 'alice') })).toBeUndefined()
})

test('account deletion queues replay cleanup atomically and leaves other players intact', async () => {
  const { accessToken: token } = await createAuthTokens('alice')
  for (const [key, playerId] of [
    ['first', 'alice'],
    ['second', 'alice'],
    ['third', 'bob'],
  ] as const) {
    const score = await submitScore({ id: playerId }, submission({ key }), [], 10)
    await db.insert(schema.replayObjects).values({
      id: key,
      scoreId: score.score_id,
      playerId,
      objectPath: playerId + '/' + key,
      hash: 'replay-hash',
      format: 'bmz-replay-v1',
      status: 'verified',
    })
  }
  const remove = () =>
    accountDeleteHandler(
      event({ token, method: 'DELETE', body: { current_password: 'alice-password' } }),
    )
  const paths = async () =>
    (await db.select().from(schema.replayObjects)).map((row) => row.objectPath).sort()
  await client.execute(`CREATE TRIGGER fail_user_delete BEFORE DELETE ON users
    BEGIN SELECT RAISE(ABORT, 'simulated account failure'); END`)
  try {
    await expect(remove()).rejects.toThrow()
  } finally {
    await client.execute('DROP TRIGGER fail_user_delete')
  }
  expect(await paths()).toEqual(['alice/first', 'alice/second', 'bob/third'])
  expect(await db.select().from(schema.replayBlobDeletions)).toHaveLength(0)
  expect(deleteBlob).not.toHaveBeenCalled()

  expect(await remove()).toEqual({ deleted: true })
  expect(await paths()).toEqual(['bob/third'])
  const queued = await db.select().from(schema.replayBlobDeletions)
  expect(queued.map((row) => row.objectPath).sort()).toEqual(['alice/first', 'alice/second'])
  expect(deleteBlob).not.toHaveBeenCalled()
})

test('rival best scores page through identities, protect visibility, and use the EX best seed', async () => {
  const path = '/api/v1/rivals/alice/scores?rule_mode=Beatoraja&limit=1'
  const params = { playerId: 'alice' }
  await expectHttpError(rivalScoresHandler(event({ path, params })), 401)
  const { accessToken: token } = await createAuthTokens('bob')
  await expectHttpError(rivalScoresHandler(event({ path, params, token })), 404)
  await db
    .insert(schema.rivalRelationships)
    .values({ ownerPlayerId: 'bob', targetPlayerId: 'alice' })

  const exBest = submission({ key: 'ex-best', clear: 'Normal' })
  exBest.play_options = {
    arrange_1p: 'random',
    seed: '12345',
    seed_scheme: 'beatoraja_24bit_v1',
  }
  await submitScore({ id: 'alice' }, exBest, [], 10)
  const clearBest = submission({ key: 'clear-best', clear: 'Hard', exScore: 180 })
  clearBest.play_options = { arrange_1p: 'mirror' }
  await submitScore({ id: 'alice' }, clearBest, [], 10)
  const cn = submission({ key: 'cn' })
  cn.rule.ln_policy = 'ForceCn'
  cn.rule.effective_ln_mode = 'cn'
  await submitScore({ id: 'alice' }, cn, [], 10)
  await submitScore({ id: 'alice' }, submission({ sha256: CHART_B, key: 'hidden' }), [], 10)
  await setChartStatus(CHART_B, 'hidden')

  const first = await rivalScoresHandler(event({ path, params, token }))
  expect(first.scores).toHaveLength(1)
  expect(first.scores[0]).toMatchObject({ chart_sha256: CHART_A, ln_policy: 'ForceCn' })
  const second = await rivalScoresHandler(
    event({ path: `${path}&cursor=${encodeURIComponent(first.next_cursor)}`, params, token }),
  )
  expect(second.scores).toHaveLength(1)
  expect(second.scores[0]).toMatchObject({
    chart_sha256: CHART_A,
    ln_policy: 'ForceLn',
    clear_type: 'Hard',
    ex_score: 200,
    arrange_1p: 'random',
    play_seed: 12345,
  })
  expect(second.next_cursor).toBeNull()
  await expectHttpError(
    rivalScoresHandler(event({ path: `${path}&cursor=invalid`, params, token })),
    400,
  )
})

test('player detail pages filter public bests and include each score source and difficulty labels', async () => {
  const md5 = 'a'.repeat(32)
  const ex = submission({ key: 'player-ex', md5, clear: 'Normal' })
  ex.chart.ln_profile = { has_undefined_ln: true, has_defined_cn: true }
  ex.chart.notes = { total: 114 }
  ex.rule.ln_policy = 'AutoLn'
  ex.rule.rule_mode = 'Dx'
  ex.result.notes = 110
  ex.result.max_combo = 80
  ex.play_options = { arrange_1p: 'random', arrange_2p: 'mirror', double_option: 'battle' }
  const exBest = await submitScore({ id: 'alice' }, ex, [], 10)
  const clear = structuredClone(ex)
  clear.idempotency_key = 'player-clear'
  clear.result.clear = 'Hard'
  clear.result.ex_score = 180
  clear.result.judges.fast.pgreat = 90
  clear.result.notes = 105
  clear.result.max_combo = 90
  clear.play_options = { arrange_1p: 'mirror', double_option: 'battle' }
  const clearBest = await submitScore({ id: 'alice' }, clear, [], 10)
  const noLn = await submitScore({ id: 'alice' }, submission({ sha256: CHART_B }), [], 10)
  await db.insert(schema.difficultyTables).values({
    id: 'player-fixture',
    sourceUrl: 'https://example.invalid/player-table',
    name: 'Fixture',
    symbol: 'st',
    activeGeneration: 'current',
  })
  await db.insert(schema.difficultyTableEntries).values({
    tableId: 'player-fixture',
    generation: 'current',
    level: '1',
    md5,
  })

  const load = (query = '') =>
    playerDetailHandler(event({ path: `/api/v1/players/alice?${query}`, params: { id: 'alice' } }))
  const [first, second] = await Promise.all([load('limit=1'), load('limit=1&offset=1')])
  expect(first.pagination).toEqual({ limit: 1, offset: 0, total: 2, has_more: true })
  expect(second.pagination).toEqual({ limit: 1, offset: 1, total: 2, has_more: false })
  expect(new Set([...first.best_scores, ...second.best_scores].map((row) => row.score_id))).toEqual(
    new Set([exBest.score_id, noLn.score_id]),
  )
  const filtered = await load('ln_policy=AutoLn&rule_mode=Dx')
  expect(filtered.pagination.total).toBe(1)
  expect(filtered.ln_filters).toEqual({ has_ln: true, has_mixed_ln: true, has_auto_ln: true })
  expect(filtered.best_scores[0]).toMatchObject({
    best_ex_score_id: exBest.score_id,
    best_clear_score_id: clearBest.score_id,
    ex_score: 200,
    max_ex_score: 220,
    max_combo: 90,
    max_combo_notes: 105,
    clear_type: 'Hard',
    arrange_1p: 'random',
    arrange_2p: 'mirror',
    ln_policy: 'AutoLn',
    double_option: 'battle',
    rule_mode: 'Dx',
    chart: { has_ln: true, difficulty_labels: [{ symbol: 'st', level: '1' }] },
  })
  expect((await load('ln_policy=AutoLn&rule_mode=Beatoraja')).pagination.total).toBe(0)
  expect((await load('ln_policy=ForceLn')).pagination.total).toBe(0)
  expect((await load('rule_mode=Beatoraja')).best_scores[0].chart.has_ln).toBe(false)

  await setChartStatus(CHART_A, 'hidden')
  const remaining = await load('ln_policy=AutoLn')
  expect(remaining.ln_filters).toEqual({ has_ln: false, has_mixed_ln: false, has_auto_ln: false })
  expect(remaining.pagination.total).toBe(1)
  expect(remaining.best_scores[0].score_id).toBe(noLn.score_id)
})

test('player AutoLn filter includes charts with several defined types and no undefined LNs', async () => {
  const auto = submission()
  auto.chart.ln_profile = { has_defined_cn: true, has_defined_hcn: true }
  auto.rule.ln_policy = 'AutoLn'
  const score = await submitScore({ id: 'alice' }, auto, [], 10)
  await submitScore({ id: 'alice' }, submission({ sha256: CHART_B }), [], 10)

  const load = () =>
    playerDetailHandler(
      event({ path: '/api/v1/players/alice?ln_policy=AutoLn', params: { id: 'alice' } }),
    )
  const result = await load()
  expect(result.ln_filters).toEqual({ has_ln: true, has_mixed_ln: false, has_auto_ln: true })
  expect(result.best_scores).toMatchObject([{ score_id: score.score_id }])

  // An undefined + defined chart enables all AUTO filters, and must keep the first chart visible.
  const mixed = submission({ sha256: 'd'.repeat(64) })
  mixed.chart.ln_profile = { has_undefined_ln: true, has_defined_cn: true }
  mixed.rule.ln_policy = 'AutoLn'
  await submitScore({ id: 'alice' }, mixed, [], 10)
  const withMixed = await load()
  expect(withMixed.ln_filters.has_mixed_ln).toBeTrue()
  expect(withMixed.pagination.total).toBe(2)
})

function submission(
  overrides: { sha256?: string; md5?: string; exScore?: number; key?: string; clear?: string } = {},
): IrScoreSubmission {
  const counts = { pgreat: 0, great: 0, good: 0, bad: 0, poor: 0, empty_poor: 0 }
  const exScore = overrides.exScore ?? 200
  return {
    client: { name: 'bmz', version: '0.3.0', platform: 'windows' },
    chart: {
      sha256: overrides.sha256 ?? CHART_A,
      md5: overrides.md5,
      title: overrides.sha256 === CHART_B ? 'Blocked Song' : 'Normal Song',
    },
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
      clear: overrides.clear ?? 'clear',
      played_at: Math.floor(Date.now() / 1000),
      judges: { fast: { ...counts, pgreat: Math.floor(exScore / 2) }, slow: counts },
      ex_score: exScore,
      max_combo: 100,
      notes: 100,
      min_bp: 0,
      min_cb: 0,
    },
    play_options: { device_type: 'keyboard' },
    idempotency_key: overrides.key ?? `key-${Math.random()}`,
  }
}

describe('rival comparison', () => {
  beforeEach(async () => {
    await db
      .insert(schema.rivalRelationships)
      .values({ ownerPlayerId: 'bob', targetPlayerId: 'alice' })
  })

  async function addBest(player: string, sha256: string, exScore = 200, minBp = 0, level?: number) {
    const score = submission({ sha256, exScore })
    score.result.min_bp = minBp
    score.chart.level = level
    await submitScore({ id: player }, score, [], 10)
  }

  test('counts higher EX and lower BP independently, including ties', async () => {
    await addBest('bob', CHART_A, 180, 5)
    await addBest('alice', CHART_A, 160, 10)
    await addBest('bob', CHART_B, 160, 20)
    await addBest('alice', CHART_B, 160, 10)
    const result = await loadRivalComparison('bob', 'alice', 1, 0)
    expect(result!.summary).toEqual({
      ex_score: { wins: 1, losses: 0, draws: 1 },
      min_bp: { wins: 1, losses: 1, draws: 0 },
    })
    expect(result!.pagination).toMatchObject({ total: 2, has_more: true })
    expect(result!.comparisons).toHaveLength(1)
    expect(result!.comparisons[0]).toMatchObject({
      chart: { sha256: CHART_B },
      difference: { ex_score: 0, min_bp: 10 },
      outcome: { ex_score: 'draw', min_bp: 'loss' },
    })
    const next = await loadRivalComparison('bob', 'alice', 1, 1)
    expect(next!.comparisons[0]).toMatchObject({
      chart: { sha256: CHART_A },
      difference: { ex_score: 20, min_bp: -5 },
      outcome: { ex_score: 'win', min_bp: 'win' },
    })
  })

  test('joins only scores with the same chart, LN policy, double option, rule mode and scoring', async () => {
    await addBest('bob', CHART_A)
    await addBest('alice', CHART_A)
    await addBest('alice', CHART_B)
    const identity = {
      lnPolicy: 'ForceLn',
      doubleOption: 'off',
      ruleMode: 'Beatoraja',
      scoring: 'bms_ex_score_v1',
    } as const
    const { bestScores } = schema
    for (const change of [
      { lnPolicy: 'AutoLn' },
      { doubleOption: 'battle' },
      { ruleMode: 'Dx' },
      { scoring: 'other_scoring' },
    ] as const) {
      await db
        .update(bestScores)
        .set({ ...identity, ...change })
        .where(and(eq(bestScores.playerId, 'alice'), eq(bestScores.chartSha256, CHART_A)))
      const result = await loadRivalComparison('bob', 'alice', 50, 0)
      expect(result!.pagination.total).toBe(0)
      expect(result!.comparisons).toEqual([])
    }
  })

  test('pages higher levels first and places unknown levels last', async () => {
    const high = 'c'.repeat(64)
    for (const [sha256, level] of [
      [CHART_A, undefined],
      [CHART_B, 5],
      [high, 12],
    ] as const) {
      for (const player of ['bob', 'alice']) await addBest(player, sha256, 200, 0, level)
    }
    const first = await loadRivalComparison('bob', 'alice', 2, 0)
    const last = await loadRivalComparison('bob', 'alice', 2, 2)
    expect(first!.comparisons.map((row) => row.chart.sha256)).toEqual([high, CHART_B])
    expect(last!.comparisons.map((row) => row.chart.sha256)).toEqual([CHART_A])
    expect(last!.pagination).toMatchObject({ total: 3, has_more: false })
  })
})

function rankingQuery() {
  return parseRankingQuery({ ln_policy: 'ForceLn' })
}

async function setUserStatus(userId: string, status: 'active' | 'submit_suspended' | 'banned') {
  const current = await db.query.userModeration.findFirst({
    where: eq(schema.userModeration.userId, userId),
  })
  const result = await changeUserModeration({
    actorId: 'admin',
    adminUserIds: ADMIN_IDS,
    userId,
    status,
    reason: 'test reason',
    expectedRevision: current?.revision ?? 0,
  })
  expect(result.result).toBe('changed')
  return result
}

async function setChartStatus(
  sha256: string,
  status: 'active' | 'under_review' | 'hidden' | 'blocked',
) {
  const current = await db.query.chartModeration.findFirst({
    where: eq(schema.chartModeration.chartSha256, sha256),
  })
  const [result] = await changeChartModeration({
    actorId: 'admin',
    items: [{ sha256, expectedRevision: current?.revision ?? 0 }],
    status,
    reason: 'copyright report',
  })
  expect(result!.result).toBe('changed')
}

async function expectModerationError(promise: Promise<unknown>, code: string) {
  try {
    await promise
  } catch (error) {
    expect(error).toBeInstanceOf(IrModerationError)
    expect((error as InstanceType<typeof IrModerationError>).code).toBe(code)
    return
  }
  throw new Error(`expected ${code}`)
}

describe('account moderation and authentication', () => {
  test('active users authenticate, submit, and see their account status', async () => {
    const tokens = await createAuthTokens('alice')
    expect(await requireIrUser(event({ token: tokens.accessToken }))).toMatchObject({ id: 'alice' })
    const response = await submitScore({ id: 'alice' }, submission(), [], 10)
    expect(response.accepted).toBeTrue()
    const me = await meHandler(event({ token: tokens.accessToken }))
    expect(me.player).toMatchObject({ account_status: 'active', is_admin: false })
  })

  test('submit_suspended users can log in and read but cannot submit or resend', async () => {
    const prior = submission({ key: 'before-suspension' })
    await submitScore({ id: 'alice' }, prior, [], 10)
    await setUserStatus('alice', 'submit_suspended')

    const login = await loginHandler(
      event({
        method: 'POST',
        headers: { origin: 'http://ir.example.invalid' },
        body: { email: 'alice@example.invalid', password: 'alice-password' },
      }),
    )
    expect(login.access_token).toBeString()
    const me = await meHandler(event({ token: login.access_token }))
    expect(me.player.account_status).toBe('submit_suspended')

    await expectModerationError(
      submitScore({ id: 'alice' }, submission(), [], 10),
      'ACCOUNT_SUSPENDED',
    )
    // idempotency key による既存スコアの成功応答でも回避できない。
    await expectModerationError(submitScore({ id: 'alice' }, prior, [], 10), 'ACCOUNT_SUSPENDED')
    // local backfill (一括送信) も同じ経路で拒否される。
    const backfill = submission()
    backfill.play_options = { device_type: 'keyboard', submission_source: 'local_backfill' }
    await expectHttpError(
      scoresPostHandler(
        event({ method: 'POST', body: { ...backfill }, token: login.access_token }),
      ),
      403,
      'ACCOUNT_SUSPENDED',
    )
    // 既存の公開スコアは維持する。
    const ranking = await getRanking(null, CHART_A, rankingQuery())
    expect(ranking.ranking.entries.map((entry) => entry.player.id)).toEqual(['alice'])
  })

  test('banned users lose access, refresh, cookie sessions, and login until restored', async () => {
    const desktop = await createAuthTokens('alice', { clientType: 'desktop' })
    const web = await createAuthTokens('alice')
    await setUserStatus('alice', 'banned')

    // access token は失効し、public API では未ログイン扱いになる。
    expect(await resolveIrUser(event({ token: desktop.accessToken }))).toBeNull()
    await expectHttpError(requireIrUser(event({ token: desktop.accessToken })), 401)
    // refresh token は識別可能なエラーで拒否され、新しい token は発行されない。
    await expectHttpError(
      refreshHandler(event({ method: 'POST', body: { refresh_token: desktop.refreshToken } })),
      403,
      'ACCOUNT_BANNED',
    )
    expect(await findUserByWebSession('alice', web.sessionGroupId)).toBeNull()
    await expectHttpError(
      loginHandler(
        event({
          method: 'POST',
          headers: { origin: 'http://ir.example.invalid' },
          body: { email: 'alice@example.invalid', password: 'alice-password' },
        }),
      ),
      403,
      'ACCOUNT_BANNED',
    )
    // 誤ったパスワードでは BAN の有無を返さない。
    await expectHttpError(
      loginHandler(
        event({
          method: 'POST',
          headers: { origin: 'http://ir.example.invalid' },
          body: { email: 'alice@example.invalid', password: 'wrong' },
        }),
      ),
      401,
    )

    // BAN中は token の組を追加しない。
    await expectHttpError(createAuthTokens('alice'), 403, 'ACCOUNT_BANNED')
    expect(await activeSessions('alice')).toHaveLength(0)
    // 何らかの理由で有効な token が残っていても、現在の状態で拒否する。
    const raced = {
      accessToken: 'raced-access',
      refreshToken: 'raced-refresh',
      sessionGroupId: 'raced',
    }
    await db.insert(schema.sessions).values(
      (['access', 'refresh'] as const).map((kind) => ({
        tokenHash: hashToken(kind === 'access' ? raced.accessToken : raced.refreshToken),
        sessionGroupId: raced.sessionGroupId,
        userId: 'alice',
        kind,
        clientType: 'web' as const,
        expiresAt: new Date(Date.now() + 3600_000),
      })),
    )
    await expectHttpError(requireIrUser(event({ token: raced.accessToken })), 403, 'ACCOUNT_BANNED')
    expect(await rotateRefreshToken(raced.refreshToken)).toEqual({ banned: true })
    expect(await findUserByWebSession('alice', raced.sessionGroupId)).toBeNull()

    await setUserStatus('alice', 'active')
    const login = await loginHandler(
      event({
        method: 'POST',
        headers: { origin: 'http://ir.example.invalid' },
        body: { email: 'alice@example.invalid', password: 'alice-password' },
      }),
    )
    expect(await requireIrUser(event({ token: login.access_token }))).toMatchObject({ id: 'alice' })
    // 失効済みのセッションは復活させない。
    expect(await findUserByWebSession('alice', web.sessionGroupId)).toBeNull()
  })

  test('a refresh token revoked by a ban never revokes sessions created after the ban is lifted', async () => {
    // BAN前に別端末へ残っていた refresh token。
    const oldDevice = await createAuthTokens('alice', { clientType: 'desktop' })
    await setUserStatus('alice', 'banned')
    // BAN中は refresh も login も拒否する。
    await expectHttpError(
      refreshHandler(event({ method: 'POST', body: { refresh_token: oldDevice.refreshToken } })),
      403,
      'ACCOUNT_BANNED',
    )
    await setUserStatus('alice', 'active')
    const login = await loginHandler(
      event({
        method: 'POST',
        headers: { origin: 'http://ir.example.invalid' },
        body: { email: 'alice@example.invalid', password: 'alice-password' },
      }),
    )

    // 古い token は解除後も復活しないが、再利用検知として新しいセッションを巻き込まない。
    expect(await rotateRefreshToken(oldDevice.refreshToken)).toBeNull()
    await expectHttpError(
      refreshHandler(event({ method: 'POST', body: { refresh_token: oldDevice.refreshToken } })),
      401,
    )
    expect(await findUserByAccessToken(oldDevice.accessToken)).toBeNull()
    expect(await requireIrUser(event({ token: login.access_token }))).toMatchObject({ id: 'alice' })
    const rotated = await rotateRefreshToken(login.refresh_token)
    expect(rotated && 'tokens' in rotated).toBe(true)
  })

  test('only rotated-token reuse revokes every session; logout and password changes just reject', async () => {
    const now = Date.now()
    const current = await createAuthTokens('alice', { clientType: 'desktop', now })

    const loggedOut = await createAuthTokens('alice', { clientType: 'desktop', now })
    await revokeToken(loggedOut.refreshToken, 'refresh', 'logout', now)
    expect(await rotateRefreshToken(loggedOut.refreshToken, now + 1000)).toBeNull()

    const passwordChanged = await createAuthTokens('alice', { clientType: 'desktop', now })
    await revokeToken(passwordChanged.refreshToken, 'refresh', 'password_changed', now)
    expect(await rotateRefreshToken(passwordChanged.refreshToken, now + 1000)).toBeNull()
    expect(await findUserByAccessToken(current.accessToken, now + 1000)).toMatchObject({
      id: 'alice',
    })

    // rotation 直後の並行リトライは、拒否するだけで他のセッションを残す。
    const rotating = await createAuthTokens('alice', { clientType: 'desktop', now })
    const next = await rotateRefreshToken(rotating.refreshToken, now)
    expect(next && 'tokens' in next).toBe(true)
    expect(await rotateRefreshToken(rotating.refreshToken, now + 60_000)).toBeNull()
    expect(await findUserByAccessToken(current.accessToken, now + 60_000)).toMatchObject({
      id: 'alice',
    })

    // 猶予を過ぎた rotation 済み token の再利用は盗用として全セッションを失効させる。
    expect(await rotateRefreshToken(rotating.refreshToken, now + 10 * 60_000)).toEqual({
      reuseDetected: true,
    })
    expect(await findUserByAccessToken(current.accessToken, now + 10 * 60_000)).toBeNull()
    const nextTokens = next && 'tokens' in next ? next.tokens : null
    expect(await rotateRefreshToken(nextTokens!.refreshToken, now + 10 * 60_000)).toEqual({
      reuseDetected: true,
    })

    // 管理者が失効させたセッションも、新しいログインを巻き込まない。
    const fresh = await createAuthTokens('alice', { clientType: 'desktop', now })
    const revokedByAdmin = await createAuthTokens('bob', { clientType: 'desktop', now })
    await revokeUserSessions('bob', 'admin', now)
    const bob = await createAuthTokens('bob', { clientType: 'desktop', now })
    expect(await rotateRefreshToken(revokedByAdmin.refreshToken, now + 1000)).toBeNull()
    expect(await findUserByAccessToken(bob.accessToken, now + 1000)).toMatchObject({ id: 'bob' })
    expect(await findUserByAccessToken(fresh.accessToken, now + 1000)).toMatchObject({
      id: 'alice',
    })
  })

  test('a token rotated before a ban never revokes sessions created after the ban is lifted', async () => {
    const later = Date.now() + 10 * 60_000
    const t1 = await createAuthTokens('alice', { clientType: 'desktop' })
    const rotated = await rotateRefreshToken(t1.refreshToken)
    const t2 = rotated && 'tokens' in rotated ? rotated.tokens : null
    expect(t2).not.toBeNull()

    await setUserStatus('alice', 'banned')
    await setUserStatus('alice', 'active')
    const t3 = await createAuthTokens('alice', { clientType: 'desktop' })

    // 猶予を過ぎた BAN 前の rotation 済み token は拒否するだけ。
    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    // BAN で失効した T2 も復活しない。
    expect(await rotateRefreshToken(t2!.refreshToken, later)).toBeNull()
    expect(await findUserByAccessToken(t3.accessToken, later)).toMatchObject({ id: 'alice' })
    const t3Session = await db.query.sessions.findFirst({
      where: eq(schema.sessions.tokenHash, hashToken(t3.refreshToken)),
    })
    expect(t3Session?.revokedAt).toBeNull()
    const t4 = await rotateRefreshToken(t3.refreshToken, later)
    expect(t4 && 'tokens' in t4).toBe(true)
    expect(
      await db
        .select()
        .from(schema.sessions)
        .where(eq(schema.sessions.revokedReason, 'reuse_detected')),
    ).toHaveLength(0)
  })

  test('token reuse after the ban is lifted is still detected', async () => {
    await createAuthTokens('alice', { clientType: 'desktop' })
    await setUserStatus('alice', 'banned')
    await setUserStatus('alice', 'active')
    const now = Date.now()
    const fresh = await createAuthTokens('alice', { clientType: 'desktop', now })
    const other = await createAuthTokens('alice', { clientType: 'desktop', now })
    expect(await rotateRefreshToken(fresh.refreshToken, now)).toMatchObject({
      tokens: expect.any(Object),
    })
    expect(await rotateRefreshToken(fresh.refreshToken, now + 60_000)).toBeNull()
    expect(await rotateRefreshToken(fresh.refreshToken, now + 10 * 60_000)).toEqual({
      reuseDetected: true,
    })
    expect(await findUserByAccessToken(other.accessToken, now + 10 * 60_000)).toBeNull()
  })

  test('repeated bans keep every older token generation from reviving or revoking new sessions', async () => {
    const later = Date.now() + 10 * 60_000
    const first = await createAuthTokens('alice', { clientType: 'desktop' })
    await rotateRefreshToken(first.refreshToken)
    await setUserStatus('alice', 'banned')
    await setUserStatus('alice', 'active')

    const second = await createAuthTokens('alice', { clientType: 'desktop' })
    const secondNext = await rotateRefreshToken(second.refreshToken)
    await setUserStatus('alice', 'banned')
    // BAN中は login も refresh も拒否する。
    await expectHttpError(
      loginHandler(
        event({
          method: 'POST',
          headers: { origin: 'http://ir.example.invalid' },
          body: { email: 'alice@example.invalid', password: 'alice-password' },
        }),
      ),
      403,
      'ACCOUNT_BANNED',
    )
    await setUserStatus('alice', 'active')
    const latest = await createAuthTokens('alice', { clientType: 'desktop' })

    for (const token of [
      first.refreshToken,
      second.refreshToken,
      secondNext && 'tokens' in secondNext ? secondNext.tokens.refreshToken : '',
    ]) {
      expect(await rotateRefreshToken(token, later)).toBeNull()
    }
    expect(await findUserByAccessToken(second.accessToken, later)).toBeNull()
    expect(await findUserByAccessToken(latest.accessToken, later)).toMatchObject({ id: 'alice' })
    const refreshed = await rotateRefreshToken(latest.refreshToken, later)
    expect(refreshed && 'tokens' in refreshed).toBe(true)
  })

  test('a ban seen during refresh also retires earlier rotated tokens', async () => {
    const later = Date.now() + 10 * 60_000
    const t1 = await createAuthTokens('alice', { clientType: 'desktop' })
    const next = await rotateRefreshToken(t1.refreshToken)
    // 管理操作を通さずに BAN 状態だけが先に見える場合（refresh 経路でのセッション失効）。
    await db.insert(schema.userModeration).values({
      userId: 'alice',
      status: 'banned',
      reason: 'direct',
      lastChangeId: 'direct',
      updatedBy: 'admin',
      updatedAt: new Date(),
    })
    expect(
      await rotateRefreshToken(next && 'tokens' in next ? next.tokens.refreshToken : ''),
    ).toEqual({ banned: true })
    await db.delete(schema.userModeration)
    const t3 = await createAuthTokens('alice', { clientType: 'desktop' })
    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    expect(await findUserByAccessToken(t3.accessToken, later)).toMatchObject({ id: 'alice' })
  })

  test('administrator APIs reject anonymous, regular, and unconfigured access', async () => {
    const regular = await createAuthTokens('alice')
    const admin = await createAuthTokens('admin')
    await expectHttpError(requireIrAdmin(event({})), 401)
    await expectHttpError(requireIrAdmin(event({ token: regular.accessToken })), 403)
    expect(await requireIrAdmin(event({ token: admin.accessToken }))).toMatchObject({ id: 'admin' })
    await expectHttpError(
      userStatusHandler(
        event({
          method: 'POST',
          params: { id: 'bob' },
          body: { status: 'banned', reason: 'x', expected_revision: 0, actor_id: 'admin' },
          token: regular.accessToken,
        }),
      ),
      403,
    )
    expect(await db.select().from(schema.userModeration)).toHaveLength(0)
    await expectHttpError(auditLogsHandler(event({ token: regular.accessToken })), 403)

    const previous = runtimeConfig.ir.adminUserIds
    runtimeConfig.ir.adminUserIds = ''
    try {
      await expectHttpError(requireIrAdmin(event({ token: admin.accessToken })), 403)
    } finally {
      runtimeConfig.ir.adminUserIds = previous
    }
  })

  test('administrators cannot restrict themselves or other administrators', async () => {
    const admin = await createAuthTokens('admin')
    await expectHttpError(
      userStatusHandler(
        event({
          method: 'POST',
          params: { id: 'admin' },
          body: { status: 'banned', reason: 'oops', expected_revision: 0 },
          token: admin.accessToken,
        }),
      ),
      403,
    )
    await expect(
      changeUserModeration({
        actorId: 'alice',
        adminUserIds: ADMIN_IDS,
        userId: 'admin',
        status: 'submit_suspended',
        reason: 'x',
        expectedRevision: 0,
      }),
    ).rejects.toMatchObject({ statusCode: 403 })
    expect(await db.select().from(schema.userModeration)).toHaveLength(0)
  })
})

/**
 * 次に呼ばれる sessions への `db.insert` などの実行直前に、別のリクエストの処理を割り込ませる。
 * refresh の読み取りと書き込みの間に BAN や並行 refresh が確定する順序を再現するために使う。
 */
function interruptBefore(
  method: 'insert' | 'update',
  hook: () => Promise<unknown>,
  table: unknown = schema.sessions,
) {
  const original = db[method]
  db[method] = ((...args: Parameters<typeof original>) => {
    // 対象のテーブル以外（レート制限など）への書き込みはそのまま通す。
    if (args[0] !== table) {
      return (original as (...a: unknown[]) => object).apply(db, args)
    }
    db[method] = original
    return deferExecution((original as (...a: unknown[]) => object).apply(db, args), hook)
  }) as never
  return () => {
    db[method] = original
  }
}

function deferExecution<T extends object>(builder: T, hook: () => Promise<unknown>): T {
  return new Proxy(builder, {
    get(target, property, receiver) {
      const value = Reflect.get(target, property, receiver)
      if (typeof value !== 'function') return value
      if (property === 'then') {
        return (resolve: (v: unknown) => unknown, reject: (e: unknown) => unknown) =>
          hook().then(() => value.call(target, resolve, reject), reject)
      }
      return (...args: unknown[]) => {
        const result = value.apply(target, args)
        return result && typeof result === 'object' && 'then' in result
          ? deferExecution(result, hook)
          : result
      }
    },
  })
}

/** refresh がユーザーの状態を読み取った直後に、別の処理を割り込ませる。 */
function interruptAfterModerationRead(hook: () => Promise<unknown>) {
  const query = db.query.userModeration
  const original = query.findFirst
  query.findFirst = ((...args: Parameters<typeof original>) => {
    query.findFirst = original
    return original.apply(query, args).then(async (row) => {
      await hook()
      return row
    })
  }) as typeof original
}

async function sessionRow(token: string) {
  return db.query.sessions.findFirst({ where: eq(schema.sessions.tokenHash, hashToken(token)) })
}

async function activeSessions(userId: string) {
  return db
    .select()
    .from(schema.sessions)
    .where(and(eq(schema.sessions.userId, userId), isNull(schema.sessions.revokedAt)))
}

async function reuseDetectedCount() {
  const rows = await db
    .select()
    .from(schema.sessions)
    .where(eq(schema.sessions.revokedReason, 'reuse_detected'))
  return rows.length
}

type AuthTokens = Awaited<ReturnType<typeof createAuthTokens>>

/** T1 を発行して rotation し、T2 を返す。 */
async function rotatedPair(userId: string, now: number, clientType: 'web' | 'desktop' = 'desktop') {
  const t1 = await createAuthTokens(userId, { clientType, now })
  const rotated = await rotateRefreshToken(t1.refreshToken, now)
  if (!rotated || !('tokens' in rotated)) throw new Error('rotation failed')
  return { t1, t2: rotated.tokens }
}

describe('refresh token races with bans', () => {
  test('a ban confirmed after the refresh read its state leaves no valid session', async () => {
    const now = Date.now()
    const t1 = await createAuthTokens('alice', { clientType: 'desktop', now })
    interruptAfterModerationRead(() => setUserStatus('alice', 'banned'))

    expect(await rotateRefreshToken(t1.refreshToken, now)).toEqual({ banned: true })
    // BAN による失効を rotated で上書きせず、新しい token も作らない。
    expect(await sessionRow(t1.refreshToken)).toMatchObject({ revokedReason: 'admin' })
    expect(await activeSessions('alice')).toHaveLength(0)

    await setUserStatus('alice', 'active')
    const later = now + 10 * 60_000
    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    expect(await activeSessions('alice')).toHaveLength(0)
    const relogin = await createAuthTokens('alice', { clientType: 'desktop', now: later })
    expect(await rotateRefreshToken(t1.refreshToken, later + 1000)).toBeNull()
    expect(await findUserByAccessToken(relogin.accessToken, later + 1000)).toMatchObject({
      id: 'alice',
    })
    expect(await reuseDetectedCount()).toBe(0)
  })

  test('a ban confirmed between rotating the old token and issuing new ones issues nothing', async () => {
    const now = Date.now()
    const t1 = await createAuthTokens('alice', { clientType: 'desktop', now })
    interruptBefore('insert', () => setUserStatus('alice', 'banned'))

    expect(await rotateRefreshToken(t1.refreshToken, now)).toEqual({ banned: true })
    // rotation 済みの旧 token は BAN で admin に付け替わり、片方だけの token の組も残らない。
    expect(await sessionRow(t1.refreshToken)).toMatchObject({ revokedReason: 'admin' })
    expect(await db.select().from(schema.sessions)).toHaveLength(2)
    expect(await activeSessions('alice')).toHaveLength(0)

    await setUserStatus('alice', 'active')
    expect(await rotateRefreshToken(t1.refreshToken, now + 10 * 60_000)).toBeNull()
    expect(await reuseDetectedCount()).toBe(0)
  })

  test('tokens issued by a refresh that finished before the ban are revoked by it', async () => {
    const now = Date.now()
    const { t1, t2 } = await rotatedPair('alice', now)
    await setUserStatus('alice', 'banned')
    expect(await sessionRow(t2.refreshToken)).toMatchObject({ revokedReason: 'admin' })
    expect(await findUserByAccessToken(t2.accessToken, now)).toBeNull()

    await setUserStatus('alice', 'active')
    const later = now + 10 * 60_000
    expect(await rotateRefreshToken(t2.refreshToken, later)).toBeNull()
    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    expect(await activeSessions('alice')).toHaveLength(0)
    expect(await reuseDetectedCount()).toBe(0)
  })

  test('concurrent refreshes with one token issue a single token pair and keep the grace period', async () => {
    const now = Date.now()
    const t1 = await createAuthTokens('alice', { clientType: 'desktop', now })
    let second: Awaited<ReturnType<typeof rotateRefreshToken>> | undefined
    // 1つ目が読み取った後、書き込む前に、同じ token の2つ目の refresh が完了する。
    interruptAfterModerationRead(async () => {
      second = await rotateRefreshToken(t1.refreshToken, now)
    })
    const first = await rotateRefreshToken(t1.refreshToken, now)

    expect(second && 'tokens' in second).toBe(true)
    expect(first).toBeNull()
    // 旧 access token と、新しい組の1つだけが有効（refresh token は1つだけ）。
    expect(await db.select().from(schema.sessions)).toHaveLength(4)
    const active = await activeSessions('alice')
    expect(active.filter((row) => row.kind === 'refresh')).toHaveLength(1)
    expect(await sessionRow(t1.refreshToken)).toMatchObject({ revokedReason: 'rotated' })
    // 敗れた側の再送は猶予内なので、成功した側のセッションを失効させない。
    expect(await rotateRefreshToken(t1.refreshToken, now + 60_000)).toBeNull()
    expect(await activeSessions('alice')).toHaveLength(3)
    expect(await reuseDetectedCount()).toBe(0)
  })

  test('a failed insert returns no tokens and leaves no half-issued session', async () => {
    const now = Date.now()
    const t1 = await createAuthTokens('alice', { clientType: 'desktop', now })
    const restore = interruptBefore('insert', async () => {
      throw new Error('D1 write failed')
    })
    try {
      await expect(rotateRefreshToken(t1.refreshToken, now)).rejects.toThrow('D1 write failed')
    } finally {
      restore()
    }
    expect(await db.select().from(schema.sessions)).toHaveLength(2)
    expect(await activeSessions('alice')).toHaveLength(1)
  })
})

describe('login, refresh, ban, and logout races', () => {
  const loginAlice = () =>
    loginHandler(
      event({
        method: 'POST',
        body: {
          email: 'alice@example.invalid',
          password: 'alice-password',
          client_type: 'desktop',
        },
      }),
    ) as Promise<{ access_token: string; refresh_token: string }>
  const logout = (accessToken: string | undefined, refreshToken?: string) =>
    logoutHandler(
      event({
        method: 'POST',
        token: accessToken,
        body: refreshToken ? { refresh_token: refreshToken } : {},
      }),
    )
  const groupSessions = async (sessionGroupId: string) =>
    (await activeSessions('alice')).filter((row) => row.sessionGroupId === sessionGroupId)

  test('a refresh that read a ban lifted before it revokes leaves the restored session alone', async () => {
    const now = Date.now()
    const old = await createAuthTokens('alice', { clientType: 'desktop', now })
    await setUserStatus('alice', 'banned')
    let restored: Awaited<ReturnType<typeof createAuthTokens>> | undefined
    // 古い refresh が banned を読んだ後、失効させる前に、解除と再ログインが確定する。
    interruptAfterModerationRead(async () => {
      await setUserStatus('alice', 'active')
      restored = await createAuthTokens('alice', { clientType: 'desktop', now })
    })

    expect(await rotateRefreshToken(old.refreshToken, now)).toEqual({ banned: true })
    expect(await sessionRow(restored!.refreshToken)).toMatchObject({
      revokedAt: null,
      revokedReason: null,
    })
    expect(await findUserByAccessToken(restored!.accessToken, now)).toMatchObject({ id: 'alice' })
    expect(await rotateRefreshToken(restored!.refreshToken, now)).toMatchObject({
      tokens: expect.any(Object),
    })
    // 古い token からは何も発行されない。
    expect(await rotateRefreshToken(old.refreshToken, now + 10 * 60_000)).toBeNull()
    expect(await reuseDetectedCount()).toBe(0)
  })

  test('a ban confirmed after the login checked the account leaves no valid token', async () => {
    interruptBefore('insert', () => setUserStatus('alice', 'banned'))
    await expectHttpError(loginAlice(), 403, 'ACCOUNT_BANNED')
    expect(await db.select().from(schema.sessions)).toHaveLength(0)

    await setUserStatus('alice', 'active')
    expect(await activeSessions('alice')).toHaveLength(0)
    const login = await loginAlice()
    expect(await requireIrUser(event({ token: login.access_token }))).toMatchObject({ id: 'alice' })
  })

  test('tokens issued by a login that finished before the ban never come back', async () => {
    const login = await loginAlice()
    await setUserStatus('alice', 'banned')
    expect(await activeSessions('alice')).toHaveLength(0)
    await setUserStatus('alice', 'active')
    expect(await findUserByAccessToken(login.access_token)).toBeNull()
    expect(await rotateRefreshToken(login.refresh_token)).toBeNull()
  })

  test('registration still issues a working token pair', async () => {
    const registered = (await registerHandler(
      event({
        method: 'POST',
        body: {
          email: 'dave@example.invalid',
          display_name: 'dave',
          password: 'dave-password-123',
          client_type: 'desktop',
        },
      }),
    )) as { access_token: string; refresh_token: string; player: { id: string } }
    expect(await requireIrUser(event({ token: registered.access_token }))).toMatchObject({
      id: registered.player.id,
    })
    expect(await rotateRefreshToken(registered.refresh_token)).toMatchObject({
      tokens: expect.any(Object),
    })
  })

  test('a logout confirmed between rotation and issuing new tokens issues nothing', async () => {
    const now = Date.now()
    const device = await createAuthTokens('alice', { clientType: 'desktop', now })
    const other = await createAuthTokens('alice', { clientType: 'desktop', now })
    // クライアントは rotation 中の古い組でログアウトする。
    interruptBefore('insert', () => logout(device.accessToken, device.refreshToken))

    expect(await rotateRefreshToken(device.refreshToken, now)).toBeNull()
    expect(await groupSessions(device.sessionGroupId)).toHaveLength(0)
    expect(await sessionRow(device.refreshToken)).toMatchObject({ revokedReason: 'logout' })
    expect(await groupSessions(other.sessionGroupId)).toHaveLength(2)
    expect(await reuseDetectedCount()).toBe(0)
  })

  test('logging out after a refresh also revokes the tokens that refresh issued', async () => {
    const now = Date.now()
    const { t1, t2 } = await rotatedPair('alice', now)
    // refresh の応答を受け取る前の access token でも、同じセッションをログアウトできる。
    await logout(t1.accessToken)
    expect(await findUserByAccessToken(t2.accessToken, now)).toBeNull()
    expect(await rotateRefreshToken(t2.refreshToken, now)).toBeNull()
    expect(await groupSessions(t1.sessionGroupId)).toHaveLength(0)
  })

  test('a refresh after logout issues nothing and leaves other devices alone', async () => {
    const now = Date.now()
    const later = now + 10 * 60_000
    const device = await createAuthTokens('alice', { clientType: 'desktop', now })
    const other = await rotatedPair('alice', now)
    await logout(device.accessToken, device.refreshToken)

    expect(await rotateRefreshToken(device.refreshToken, now)).toBeNull()
    expect(await findUserByAccessToken(other.t2.accessToken, now)).toMatchObject({ id: 'alice' })
    // 別の端末の再利用検知は従来どおり働く。
    expect(await rotateRefreshToken(other.t1.refreshToken, later)).toEqual({ reuseDetected: true })
    const relogin = await loginAlice()
    expect(await requireIrUser(event({ token: relogin.access_token }))).toMatchObject({
      id: 'alice',
    })
  })

  test('revoked or expired tokens cannot log out any session', async () => {
    const now = Date.now()
    const { t1, t2 } = await rotatedPair('alice', now)
    // rotation 済みの古い token だけでは、どのグループも操作できない。
    await logout(undefined, t1.refreshToken)
    expect(await findUserByAccessToken(t2.accessToken, now)).toMatchObject({ id: 'alice' })
    // 期限切れの token でも操作できない（旧 access token と新しい組の3件が残る）。
    await revokeToken(t2.refreshToken, 'refresh', 'logout', now + 31 * 86400_000)
    expect(await groupSessions(t2.sessionGroupId)).toHaveLength(3)
  })

  test('a web cookie logout during a refresh leaves the session logged out', async () => {
    const now = Date.now()
    const web = await createAuthTokens('alice', { now })
    const session = { user: { id: 'alice' }, secure: { sessionGroupId: web.sessionGroupId } }
    const originalGetUserSession = (globalThis as Record<string, unknown>).getUserSession
    Object.assign(globalThis, { getUserSession: async () => session })
    try {
      interruptBefore('insert', () =>
        logoutHandler(
          event({
            method: 'POST',
            headers: { cookie: 'bmz-session=web', origin: 'http://ir.example.invalid' },
          }),
        ),
      )
      expect(await rotateRefreshToken(web.refreshToken, now)).toBeNull()
    } finally {
      Object.assign(globalThis, { getUserSession: originalGetUserSession })
    }
    expect(await findUserByWebSession('alice', web.sessionGroupId, now)).toBeNull()
    expect(await groupSessions(web.sessionGroupId)).toHaveLength(0)
  })
})

describe('refresh token reuse detection races', () => {
  const GRACE = 5 * 60_000

  /** 猶予を過ぎた T1 による refresh が、T1 の失効理由を読んだ直後に hook を割り込ませて完了する。 */
  async function staleReuseWith(
    hook: (pair: { t1: AuthTokens; t2: AuthTokens }) => Promise<unknown>,
  ) {
    const now = Date.now()
    const later = now + 10 * 60_000
    const pair = await rotatedPair('alice', now)
    interruptAfterModerationRead(() => hook(pair))
    return { ...pair, later, result: await rotateRefreshToken(pair.t1.refreshToken, later) }
  }

  async function expectRestored(tokens: AuthTokens, at: number) {
    expect(await sessionRow(tokens.refreshToken)).toMatchObject({ revokedAt: null })
    expect(await findUserByAccessToken(tokens.accessToken, at)).toMatchObject({ id: 'alice' })
    expect(await rotateRefreshToken(tokens.refreshToken, at)).toMatchObject({
      tokens: expect.any(Object),
    })
  }

  test('a logout confirmed after the reuse check read the token protects the next login', async () => {
    let t3: AuthTokens | undefined
    const other = await createAuthTokens('alice', { clientType: 'desktop' })
    const { t1, t2, later, result } = await staleReuseWith(async ({ t2 }) => {
      await revokeToken(t2.refreshToken, 'refresh', 'logout')
      t3 = await createAuthTokens('alice', { clientType: 'desktop' })
    })

    expect(result).toBeNull()
    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    expect(await rotateRefreshToken(t2.refreshToken, later)).toBeNull()
    expect(await findUserByAccessToken(other.accessToken, later)).toMatchObject({ id: 'alice' })
    await expectRestored(t3!, later)
    expect(await reuseDetectedCount()).toBe(0)
  })

  test('a ban and unban confirmed after the reuse check read the token protect the next login', async () => {
    let t3: AuthTokens | undefined
    const { t1, t2, later, result } = await staleReuseWith(async () => {
      await setUserStatus('alice', 'banned')
      await setUserStatus('alice', 'active')
      t3 = await createAuthTokens('alice', { clientType: 'desktop' })
    })

    expect(result).toBeNull()
    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    expect(await rotateRefreshToken(t2.refreshToken, later)).toBeNull()
    await expectRestored(t3!, later)
    expect(await reuseDetectedCount()).toBe(0)
  })

  test('a password change confirmed after the reuse check read the token protects the next login', async () => {
    let t3: AuthTokens | undefined
    const { t1, t2, later, result } = await staleReuseWith(async () => {
      await revokeUserSessions('alice', 'password_changed')
      t3 = await createAuthTokens('alice', { clientType: 'desktop' })
    })

    expect(result).toBeNull()
    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    expect(await rotateRefreshToken(t2.refreshToken, later)).toBeNull()
    await expectRestored(t3!, later)
    expect(await reuseDetectedCount()).toBe(0)
  })

  test('real reuse still revokes every session of that user only', async () => {
    const now = Date.now()
    const { t1, t2 } = await rotatedPair('alice', now)
    const otherDevice = await createAuthTokens('alice', { clientType: 'desktop', now })
    const bob = await createAuthTokens('bob', { clientType: 'desktop', now })
    expect(await rotateRefreshToken(t1.refreshToken, now + GRACE + 1)).toEqual({
      reuseDetected: true,
    })
    expect(await activeSessions('alice')).toHaveLength(0)
    expect(await sessionRow(t2.refreshToken)).toMatchObject({ revokedReason: 'reuse_detected' })
    expect(await sessionRow(otherDevice.refreshToken)).toMatchObject({
      revokedReason: 'reuse_detected',
    })
    expect(await findUserByAccessToken(bob.accessToken, now + GRACE + 1)).toMatchObject({
      id: 'bob',
    })
  })

  test('the five-minute retry window keeps its boundary', async () => {
    const now = Date.now()
    const { t1, t2 } = await rotatedPair('alice', now)
    // ちょうど5分までは並行リトライとして拒否するだけ。
    expect(await rotateRefreshToken(t1.refreshToken, now + GRACE)).toBeNull()
    expect(await sessionRow(t2.refreshToken)).toMatchObject({ revokedAt: null })
    expect(await rotateRefreshToken(t1.refreshToken, now + GRACE + 1)).toEqual({
      reuseDetected: true,
    })
    expect(await sessionRow(t2.refreshToken)).toMatchObject({ revokedReason: 'reuse_detected' })
  })

  test('a reuse-detected token re-marked by a later revocation no longer revokes anything', async () => {
    const now = Date.now()
    const later = now + 10 * 60_000
    const { t1, t2 } = await rotatedPair('alice', now)
    expect(await rotateRefreshToken(t1.refreshToken, later)).toEqual({ reuseDetected: true })
    // 再利用検知済みの token は、明示的な失効が無ければ引き続き再利用として扱う。
    const fresh = await createAuthTokens('alice', { clientType: 'desktop', now: later })
    expect(await rotateRefreshToken(t2.refreshToken, later)).toEqual({ reuseDetected: true })
    expect(await findUserByAccessToken(fresh.accessToken, later)).toBeNull()

    // パスワード変更で付け替わった後は、拒否するだけ。
    await revokeUserSessions('alice', 'password_changed', later)
    const t3 = await createAuthTokens('alice', { clientType: 'desktop', now: later })
    expect(await rotateRefreshToken(t2.refreshToken, later)).toBeNull()
    expect(await findUserByAccessToken(t3.accessToken, later)).toMatchObject({ id: 'alice' })

    // 読み取りの後に再利用検知済みの token が付け替わった場合も同じ。
    const pair = await rotatedPair('alice', later)
    expect(await rotateRefreshToken(pair.t1.refreshToken, later + 10 * 60_000)).toEqual({
      reuseDetected: true,
    })
    let t4: AuthTokens | undefined
    interruptAfterModerationRead(async () => {
      await revokeUserSessions('alice', 'password_changed', later + 10 * 60_000)
      t4 = await createAuthTokens('alice', { clientType: 'desktop', now: later + 10 * 60_000 })
    })
    expect(await rotateRefreshToken(pair.t2.refreshToken, later + 10 * 60_000)).toBeNull()
    expect(await sessionRow(t4!.refreshToken)).toMatchObject({ revokedAt: null })
  })

  test('concurrent reuse of one stale token and explicit revocations resolve in commit order', async () => {
    const now = Date.now()
    const later = now + 10 * 60_000
    const { t1 } = await rotatedPair('alice', now)
    let concurrent: Awaited<ReturnType<typeof rotateRefreshToken>> | undefined
    // 同じ古い token の2つの再利用が重なっても、どちらも再利用として扱い、全失効は1回分。
    interruptAfterModerationRead(async () => {
      concurrent = await rotateRefreshToken(t1.refreshToken, later)
    })
    expect(await rotateRefreshToken(t1.refreshToken, later)).toEqual({ reuseDetected: true })
    expect(concurrent).toEqual({ reuseDetected: true })
    expect(await activeSessions('alice')).toHaveLength(0)

    // 再利用検知が先に確定した後の明示的な失効とログインは、そのまま有効。
    await revokeUserSessions('alice', 'password_changed', later)
    const t3 = await createAuthTokens('alice', { clientType: 'desktop', now: later })
    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    await expectRestored(t3, later)
  })
})

describe('explicitly revoked token generations', () => {
  test('rotated tokens of a logged-out desktop session are only rejected', async () => {
    const now = Date.now()
    const later = now + 10 * 60_000
    const { t1, t2 } = await rotatedPair('alice', now)
    const otherDevice = await createAuthTokens('alice', { clientType: 'desktop', now })
    await revokeToken(t2.accessToken, 'access', 'logout', now)
    await revokeToken(t2.refreshToken, 'refresh', 'logout', now)
    const t3 = await createAuthTokens('alice', { clientType: 'desktop', now: later })

    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    expect(await rotateRefreshToken(t2.refreshToken, later)).toBeNull()
    expect(await sessionRow(t1.refreshToken)).toMatchObject({ revokedReason: 'logout' })
    expect(await findUserByAccessToken(t3.accessToken, later)).toMatchObject({ id: 'alice' })
    expect(await findUserByAccessToken(otherDevice.accessToken, later)).toMatchObject({
      id: 'alice',
    })
    expect(await rotateRefreshToken(t3.refreshToken, later)).toMatchObject({
      tokens: expect.any(Object),
    })
    expect(await reuseDetectedCount()).toBe(0)
  })

  test('logging out with a stale token keeps reuse detection for that session', async () => {
    const now = Date.now()
    const later = now + 10 * 60_000
    const { t1, t2 } = await rotatedPair('alice', now)
    // 盗まれた古い token でログアウトしても、そのグループの再利用検知は外れない。
    await revokeToken(t1.refreshToken, 'refresh', 'logout', now)
    expect(await sessionRow(t1.refreshToken)).toMatchObject({ revokedReason: 'rotated' })
    expect(await rotateRefreshToken(t1.refreshToken, later)).toEqual({ reuseDetected: true })
    expect(await findUserByAccessToken(t2.accessToken, later)).toBeNull()
  })

  test('web logout retires rotated tokens of that cookie session only', async () => {
    const now = Date.now()
    const later = now + 10 * 60_000
    const { t1, t2 } = await rotatedPair('alice', now, 'web')
    const other = await rotatedPair('alice', now, 'desktop')
    await revokeWebSession('alice', t2.sessionGroupId)
    const t3 = await createAuthTokens('alice', { clientType: 'web', now: later })

    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    expect(await findUserByAccessToken(t3.accessToken, later)).toMatchObject({ id: 'alice' })
    expect(await findUserByAccessToken(other.t2.accessToken, later)).toMatchObject({ id: 'alice' })
    // 対象外の端末では、猶予後の再利用を従来どおり検知する。
    expect(await rotateRefreshToken(other.t1.refreshToken, later)).toEqual({ reuseDetected: true })
    expect(await findUserByAccessToken(t3.accessToken, later)).toBeNull()
  })

  test('revoking one session from the session list leaves the other sessions alone', async () => {
    const now = Date.now()
    const later = now + 10 * 60_000
    const target = await rotatedPair('alice', now)
    const [targetSession] = await listUserSessions('alice', now)
    const other = await rotatedPair('alice', now)
    expect(await revokeUserSessionById('alice', targetSession!.id, 'logout', now)).toBeTrue()
    const relogin = await createAuthTokens('alice', { clientType: 'desktop', now: later })

    expect(await rotateRefreshToken(target.t1.refreshToken, later)).toBeNull()
    expect(await rotateRefreshToken(target.t2.refreshToken, later)).toBeNull()
    expect(await findUserByAccessToken(other.t2.accessToken, later)).toMatchObject({ id: 'alice' })
    expect(await findUserByAccessToken(relogin.accessToken, later)).toMatchObject({ id: 'alice' })
    expect(await reuseDetectedCount()).toBe(0)
    // 別のグループの rotation と再利用検知はそのまま働く。
    expect(await rotateRefreshToken(other.t2.refreshToken, later)).toMatchObject({
      tokens: expect.any(Object),
    })
    expect(await rotateRefreshToken(other.t1.refreshToken, later)).toEqual({ reuseDetected: true })
  })

  test('tokens rotated before a password change never revoke later sessions', async () => {
    const now = Date.now()
    const later = now + 10 * 60_000
    const { t1, t2 } = await rotatedPair('alice', now)
    const otherDevice = await createAuthTokens('alice', { clientType: 'desktop', now })
    await revokeUserSessions('alice', 'password_changed', now)
    expect(await activeSessions('alice')).toHaveLength(0)
    const t3 = await createAuthTokens('alice', { clientType: 'desktop', now: later })

    expect(await rotateRefreshToken(t1.refreshToken, later)).toBeNull()
    expect(await rotateRefreshToken(t2.refreshToken, later)).toBeNull()
    expect(await rotateRefreshToken(otherDevice.refreshToken, later)).toBeNull()
    expect(await findUserByAccessToken(t3.accessToken, later)).toMatchObject({ id: 'alice' })

    // パスワード変更後に発行された token の再利用は、従来どおり検知する。
    const t4 = await rotateRefreshToken(t3.refreshToken, later)
    expect(t4 && 'tokens' in t4).toBe(true)
    expect(await rotateRefreshToken(t3.refreshToken, later + 10 * 60_000)).toEqual({
      reuseDetected: true,
    })
  })
})

describe('chart moderation', () => {
  test('active and under_review charts accept scores and remain public', async () => {
    await submitScore({ id: 'alice' }, submission(), [], 10)
    await setChartStatus(CHART_A, 'under_review')
    await submitScore({ id: 'bob' }, submission({ exScore: 150 }), [], 10)
    const ranking = await getRanking(null, CHART_A, rankingQuery())
    expect(ranking.ranking.entries.map((entry) => entry.player.id)).toEqual(['alice', 'bob'])
  })

  test('blocked charts reject new scores, idempotent resends, backfills, and courses', async () => {
    const prior = submission({ sha256: CHART_B, key: 'before-block' })
    await submitScore({ id: 'alice' }, prior, [], 10)
    await setChartStatus(CHART_B, 'blocked')
    const before = await db.select().from(schema.scores)

    await expectModerationError(
      submitScore({ id: 'bob' }, submission({ sha256: CHART_B }), [], 10),
      'CHART_BLOCKED',
    )
    await expectModerationError(
      submitScore({ id: 'alice' }, prior, ['global'], 10),
      'CHART_BLOCKED',
    )
    const backfill = submission({ sha256: CHART_B })
    backfill.play_options = { device_type: 'keyboard', submission_source: 'local_backfill' }
    const token = await createAuthTokens('bob')
    await expectHttpError(
      scoresPostHandler(event({ method: 'POST', body: { ...backfill }, token: token.accessToken })),
      403,
      'CHART_BLOCKED',
    )
    // 未登録の譜面を事前ブロックした場合も charts / scores / best_scores を作らない。
    const unregistered = 'c'.repeat(64)
    await setChartStatus(unregistered, 'blocked')
    await expectModerationError(
      submitScore({ id: 'bob' }, submission({ sha256: unregistered }), [], 10),
      'CHART_BLOCKED',
    )
    expect(await db.select().from(schema.scores)).toEqual(before)
    expect(
      await db.select().from(schema.charts).where(eq(schema.charts.sha256, unregistered)),
    ).toHaveLength(0)
    // 管理画面は応答の SHA-256 で選択中の譜面と照合する。未登録の譜面でも返す。
    expect(await getChartModerationDetail(unregistered)).toMatchObject({
      sha256: unregistered,
      chart: null,
      moderation: { status: 'blocked' },
    })
    expect((await getChartModerationDetail(CHART_B)).sha256).toBe(CHART_B)

    const charts = [CHART_A, CHART_B]
    await expectModerationError(
      submitCourseScore({ id: 'bob' }, coursePayload(charts, 'course-blocked')),
      'CHART_BLOCKED',
    )
    expect(await db.select().from(schema.courseScores)).toHaveLength(0)
  })

  test('hidden charts reject submissions with a distinct code', async () => {
    await setChartStatus(CHART_A, 'hidden')
    await expectModerationError(submitScore({ id: 'alice' }, submission(), [], 10), 'CHART_HIDDEN')
    await expect(assertCanSubmit('alice', [CHART_B])).resolves.toBeUndefined()
  })

  test('hidden and blocked charts disappear from public reads and return when restored', async () => {
    const aliceA = await submitScore({ id: 'alice' }, submission(), [], 10)
    const aliceB = await submitScore(
      { id: 'alice' },
      submission({ sha256: CHART_B, md5: MD5_B }),
      [],
      10,
    )
    await submitScore(
      { id: 'bob' },
      submission({ sha256: CHART_B, md5: MD5_B, exScore: 100 }),
      [],
      10,
    )
    expect(await lookupChartSha256ByMd5(MD5_B)).toBe(CHART_B)
    await db
      .insert(schema.rivalRelationships)
      .values({ ownerPlayerId: 'bob', targetPlayerId: 'alice' })
    await db.insert(schema.replayObjects).values({
      id: 'replay-b',
      scoreId: aliceB.score_id,
      playerId: 'alice',
      objectPath: 'alice/replay-b',
      hash: 'h',
      format: 'bmz-replay-v1',
      status: 'verified',
    })
    const today = new Date(Date.now() + 9 * 3600_000).toISOString().slice(0, 10)
    const dailyBefore = await loadDailyReport({ playerId: 'alice', date: today, mode: 'all' })
    expect(dailyBefore!.charts).toHaveLength(2)

    for (const status of ['hidden', 'blocked'] as const) {
      await setChartStatus(CHART_B, status)
      const chartList = await chartsIndexHandler(event({ path: '/api/v1/charts' }))
      expect(chartList.charts.map((chart: { sha256: string }) => chart.sha256)).toEqual([CHART_A])
      expect(chartList.pagination.total).toBe(1)
      await expectHttpError(chartDetailHandler(event({ params: { sha256: CHART_B } })), 404)
      expect(await lookupChartSha256ByMd5(MD5_B)).toBeNull()
      expect((await getRanking(null, CHART_B, rankingQuery())).ranking.entries).toHaveLength(0)
      const profile = await playerDetailHandler(event({ params: { id: 'alice' } }))
      expect(profile.best_scores.map((row: { chart_sha256: string }) => row.chart_sha256)).toEqual([
        CHART_A,
      ])
      const players = await playersIndexHandler(event({ path: '/api/v1/players' }))
      const alice = players.players.find((player: { id: string }) => player.id === 'alice')
      expect(alice.best_score_count).toBe(1)
      const daily = await loadDailyReport({ playerId: 'alice', date: today, mode: 'all' })
      expect(daily!.charts.map((chart) => chart.chart.sha256)).toEqual([CHART_A])
      const comparison = await loadRivalComparison('bob', 'alice', 50, 0)
      expect(comparison!.pagination.total).toBe(0)
      await expectHttpError(scoreDetailHandler(event({ params: { id: aliceB.score_id } })), 404)
      await expectHttpError(
        replayHandler(
          event({
            path: `/api/v1/scores/${aliceB.score_id}/replay`,
            params: { id: aliceB.score_id },
          }),
        ),
        404,
      )
      // 本人は自分のスコア詳細を確認できる。
      const own = await createAuthTokens('alice')
      expect(
        (
          await scoreDetailHandler(
            event({ params: { id: aliceB.score_id }, token: own.accessToken }),
          )
        ).score.id,
      ).toBe(aliceB.score_id)
    }

    // 既存スコアは削除しない。
    expect(await db.select().from(schema.scores)).toHaveLength(3)
    expect(await db.select().from(schema.bestScores)).toHaveLength(3)

    await setChartStatus(CHART_B, 'active')
    expect((await getRanking(null, CHART_B, rankingQuery())).ranking.entries).toHaveLength(2)
    expect(await lookupChartSha256ByMd5(MD5_B)).toBe(CHART_B)
    const profile = await playerDetailHandler(event({ params: { id: 'alice' } }))
    expect(profile.best_scores).toHaveLength(2)
    expect(
      (
        await replayHandler(
          event({
            path: `/api/v1/scores/${aliceB.score_id}/replay`,
            params: { id: aliceB.score_id },
          }),
        )
      ).status,
    ).toBe('verified')
    expect((await scoreDetailHandler(event({ params: { id: aliceA.score_id } }))).score.id).toBe(
      aliceA.score_id,
    )
    const daily = await loadDailyReport({ playerId: 'alice', date: today, mode: 'all' })
    expect(daily!.charts).toHaveLength(2)
  })
})

function coursePayload(charts: string[], key: string, exScore = 100) {
  return {
    client: { name: 'BMZ', version: 'test', platform: 'windows' },
    course: { course_hash: computeCourseHash(charts, {}), charts, title: 'Course' },
    rule: {
      gauge: 'Normal',
      ln_policy: 'AutoLn',
      rule_mode: 'Beatoraja' as const,
      scoring: 'bms_ex_score_v1' as const,
    },
    result: {
      clear: 'Normal',
      course_clear: true,
      course_failed: false,
      played_entries: charts.length,
      ex_score: exScore,
      max_ex_score: 400,
      max_combo: 50,
      bp: 5,
      judges: {},
      gauge_value: 80,
      entries: charts.map(() => ({})),
      played_at: 1234567890,
    },
    play_options: { device_type: 'keyboard' },
    idempotency_key: key,
  }
}

describe('rankings, courses, and aggregates', () => {
  for (const [route, handler] of [
    ['', courseDetailHandler],
    ['/ranking', courseRankingHandler],
    ['/self-scores', courseSelfScoresHandler],
  ] as const) {
    test(`invalid course hash returns 400 for /courses/[hash]${route}`, async () => {
      const { accessToken: token } = await createAuthTokens('alice')
      const request = event({
        path: `/api/v1/courses/invalid${route}`,
        params: { hash: 'invalid' },
        token,
      })
      await expectHttpError(handler(request), 400)
    })

    if (!route) continue
    test(`invalid course rule returns 400 for /courses/[hash]${route}`, async () => {
      const { accessToken: token } = await createAuthTokens('alice')
      const payload = coursePayload([CHART_A, CHART_B], 'query-validation')
      await submitCourseScore({ id: 'alice' }, payload)
      const hash = payload.course.course_hash
      const request = (rule: string) =>
        handler(
          event({
            path: `/api/v1/courses/${hash}${route}?rule_mode=${rule}`,
            params: { hash },
            token,
          }),
        )
      await expectHttpError(request('invalid'), 400)
      await expectHttpError(request('Dx&rule_mode=Beatoraja'), 400)
      await request('ALL')
      await request('Beatoraja')
    })
  }

  test('list pagination normalizes fractional parameters before querying SQLite', async () => {
    const hash = computeCourseHash([CHART_A], {})
    const { accessToken: token } = await createAuthTokens('alice')
    const routes = [
      [chartsIndexHandler, '/api/v1/charts'],
      [coursesIndexHandler, '/api/v1/courses'],
      [playersIndexHandler, '/api/v1/players'],
      [courseSelfScoresHandler, `/api/v1/courses/${hash}/self-scores`],
    ] as const

    for (const [handler, path] of routes) {
      const load = (query: string) =>
        handler(event({ path: `${path}?${query}`, token, params: { hash } }))
      const page = await load('limit=1.9&offset=1.5')
      expect(page.pagination).toMatchObject({ limit: 1, offset: 1 })
      expect(page).toEqual(await load('limit=1&offset=1'))
      expect((await load('limit=0&offset=-1')).pagination).toMatchObject({ limit: 50, offset: 0 })
      expect((await load('limit=invalid&offset=Infinity')).pagination).toMatchObject({
        limit: 50,
        offset: 0,
      })
      expect((await load('limit=123&offset=100001')).pagination).toMatchObject({
        limit: 100,
        offset: 100001,
      })
      expect((await load('limit=-1&offset=1e30')).pagination).toMatchObject({
        limit: 1,
        offset: Number.MAX_SAFE_INTEGER,
      })
    }
  })

  test('account and admin pagination keep their own defaults and bounds', async () => {
    const { accessToken: token } = await createAuthTokens('alice')
    const load = (query: string) =>
      ownScoresHandler(event({ path: `/api/v1/me/scores?${query}`, token }))
    expect((await load('')).pagination).toMatchObject({ limit: 100, offset: 0 })
    expect((await load('limit=600&offset=123456')).pagination).toMatchObject({
      limit: 500,
      offset: 100000,
    })
    expect((await load('limit=0&offset=1.5')).pagination).toMatchObject({ limit: 1, offset: 1 })
    expect(parsePage({}, 25)).toEqual({ limit: 25, offset: 0 })
    expect(parsePage({ limit: '500', offset: '123456' })).toEqual({ limit: 100, offset: 100000 })
    expect(parsePage({ limit: '0', offset: '1.5' })).toEqual({ limit: 1, offset: 1 })
  })

  test('course details use public score policies when chart metadata is incomplete', async () => {
    const charts = [CHART_A, CHART_B]
    for (const [id, policy] of [
      ['alice', 'ForceCn'],
      ['alice', 'ForceHcn'],
      ['bob', 'AutoHcn'],
      ['carol', 'AutoCn'],
    ] as const) {
      const payload = coursePayload(charts, policy)
      payload.rule.ln_policy = policy
      await submitCourseScore({ id }, payload)
    }
    await setUserStatus('carol', 'banned')
    await db
      .update(schema.courseScores)
      .set({ accepted: false })
      .where(eq(schema.courseScores.playerId, 'bob'))
    const hash = computeCourseHash(charts, {})
    const load = () =>
      courseDetailHandler(event({ path: `/api/v1/courses/${hash}`, params: { hash } }))
    const expected = { course: { ln_policies: ['ForceCn', 'ForceHcn'] }, stats: { play_count: 2 } }
    expect(await load()).toMatchObject(expected)
    await db.insert(schema.charts).values({ sha256: CHART_A, mode: '7K' })
    expect(await load()).toMatchObject(expected)
    await db.insert(schema.charts).values({ sha256: CHART_B, mode: '7K', hasUndefinedLn: true })
    expect(await load()).toMatchObject({
      course: { ln_policies: [], ln_profile: { has_undefined_ln: true } },
    })
  })

  test('a retry cannot move a legacy course attempt to a battle best', async () => {
    const { accessToken: token } = await createAuthTokens('alice')
    const payload = coursePayload([CHART_A], 'legacy-course')
    const post = (double_option?: string) =>
      courseScoresPostHandler(
        event({
          method: 'POST',
          token,
          body: { ...payload, play_options: { ...payload.play_options, double_option } },
        }),
      )
    const original = await post()
    // After migration 0030 the old Worker can persist the history but fail its best upsert.
    await db.delete(schema.bestCourseScores)
    await expectHttpError(post('battle'), 409)
    await expectHttpError(post('battle_auto_scratch'), 409)
    expect(await db.select().from(schema.bestCourseScores)).toHaveLength(0)
    expect(await post('off')).toMatchObject({
      course_score_id: original.course_score_id,
      best_updated: true,
    })
    expect(await db.select().from(schema.courseScores)).toHaveLength(1)
  })

  test('course bests, ranks and history isolate each double option before ranking', async () => {
    const charts = [CHART_A, CHART_B]
    const hash = computeCourseHash(charts, {})
    const { accessToken: token } = await createAuthTokens('alice')
    const submit = (id: string, key: string, ex: number, option?: string) => {
      const payload = coursePayload(charts, key, ex)
      return submitCourseScore(
        { id },
        {
          ...payload,
          play_options: { ...payload.play_options, double_option: option },
        },
      )
    }
    await submit('alice', 'old', 100)
    await submit('alice', 'flip', 90, 'flip')
    await submit('alice', 'battle', 250, 'battle')
    await submit('alice', 'as', 350, 'battle_auto_scratch')
    await submit('bob', 'better', 300, 'battle')
    const bests = await db
      .select()
      .from(schema.bestCourseScores)
      .where(eq(schema.bestCourseScores.playerId, 'alice'))
    expect(Object.fromEntries(bests.map((s) => [s.doubleOption, s.exScore]))).toEqual({
      off: 100,
      battle: 250,
      battle_auto_scratch: 350,
    })
    for (const [option, ex, rank, total, count] of [
      ['off', 100, 1, 1, 2],
      ['battle', 250, 2, 2, 1],
      ['battle_auto_scratch', 350, 1, 1, 1],
    ] as const) {
      const query = option === 'off' ? '' : `&double_option=${option}`
      const request = (route: string) =>
        event({
          path: `/api/v1/courses/${hash}/${route}?limit=1${query}`,
          params: { hash },
          token,
        })
      const ranking = await courseRankingHandler(request('ranking'))
      expect(ranking.rule.double_option).toBe(option)
      expect(ranking.ranking.pagination.total).toBe(total)
      expect(ranking.ranking.self).toMatchObject({
        rank,
        entry: { score: { double_option: option, ex_score: ex } },
      })
      const history = await courseSelfScoresHandler(request('self-scores'))
      expect(history.pagination.total).toBe(count)
      expect(history.scores[0].double_option).toBe(option)
    }
    await expect(
      courseRankingHandler(
        event({
          path: `/api/v1/courses/${hash}/ranking?double_option=invalid`,
          params: { hash },
        }),
      ),
    ).rejects.toMatchObject({ statusCode: 400 })
  })

  test('course rankings and self history return the client version of each score', async () => {
    const charts = [CHART_A, CHART_B]
    const bestPayload = coursePayload(charts, 'best-attempt', 300)
    bestPayload.client.version = '0.5.3'
    const best = await submitCourseScore({ id: 'alice' }, bestPayload)
    const newerPayload = coursePayload(charts, 'another-attempt', 200)
    newerPayload.client.version = '0.5.4'
    const newer = await submitCourseScore({ id: 'alice' }, newerPayload)
    const hash = bestPayload.course.course_hash

    const ranking = await courseRankingHandler(
      event({ path: `/api/v1/courses/${hash}/ranking`, params: { hash } }),
    )
    expect(ranking.ranking.entries[0].score).toMatchObject({
      course_score_id: best.course_score_id,
      client_name: 'BMZ',
      client_version: '0.5.3',
    })

    const { accessToken: token } = await createAuthTokens('alice')
    const history = await courseSelfScoresHandler(
      event({ path: `/api/v1/courses/${hash}/self-scores`, params: { hash }, token }),
    )
    expect(history.scores).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ course_score_id: best.course_score_id, client_version: '0.5.3' }),
        expect.objectContaining({
          course_score_id: newer.course_score_id,
          client_version: '0.5.4',
        }),
      ]),
    )
  })

  test('difficulty table options use the active generation and preserve the level order', async () => {
    await db.insert(schema.difficultyTables).values([
      {
        id: 'stella',
        name: 'Stella',
        symbol: 'st',
        sourceUrl: 'https://example.invalid/st',
        activeGeneration: 'current',
        levelOrder: ['10', 'declared-only', '2'],
        priority: 1,
      },
      { id: 'unsynced', sourceUrl: 'https://example.invalid/unsynced' },
      {
        id: 'insane',
        name: 'Insane',
        symbol: '★',
        sourceUrl: 'https://example.invalid/insane',
        activeGeneration: 'current',
      },
    ])
    const stella = { tableId: 'stella', generation: 'current' }
    await db.insert(schema.difficultyTableEntries).values([
      { ...stella, level: '30' },
      { ...stella, level: '2' },
      { ...stella, level: '3' },
      { ...stella, level: '2' },
      { ...stella, level: '10' },
      { ...stella, level: 'retired', generation: 'old' },
      { tableId: 'unsynced', generation: 'current', level: '1' },
      { tableId: 'insane', generation: 'current', level: '1' },
    ])
    const result = await difficultyTablesHandler(event({ path: '/api/v1/difficulty-tables' }))
    const cached = await difficultyTablesHandler(event({ path: '/api/v1/difficulty-tables' }))
    expect(cached.tables).toBe(result.tables)
    const clock = spyOn(Date, 'now').mockReturnValue(Date.now() + 61_000)
    try {
      const refreshed = await difficultyTablesHandler(event({ path: '/api/v1/difficulty-tables' }))
      expect(refreshed.tables).not.toBe(result.tables)
      expect(refreshed.tables).toEqual(result.tables)
    } finally {
      clock.mockRestore()
    }
    expect(result.tables).toEqual([
      { id: 'insane', name: 'Insane', symbol: '★', levels: ['1'] },
      { id: 'stella', name: 'Stella', symbol: 'st', levels: ['10', '2', '3', '30'] },
    ])
  })

  test('difficulty filters match displayed labels before paging and respect visibility', async () => {
    const stellaStorageId = 'table_9abc25b8185039f40a7775156f4092b5'
    const hashes = ['a', 'b', 'c', 'd', 'e', 'f'].map((value) => value.repeat(64))
    const md5s = ['a', 'b', 'c', 'd', 'e', 'f'].map((value) => value.repeat(32))
    for (const [i, sha256] of hashes.entries()) {
      await db.insert(schema.charts).values({
        sha256,
        md5: md5s[i]!.toUpperCase(),
        mode: '7K',
        title: [0, 2, 4].includes(i) ? 'Stella fixture' : 'Other chart',
        createdAt: new Date(1000 + i),
      })
    }
    await db.insert(schema.difficultyTables).values([
      {
        id: stellaStorageId,
        name: 'Stella',
        symbol: 'st',
        sourceUrl: 'https://stellabms.xyz/st/table.html',
        activeGeneration: 'current',
        levelOrder: ['2', '1+'],
      },
      {
        id: 'insane',
        name: 'Insane',
        symbol: '★',
        sourceUrl: 'https://example.invalid/insane',
        activeGeneration: 'current',
      },
    ])
    const level = { tableId: stellaStorageId, level: '1+', generation: 'current' }
    await db.insert(schema.difficultyTableEntries).values([
      { ...level, md5: md5s[0] },
      { ...level, md5: md5s[0], sha256: hashes[0] },
      { ...level, sha256: hashes[1] },
      { ...level, sha256: hashes[2] },
      { ...level, sha256: hashes[3], generation: 'old' },
      { ...level, sha256: hashes[4] },
      { ...level, level: '2', md5: md5s[5] },
      { tableId: 'insane', level: '20', md5: md5s[1], generation: 'current' },
      { tableId: 'insane', level: '20', md5: md5s[2], generation: 'old' },
    ])
    await setChartStatus(hashes[4]!, 'hidden')
    const url = '/api/v1/charts?difficulty_table=stella&difficulty_level=1%2B&q=Stella&limit=1'
    const first = await chartsIndexHandler(event({ path: url }))
    expect(
      await chartsIndexHandler(event({ path: url.replace('stella', stellaStorageId) })),
    ).toEqual(first)
    const catalog = await difficultyTablesHandler(event({ path: '/api/v1/difficulty-tables' }))
    expect(catalog.tables).toContainEqual({
      id: 'stella',
      legacy_id: stellaStorageId,
      name: 'Stella',
      symbol: 'st',
      levels: ['2', '1+'],
    })
    expect(first.pagination).toEqual({ limit: 1, offset: 0, total: 2, has_more: true })
    expect(first.charts[0]).not.toHaveProperty('total')
    const pastEnd = await chartsIndexHandler(event({ path: `${url}&offset=2` }))
    expect(pastEnd.charts).toEqual([])
    expect(pastEnd.pagination).toEqual({ limit: 1, offset: 2, total: 2, has_more: false })
    expect(first.difficulty_filter).toEqual({
      table_id: 'stella',
      table_name: 'Stella',
      symbol: 'st',
      level: '1+',
    })
    expect(first.charts).toMatchObject([
      { sha256: hashes[2], difficulty_labels: [first.difficulty_filter] },
    ])
    const second = await chartsIndexHandler(event({ path: `${url}&offset=1` }))
    expect(second.charts).toMatchObject([
      { sha256: hashes[0], difficulty_labels: [first.difficulty_filter] },
    ])
    const all = await chartsIndexHandler(
      event({ path: '/api/v1/charts?difficulty_table=stella&difficulty_level=1%2B' }),
    )
    expect(all.pagination.total).toBe(2)
    const noTitleMatch = await chartsIndexHandler(
      event({ path: url.replace('q=Stella', 'q=Other') }),
    )
    expect(noTitleMatch.pagination.total).toBe(0)
    const tableOnly = await chartsIndexHandler(
      event({ path: '/api/v1/charts?difficulty_table=stella' }),
    )
    expect(tableOnly.pagination.total).toBe(3)
    expect(tableOnly.charts.map((chart: { sha256: string }) => chart.sha256)).toEqual([
      hashes[5],
      hashes[2],
      hashes[0],
    ])
    const sortedUrl = '/api/v1/charts?difficulty_table=stella&sort=table_level'
    const sorted = await chartsIndexHandler(event({ path: sortedUrl }))
    expect(sorted.charts.map((chart: { sha256: string }) => chart.sha256)).toEqual([
      hashes[5],
      hashes[0],
      hashes[2],
    ])
    const sortedPage = await chartsIndexHandler(
      event({ path: `${sortedUrl}&order=desc&limit=1&offset=2` }),
    )
    expect(sortedPage.charts).toMatchObject([{ sha256: hashes[5] }])
    const tableAndTitle = await chartsIndexHandler(
      event({ path: '/api/v1/charts?difficulty_table=stella&q=Other' }),
    )
    expect(tableAndTitle.charts.map((chart: { sha256: string }) => chart.sha256)).toEqual([
      hashes[5],
    ])
    const distribution = await analysisHandler(
      event({ path: '/api/v1/analysis?player=alice&table=stella' }),
    )
    expect(distribution.table).toEqual({ id: 'stella', name: 'Stella', symbol: 'st' })
    expect(
      await analysisHandler(
        event({ path: `/api/v1/analysis?player=alice&table=${stellaStorageId}` }),
      ),
    ).toEqual(distribution)
    expect(distribution.levels).toEqual([
      { level: '2', total: 1, segments: [{ rank: 0, count: 1 }] },
      { level: '1+', total: 2, segments: [{ rank: 0, count: 2 }] },
    ])
    const segmentUrl = '/api/v1/analysis/charts?player=alice&level=1%2B&rank=0&table='
    const segment = await analysisChartsHandler(event({ path: `${segmentUrl}stella` }))
    expect(segment.pagination.total).toBe(2)
    expect(await analysisChartsHandler(event({ path: segmentUrl + stellaStorageId }))).toEqual(
      segment,
    )
  })

  test('chart and course lists sort matching rows in both directions before slicing a page', async () => {
    const hashes = [CHART_A, CHART_B, 'c'.repeat(64)]
    await db.insert(schema.charts).values([
      {
        sha256: hashes[0]!,
        mode: '7K',
        title: 'Zebra',
        artist: 'Aaron',
        level: 4,
        notes: 100,
        createdAt: new Date(1000),
      },
      {
        sha256: hashes[1]!,
        mode: '7K',
        title: 'alfa',
        artist: 'Zed',
        level: 9,
        notes: 50,
        createdAt: new Date(2000),
      },
      { sha256: hashes[2]!, mode: '7K', title: 'beta', notes: 200, createdAt: new Date(3000) },
    ])
    for (const [sort, ascending, descending] of [
      ['created_at', [0, 1, 2], [2, 1, 0]],
      ['title', [1, 2, 0], [0, 2, 1]],
      ['artist', [0, 1, 2], [1, 0, 2]],
      ['level', [0, 1, 2], [1, 0, 2]],
      ['notes', [1, 0, 2], [2, 0, 1]],
    ] as const) {
      for (const [order, positions] of [
        ['asc', ascending],
        ['desc', descending],
      ] as const) {
        const page = await chartsIndexHandler(
          event({ path: `/api/v1/charts?sort=${sort}&order=${order}&limit=2&offset=1` }),
        )
        expect(page.charts.map((chart: { sha256: string }) => chart.sha256)).toEqual(
          positions.slice(1).map((i) => hashes[i]),
        )
      }
    }
    const defaultCharts = await chartsIndexHandler(
      event({ path: '/api/v1/charts?sort=table_level&order=asc&limit=1' }),
    )
    expect(defaultCharts.charts).toMatchObject([{ sha256: hashes[2] }])

    const courses = [
      { courseHash: 'z', title: 'Zebra', charts: hashes, chartCount: 3, createdAt: new Date(1000) },
      {
        courseHash: 'a',
        title: 'alfa',
        charts: hashes.slice(0, 1),
        chartCount: 1,
        createdAt: new Date(2000),
      },
      {
        courseHash: 'b',
        title: 'beta',
        charts: hashes.slice(0, 2),
        chartCount: 2,
        createdAt: new Date(3000),
      },
    ]
    await db.insert(schema.irCourses).values(courses)
    for (const [query, expected] of [
      ['', ['b', 'a', 'z']],
      ['sort=created_at&order=asc', ['z', 'a', 'b']],
      ['sort=title', ['a', 'b', 'z']],
      ['sort=title&order=desc', ['z', 'b', 'a']],
      ['sort=chart_count', ['a', 'b', 'z']],
      ['sort=chart_count&order=desc', ['z', 'b', 'a']],
    ] as const) {
      const page = await coursesIndexHandler(
        event({ path: `/api/v1/courses?${query}&limit=2&offset=1` }),
      )
      expect(page.courses.map((course: { course_hash: string }) => course.course_hash)).toEqual(
        expected.slice(1),
      )
    }
  })

  test('difficulty distributions show best lamps and score grades and page through the selected segment', async () => {
    const thirdChart = 'c'.repeat(64)
    const md5 = 'a'.repeat(32)
    const bestLamp = submission({ md5, exScore: 176, clear: 'Hard', key: 'high-lamp' })
    await submitScore({ id: 'alice' }, bestLamp, [], 10)
    const bestRate = submission({ md5, exScore: 160, clear: 'Normal', key: 'high-rate' })
    bestRate.chart.notes = { total: 100 }
    bestRate.result.notes = 90
    bestRate.result.max_combo = 90
    await submitScore({ id: 'alice' }, bestRate, [], 10)
    const battle = submission({ md5, clear: 'Max', key: 'battle' })
    battle.play_options.double_option = 'battle'
    await submitScore({ id: 'alice' }, battle, [], 10)
    await submitScore({ id: 'bob' }, submission({ sha256: CHART_B, md5: MD5_B }), [], 10)
    await db.insert(schema.charts).values({ sha256: thirdChart, title: 'Third chart', mode: '7K' })
    await db.insert(schema.difficultyTables).values({
      id: 'fixture',
      sourceUrl: 'https://example.invalid/table',
      symbol: 'st',
      name: 'Fixture',
      activeGeneration: 'current',
      levelOrder: ['10', '2'],
    })
    const level2 = { tableId: 'fixture', level: '2', generation: 'current' }
    await db.insert(schema.difficultyTableEntries).values([
      { ...level2, md5 },
      { ...level2, md5, sha256: CHART_A },
      { ...level2, level: '10', sha256: CHART_A },
      { ...level2, level: '10', md5: MD5_B },
      { ...level2, level: '10', sha256: thirdChart },
    ])

    const token = (await createAuthTokens('alice')).accessToken
    await expectHttpError(analysisHandler(event({ path: '/api/v1/analysis' })), 401)
    const clearReport = await analysisHandler(event({ path: '/api/v1/analysis', token }))
    expect(clearReport.player.id).toBe('alice')
    expect(clearReport.table.id).toBe('fixture')
    expect(clearReport.levels).toEqual([
      { level: '10', total: 2, segments: [{ rank: 0, count: 2 }] },
      { level: '2', total: 1, segments: [{ rank: 5, count: 1 }] },
    ])
    const grades = await analysisHandler(
      event({ path: '/api/v1/analysis?player=alice&mode=score' }),
    )
    expect(grades.levels[1]).toEqual({ level: '2', total: 1, segments: [{ rank: 8, count: 1 }] })
    const url = '/api/v1/analysis/charts?player=alice&table=fixture'
    const aaa = await analysisChartsHandler(event({ path: `${url}&level=2&rank=8&mode=score` }))
    expect(aaa.charts).toMatchObject([{ sha256: CHART_A }])
    const noPlay = await analysisChartsHandler(
      event({ path: `${url}&level=10&rank=0&limit=1&offset=1` }),
    )
    expect(noPlay.charts).toMatchObject([{ sha256: thirdChart }])
    expect(noPlay.pagination).toEqual({ limit: 1, offset: 1, total: 2, has_more: false })
    await expectHttpError(analysisChartsHandler(event({ path: `${url}&level=2&rank=10` })), 400)
    await setUserStatus('alice', 'banned')
    await expectHttpError(analysisHandler(event({ path: '/api/v1/analysis?player=alice' })), 404)
    await expectHttpError(analysisChartsHandler(event({ path: `${url}&level=2&rank=5` })), 404)
  })

  test('unregistered difficulty entries are counted once in both distributions until a matching chart is registered', async () => {
    const pairedMd5 = 'd'.repeat(32)
    const pairedSha256 = 'd'.repeat(64)
    const shaOnly = 'f'.repeat(64)
    const blockedMd5 = 'c'.repeat(32)
    const blockedSha256 = 'c'.repeat(64)
    const registeredMd5 = 'a'.repeat(32)
    await submitScore({ id: 'bob' }, submission({ md5: registeredMd5 }), [], 10)
    // Older imports can contain uppercase MD5 values.
    await db.update(schema.charts).set({ md5: registeredMd5.toUpperCase() })
    await setChartStatus(blockedSha256, 'blocked')
    await db.insert(schema.difficultyTables).values({
      id: 'fixture',
      sourceUrl: 'https://example.invalid/table',
      symbol: 'st',
      name: 'Fixture',
      activeGeneration: 'current',
    })
    const entry = { tableId: 'fixture', generation: 'current', level: '1' }
    await db.insert(schema.difficultyTableEntries).values([
      { ...entry, md5: registeredMd5 },
      { ...entry, md5: pairedMd5, title: 'Paired chart' },
      { ...entry, md5: pairedMd5, sha256: pairedSha256, artist: 'Table artist' },
      { ...entry, sha256: pairedSha256 },
      { ...entry, sha256: shaOnly, title: 'SHA-only chart' },
      { ...entry, level: '2', md5: 'e'.repeat(32), title: 'MD5-only chart' },
      { ...entry, md5: blockedMd5, sha256: blockedSha256 },
      { ...entry, md5: blockedMd5 },
      { ...entry, md5: MD5_B, generation: 'old' },
    ])

    const base = '/api/v1/analysis?player=alice&table=fixture'
    const detail = '/api/v1/analysis/charts?player=alice&table=fixture&rank=0'
    for (const mode of ['lamp', 'score']) {
      const summary = await analysisHandler(event({ path: `${base}&mode=${mode}` }))
      expect(summary.levels).toEqual([
        { level: '1', total: 3, segments: [{ rank: 0, count: 3 }] },
        { level: '2', total: 1, segments: [{ rank: 0, count: 1 }] },
      ])
      const result = await analysisChartsHandler(
        event({ path: `${detail}&level=1&mode=${mode}&limit=2&offset=1` }),
      )
      expect(result.charts).toEqual([
        {
          id: `table:${pairedMd5}`,
          sha256: null,
          title: 'Paired chart',
          artist: 'Table artist',
          subtitle: null,
        },
        {
          id: `table:${shaOnly}`,
          sha256: null,
          title: 'SHA-only chart',
          artist: null,
          subtitle: null,
        },
      ])
      expect(result.pagination).toEqual({ limit: 2, offset: 1, total: 3, has_more: false })
    }

    // The already-synced SHA-256 links the MD5-only row as soon as a chart appears in the IR.
    await submitScore({ id: 'bob' }, submission({ sha256: pairedSha256 }), [], 10)
    const after = await analysisChartsHandler(event({ path: `${detail}&level=1` }))
    expect(after.charts.map((chart: { sha256: string | null }) => chart.sha256)).toEqual([
      CHART_A,
      pairedSha256,
      null,
    ])
    expect(after.pagination.total).toBe(3)
  })

  test('MD5-only table entries respect SHA-256 moderation from other active tables', async () => {
    const md5 = 'd'.repeat(32)
    const otherMd5 = 'e'.repeat(32)
    const blocked = 'd'.repeat(64)
    const publicSha256 = 'c'.repeat(64)
    await setChartStatus(blocked, 'blocked')
    await db.insert(schema.difficultyTables).values(
      ['selected', 'reference'].map((id) => ({
        id,
        sourceUrl: `https://example.invalid/${id}`,
        activeGeneration: 'current',
      })),
    )
    const selected = { tableId: 'selected', generation: 'current' }
    const reference = { tableId: 'reference', generation: 'current', level: '1' }
    await db.insert(schema.difficultyTableEntries).values([
      { ...selected, level: '1', md5, title: 'Blocked row' },
      { ...selected, level: '2', md5: otherMd5, title: 'Visible row' },
      { ...reference, md5, sha256: blocked },
      { ...reference, generation: 'retired', md5: otherMd5, sha256: blocked },
    ])
    for (const mode of ['lamp', 'score']) {
      const query = `player=alice&table=selected&mode=${mode}`
      const report = await analysisHandler(
        event({ path: `/api/v1/analysis?${query}&include=first_pages` }),
      )
      expect(report.levels).toMatchObject([{ level: '2', total: 1 }])
      const list = await analysisChartsHandler(
        event({ path: `/api/v1/analysis/charts?${query}&level=1&rank=0` }),
      )
      expect(list.charts).toEqual([])
    }

    // A different public SHA-256 sharing the MD5 remains visible, before and after IR registration.
    await db.insert(schema.difficultyTableEntries).values({
      ...selected,
      level: '1',
      md5,
      sha256: publicSha256,
      title: 'Public row',
    })
    const load = () =>
      analysisChartsHandler(
        event({
          path: '/api/v1/analysis/charts?player=alice&table=selected&level=1&rank=0',
        }),
      )
    const unresolved = await load()
    expect(unresolved.charts).toMatchObject([{ sha256: null, title: 'Public row' }])
    await db
      .insert(schema.charts)
      .values({ sha256: publicSha256, md5, mode: '7K', title: 'Public chart' })
    expect((await load()).charts).toMatchObject([{ sha256: publicSha256, title: 'Public chart' }])
  })

  test('distribution first pages keep complete segment counts and match the chart listing order', async () => {
    await submitScore({ id: 'alice' }, submission({ clear: 'Hard' }), [], 10)
    await db.insert(schema.difficultyTables).values({
      id: 'fixture',
      sourceUrl: 'https://example.invalid/table',
      symbol: 'st',
      name: 'Fixture',
      activeGeneration: 'current',
    })
    const entry = { tableId: 'fixture', generation: 'current', level: '1' }
    await db.insert(schema.difficultyTableEntries).values({ ...entry, sha256: CHART_A })
    for (let i = 51; i >= 0; i--) {
      await db.insert(schema.difficultyTableEntries).values({
        ...entry,
        md5: i.toString(16).padStart(32, '0'),
        title: `Table chart ${String(i).padStart(2, '0')}`,
      })
    }

    for (const [mode, playedRank] of [
      ['lamp', 5],
      ['score', 9],
    ] as const) {
      const query = `player=alice&table=fixture&mode=${mode}`
      const summary = await analysisHandler(
        event({ path: `/api/v1/analysis?${query}&include=first_pages` }),
      )
      const first = await analysisChartsHandler(
        event({ path: `/api/v1/analysis/charts?${query}&level=1&rank=0` }),
      )
      expect(summary.levels[0]).toMatchObject({
        level: '1',
        total: 53,
        segments: [
          { rank: playedRank, count: 1, first_page: [{ sha256: CHART_A }] },
          { rank: 0, count: 52, first_page: first.charts },
        ],
      })
      expect(first.pagination).toEqual({ limit: 50, offset: 0, total: 52, has_more: true })
      expect(first.charts).toHaveLength(50)
      expect(first.charts[0]).toMatchObject({ title: 'Table chart 00', sha256: null })
      expect(first.charts[49]).toMatchObject({ title: 'Table chart 49', sha256: null })
    }
  })

  test('distribution endpoints return 404 for unknown and inactive tables', async () => {
    await db.insert(schema.difficultyTables).values([
      { id: 'inactive', sourceUrl: 'https://example.invalid/inactive' },
      { id: 'fixture', sourceUrl: 'https://example.invalid/table', activeGeneration: 'current' },
    ])
    const summary = '/api/v1/analysis?player=alice'
    const charts = '/api/v1/analysis/charts?player=alice&level=1&rank=0'
    for (const table of ['unknown', 'inactive']) {
      for (const [handler, path] of [
        [analysisHandler, summary],
        [analysisChartsHandler, charts],
      ] as const) {
        await expect(handler(event({ path: `${path}&table=${table}` }))).rejects.toMatchObject({
          statusCode: 404,
          statusMessage: 'Difficulty table not found',
        })
      }
    }
    expect((await analysisHandler(event({ path: summary }))).table.id).toBe('fixture')
    expect(
      (await analysisChartsHandler(event({ path: `${charts}&table=fixture` }))).charts,
    ).toEqual([])
  })

  test('distribution uses chart digest indexes and looks up history by player and chart', async () => {
    await db.insert(schema.difficultyTables).values({
      id: 'fixture',
      sourceUrl: 'https://example.invalid/table',
      activeGeneration: 'current',
    })
    const execute = spyOn(client, 'execute')
    try {
      await analysisHandler(
        event({ path: '/api/v1/analysis?player=alice&mode=score&include=first_pages' }),
      )
      await analysisChartsHandler(
        event({
          path: '/api/v1/analysis/charts?player=alice&table=fixture&level=1&rank=0&mode=score',
        }),
      )
      const queries = execute.mock.calls.flatMap(([statement]) =>
        typeof statement === 'object' && statement.sql.includes('as "rank_index"')
          ? [statement]
          : [],
      )
      expect(queries).toHaveLength(3)
      for (const { sql, args } of queries) {
        const plan = await client.execute({ sql: `EXPLAIN QUERY PLAN ${sql}`, args })
        const steps = plan.rows.map((row) => String(row.detail))
        expect(steps.filter((step) => /^SCAN charts\b/.test(step))).toEqual([])
        expect(steps.some((step) => step.includes('idx_charts_md5_nocase'))).toBeTrue()
        expect(steps.some((step) => step.includes('sqlite_autoindex_charts_1'))).toBeTrue()
        const historyLookups = steps.filter((step) => step.startsWith('SEARCH scores '))
        expect(historyLookups.length).toBeGreaterThan(0)
        for (const lookup of historyLookups) {
          expect(lookup).toMatch(/player_id=\? AND chart_sha256=\?/)
        }
      }
    } finally {
      execute.mockRestore()
    }
  })

  test('course ranking pages keep ties and the signed-in player outside the page', async () => {
    for (const [i, id] of ['alice', 'bob', 'carol'].entries()) {
      const payload = coursePayload([CHART_A], 'course-page', i === 2 ? 90 : 100)
      payload.result.bp = i
      await submitCourseScore({ id }, payload)
    }
    const hash = computeCourseHash([CHART_A], {})
    const token = (await createAuthTokens('alice')).accessToken
    const getPage = (offset: number) =>
      courseRankingHandler(
        event({
          path: `/api/v1/courses/${hash}/ranking?limit=1&offset=${offset}`,
          params: { hash },
          token,
        }),
      )
    const second = await getPage(1)
    expect(second.ranking.entries).toMatchObject([{ rank: 1, player: { id: 'bob' } }])
    expect(second.ranking.self).toMatchObject({ rank: 1, included_in_entries: false })
    expect(second.ranking.pagination).toEqual({ limit: 1, offset: 1, total: 3, has_more: true })
    const last = await getPage(2)
    expect(last.ranking.entries).toMatchObject([{ rank: 3, player: { id: 'carol' } }])
    expect(last.ranking.pagination).toEqual({ limit: 1, offset: 2, total: 3, has_more: false })
  })

  test.each([99, 100])(
    'player pages with limit=%i sort public activity before paging and stay within D1 limits',
    async (limit) => {
      const ids = Array.from({ length: 102 }, (_, i) => `page-${i}`)
      for (const [i, id] of [...ids, 'page-banned'].entries()) {
        await db
          .insert(schema.users)
          .values({ id, email: `${id}@example.invalid`, passwordHash: 'test' })
        await db.insert(schema.profiles).values({
          id,
          displayName: id,
          updatedAt: new Date(Date.UTC(2026, 0, 1) - i * 1000),
        })
      }
      await db
        .update(schema.profiles)
        .set({ updatedAt: new Date('2026-02-01') })
        .where(eq(schema.profiles.id, 'page-banned'))
      await setUserStatus('page-banned', 'banned')

      const blocked = 'c'.repeat(64)
      const publicCourse = computeCourseHash([CHART_A], {})
      for (const [i, id] of ids.slice(98, 100).entries()) {
        for (const sha256 of [CHART_A, CHART_B, blocked]) {
          expect(
            (await submitScore({ id }, submission({ sha256, key: sha256 }), [], 10)).accepted,
          ).toBeTrue()
        }
        for (const charts of [[CHART_A], [CHART_A, CHART_B], [CHART_A, blocked]]) {
          await submitCourseScore({ id }, coursePayload(charts, computeCourseHash(charts, {})))
        }
        await db
          .update(schema.scores)
          .set({ serverReceivedAt: new Date('2026-01-02') })
          .where(and(eq(schema.scores.playerId, id), eq(schema.scores.chartSha256, CHART_A)))
        await db
          .update(schema.courseScores)
          .set({ serverReceivedAt: new Date(Date.UTC(2026, 0, 3 + i)) })
          .where(
            and(
              eq(schema.courseScores.playerId, id),
              eq(schema.courseScores.courseHash, publicCourse),
            ),
          )
      }
      await setChartStatus(CHART_B, 'hidden')
      await setChartStatus(blocked, 'blocked')

      const page = await playersIndexHandler(
        event({ path: `/api/v1/players?q=page-&limit=${limit}` }),
      )
      const sorted = [ids[99], ids[98], ...ids.slice(0, 98), ...ids.slice(100)]
      expect(page.players.map((player: { id: string }) => player.id)).toEqual([
        ...sorted.slice(0, limit),
      ])
      expect(page.pagination).toEqual({ limit, offset: 0, total: 102, has_more: true })
      for (const [i, id] of ids.slice(98, 100).entries()) {
        expect(page.players.find((player: { id: string }) => player.id === id)).toMatchObject({
          best_score_count: 1,
          best_course_score_count: 1,
          last_score_at: new Date(Date.UTC(2026, 0, 3 + i)).toISOString(),
        })
      }
      expect(page.players.at(-1)).toMatchObject({
        best_score_count: 0,
        best_course_score_count: 0,
        last_score_at: null,
      })

      const tail = await playersIndexHandler(
        event({ path: `/api/v1/players?q=page-&limit=${limit}&offset=${limit}` }),
      )
      expect(tail.players.map((player: { id: string }) => player.id)).toEqual(sorted.slice(limit))
      expect(tail.pagination).toEqual({ limit, offset: limit, total: 102, has_more: false })
      const empty = await playersIndexHandler(
        event({ path: '/api/v1/players?limit=100&q=no-match' }),
      )
      expect(empty).toEqual({
        players: [],
        pagination: { limit: 100, offset: 0, total: 0, has_more: false },
      })
    },
  )

  test('player list uses the latest accepted submission and can sort by profile and best counts', async () => {
    for (const [i, id] of ['bob', 'carol', 'alice'].entries()) {
      await db
        .update(schema.users)
        .set({ createdAt: new Date(1000 + i) })
        .where(eq(schema.users.id, id))
      await db
        .update(schema.profiles)
        .set({ displayName: `sort fixture ${id}` })
        .where(eq(schema.profiles.id, id))
    }
    for (const [id, sha256, key, points, received] of [
      ['alice', CHART_A, 'alice-best', 150, '2026-01-01'],
      ['alice', CHART_A, 'alice-latest', 100, '2026-01-03'],
      ['bob', CHART_A, 'bob-public', 100, '2026-01-02'],
      ['alice', CHART_B, 'alice-other', 100, '2026-01-01'],
    ] as const) {
      const score = await submitScore({ id }, submission({ sha256, key, exScore: points }), [], 10)
      expect(score.accepted).toBe(true)
      await db
        .update(schema.scores)
        .set({ serverReceivedAt: new Date(received) })
        .where(eq(schema.scores.id, score.score_id))
    }
    const rejected = await submitScore(
      { id: 'bob' },
      submission({ key: 'rejected', exScore: 99 }),
      [],
      10,
    )
    await db
      .update(schema.scores)
      .set({ accepted: false })
      .where(eq(schema.scores.id, rejected.score_id))
    await submitCourseScore({ id: 'bob' }, coursePayload([CHART_B], 'bob-course'))
    await db.update(schema.courseScores).set({ serverReceivedAt: new Date('2026-01-01') })
    for (const [query, expected] of [
      ['', ['alice', 'bob', 'carol']],
      ['order=asc', ['bob', 'alice', 'carol']],
      ['sort=display_name', ['alice', 'bob', 'carol']],
      ['sort=display_name&order=desc', ['carol', 'bob', 'alice']],
      ['sort=created_at', ['alice', 'carol', 'bob']],
      ['sort=created_at&order=asc', ['bob', 'carol', 'alice']],
      ['sort=best_score_count', ['alice', 'bob', 'carol']],
      ['sort=best_score_count&order=asc', ['carol', 'bob', 'alice']],
      ['sort=best_course_score_count', ['bob', 'alice', 'carol']],
      ['sort=best_course_score_count&order=asc', ['alice', 'carol', 'bob']],
    ] as const) {
      const page = await playersIndexHandler(
        event({ path: `/api/v1/players?q=sort+fixture&${query}` }),
      )
      expect(page.players.map((player: { id: string }) => player.id)).toEqual([...expected])
      expect(
        page.players.find((player: { id: string }) => player.id === 'alice').last_score_at,
      ).toBe('2026-01-03T00:00:00.000Z')
    }
  })

  test('banned players are excluded before ranking, paging, totals, and clear rate', async () => {
    await submitScore({ id: 'alice' }, submission({ exScore: 300 }), [], 10)
    await submitScore({ id: 'bob' }, submission({ exScore: 200, clear: 'failed' }), [], 10)
    await submitScore({ id: 'carol' }, submission({ exScore: 100 }), [], 10)
    await setUserStatus('alice', 'banned')

    const page = await getRanking(null, CHART_A, { ...rankingQuery(), limit: 1, offset: 0 })
    expect(page.ranking.entries.map((entry) => [entry.player.id, entry.rank])).toEqual([['bob', 1]])
    expect(page.ranking.pagination).toMatchObject({ total: 2, has_more: true })
    expect(page.ranking.clear_rate).toBe(50)
    const second = await getRanking(null, CHART_A, { ...rankingQuery(), limit: 1, offset: 1 })
    expect(second.ranking.entries.map((entry) => [entry.player.id, entry.rank])).toEqual([
      ['carol', 2],
    ])

    const chart = await chartDetailHandler(event({ params: { sha256: CHART_A } }))
    expect(chart.stats.global).toEqual({ play_count: 2, clear_count: 1 })

    const players = await playersIndexHandler(event({ path: '/api/v1/players?limit=2' }))
    expect(players.players.map((player: { id: string }) => player.id)).not.toContain('alice')
    expect(players.pagination.total).toBe(3)
    expect(players.players).toHaveLength(2)
    await expectHttpError(playerDetailHandler(event({ params: { id: 'alice' } })), 404)
    expect(await loadDailyReport({ playerId: 'alice', date: '2026-01-01', mode: 'all' })).toBeNull()
    expect(await rivalTargetExists('alice')).toBeFalse()

    await db.insert(schema.rivalRelationships).values([
      { ownerPlayerId: 'bob', targetPlayerId: 'alice' },
      { ownerPlayerId: 'alice', targetPlayerId: 'bob' },
    ])
    const lists = await loadRivalLists('bob')
    expect(lists.rivals).toHaveLength(0)
    expect(lists.reverse_rivals).toHaveLength(0)
    expect(await loadRivalComparison('bob', 'alice', 50, 0)).toBeNull()

    // 解除するとランキングに戻る (best_scores の再計算は不要)。
    await setUserStatus('alice', 'active')
    const restored = await getRanking(null, CHART_A, rankingQuery())
    expect(restored.ranking.entries.map((entry) => entry.player.id)).toEqual([
      'alice',
      'bob',
      'carol',
    ])
  })

  test('rejected scores stay hidden after an account is restored', async () => {
    await submitScore({ id: 'alice' }, submission({ exScore: 300 }), [], 10)
    await db
      .update(schema.scores)
      .set({ accepted: false })
      .where(eq(schema.scores.playerId, 'alice'))
    await db.delete(schema.bestScores)
    await setUserStatus('alice', 'banned')
    await setUserStatus('alice', 'active')
    const ranking = await getRanking(null, CHART_A, rankingQuery())
    expect(ranking.ranking.entries).toHaveLength(0)
  })

  test('courses with a hidden chart are excluded and restored; banned players leave course rankings', async () => {
    const charts = [CHART_A, CHART_B]
    const hash = computeCourseHash(charts, {})
    await submitCourseScore({ id: 'alice' }, coursePayload(charts, 'course-a', 300))
    await submitCourseScore({ id: 'bob' }, coursePayload(charts, 'course-b', 200))
    await submitCourseScore({ id: 'carol' }, coursePayload(charts, 'course-c', 100))

    await setUserStatus('alice', 'banned')
    const ranking = await courseRankingHandler(
      event({ path: `/api/v1/courses/${hash}/ranking?limit=1`, params: { hash } }),
    )
    expect(ranking.ranking.entries.map((entry) => [entry.player.id, entry.rank])).toEqual([
      ['bob', 1],
    ])
    expect(ranking.ranking.pagination.total).toBe(2)
    const players = await playersIndexHandler(event({ path: '/api/v1/players' }))
    expect(
      players.players.find((p: { id: string }) => p.id === 'bob').best_course_score_count,
    ).toBe(1)

    await setChartStatus(CHART_B, 'hidden')
    await expectHttpError(
      courseRankingHandler(event({ path: `/api/v1/courses/${hash}/ranking`, params: { hash } })),
      404,
    )
    expect((await coursesIndexHandler(event({ path: '/api/v1/courses' }))).courses).toHaveLength(0)
    const hiddenPlayers = await playersIndexHandler(event({ path: '/api/v1/players' }))
    expect(
      hiddenPlayers.players.find((p: { id: string }) => p.id === 'bob').best_course_score_count,
    ).toBe(0)
    await expectModerationError(
      submitCourseScore({ id: 'carol' }, coursePayload(charts, 'course-c')),
      'CHART_HIDDEN',
    )
    expect(await db.select().from(schema.courseScores)).toHaveLength(3)

    await setChartStatus(CHART_B, 'active')
    await setUserStatus('alice', 'active')
    const restored = await courseRankingHandler(
      event({ path: `/api/v1/courses/${hash}/ranking`, params: { hash } }),
    )
    expect(restored.ranking.entries.map((entry) => entry.player.id)).toEqual([
      'alice',
      'bob',
      'carol',
    ])
  })
})

describe('course visibility with several courses', () => {
  const sha = (digit: string) => digit.repeat(64)

  async function seedCourse(charts: string[], players: Array<[string, number]>) {
    for (const [player, exScore] of players) {
      await submitCourseScore(
        { id: player },
        coursePayload(charts, `course-${charts.join('-')}-${player}`, exScore),
      )
    }
    return computeCourseHash(charts, {})
  }

  async function publicCourseHashes() {
    const list = await coursesIndexHandler(event({ path: '/api/v1/courses' }))
    return {
      hashes: list.courses.map((course: { course_hash: string }) => course.course_hash).sort(),
      total: list.pagination.total,
    }
  }

  async function rankingOf(hash: string) {
    const response = await courseRankingHandler(
      event({ path: `/api/v1/courses/${hash}/ranking`, params: { hash } }),
    )
    return {
      entries: response.ranking.entries.map((entry) => [entry.player.id, entry.rank]),
      total: response.ranking.pagination.total,
    }
  }

  function bestCourseCount(players: { players: Array<{ id: string }> }, id: string) {
    return (players.players.find((player) => player.id === id) as
      { best_course_score_count: number } | undefined)!.best_course_score_count
  }

  test('a blocked chart hides only the courses that contain it', async () => {
    const courseA = await seedCourse(
      [sha('1'), sha('2')],
      [
        ['alice', 300],
        ['bob', 200],
      ],
    )
    const courseB = await seedCourse(
      [sha('3'), sha('4')],
      [
        ['alice', 250],
        ['bob', 350],
      ],
    )
    const scoresBefore = await db.select().from(schema.courseScores)
    const bestBefore = await db.select().from(schema.bestCourseScores)

    await setChartStatus(sha('1'), 'blocked')

    expect(await publicCourseHashes()).toEqual({ hashes: [courseB], total: 1 })
    await expectHttpError(
      courseDetailHandler(event({ path: `/api/v1/courses/${courseA}`, params: { hash: courseA } })),
      404,
    )
    const detail = await courseDetailHandler(
      event({ path: `/api/v1/courses/${courseB}`, params: { hash: courseB } }),
    )
    expect(detail.course.course_hash).toBe(courseB)
    expect(detail.stats.play_count).toBe(2)
    expect(await rankingOf(courseB)).toEqual({
      entries: [
        ['bob', 1],
        ['alice', 2],
      ],
      total: 2,
    })
    // コースAの分だけがプレイヤーのベストコース数から外れる。
    const players = await playersIndexHandler(event({ path: '/api/v1/players' }))
    expect(bestCourseCount(players, 'alice')).toBe(1)
    expect(bestCourseCount(players, 'bob')).toBe(1)
    // 保存済みのコーススコアとベストは変更しない。
    expect(await db.select().from(schema.courseScores)).toEqual(scoresBefore)
    expect(await db.select().from(schema.bestCourseScores)).toEqual(bestBefore)

    // 解除すると再計算なしで元に戻る。
    await setChartStatus(sha('1'), 'active')
    expect(await publicCourseHashes()).toEqual({ hashes: [courseA, courseB].sort(), total: 2 })
    expect(await rankingOf(courseA)).toEqual({
      entries: [
        ['alice', 1],
        ['bob', 2],
      ],
      total: 2,
    })
    const restored = await playersIndexHandler(event({ path: '/api/v1/players' }))
    expect(bestCourseCount(restored, 'alice')).toBe(2)
    expect(await db.select().from(schema.bestCourseScores)).toEqual(bestBefore)
  })

  test('courses sharing a hidden chart are hidden while unrelated courses stay public', async () => {
    const courseA = await seedCourse([sha('5'), sha('6')], [['alice', 100]])
    const courseB = await seedCourse([sha('5'), sha('7')], [['alice', 100]])
    const courseC = await seedCourse([sha('8')], [['alice', 100]])

    await setChartStatus(sha('5'), 'hidden')
    expect(await publicCourseHashes()).toEqual({ hashes: [courseC], total: 1 })
    await expectHttpError(
      courseRankingHandler(
        event({ path: `/api/v1/courses/${courseB}/ranking`, params: { hash: courseB } }),
      ),
      404,
    )

    await setChartStatus(sha('5'), 'active')
    expect(await publicCourseHashes()).toEqual({
      hashes: [courseA, courseB, courseC].sort(),
      total: 3,
    })
  })

  test('banned players leave the ranking of a public course without hiding the course', async () => {
    const courseA = await seedCourse([sha('9'), sha('a')], [['alice', 100]])
    const courseB = await seedCourse(
      [sha('b'), sha('c')],
      [
        ['alice', 400],
        ['bob', 300],
        ['carol', 200],
      ],
    )
    await setChartStatus(sha('9'), 'blocked')
    await setUserStatus('alice', 'banned')

    expect(await publicCourseHashes()).toEqual({ hashes: [courseB], total: 1 })
    expect(await rankingOf(courseB)).toEqual({
      entries: [
        ['bob', 1],
        ['carol', 2],
      ],
      total: 2,
    })

    await setUserStatus('alice', 'active')
    await setChartStatus(sha('9'), 'active')
    expect((await rankingOf(courseB)).entries[0]).toEqual(['alice', 1])
    expect(await publicCourseHashes()).toEqual({ hashes: [courseA, courseB].sort(), total: 2 })
  })
})

describe('administrator operations and audit logs', () => {
  test('client version policy requires an admin and records only successful changes', async () => {
    const { accessToken: admin } = await createAuthTokens('admin')
    const { accessToken: regular } = await createAuthTokens('alice')
    const read = (token?: string) => clientVersionGetHandler(event({ token }))
    const update = (token: string | undefined, minimum: unknown, revision: number) =>
      clientVersionPutHandler(
        event({
          method: 'PUT',
          token,
          body: { minimum_version: minimum, expected_revision: revision, updated_by: 'alice' },
        }),
      )

    await expectHttpError(read(), 401)
    await expectHttpError(read(regular), 403)
    await expectHttpError(update(undefined, '0.5.4', 0), 401)
    await expectHttpError(update(regular, '0.5.4', 0), 403)
    expect(await read(admin)).toEqual({
      minimum_version: null,
      revision: 0,
      updated_by: null,
      updated_by_display_name: null,
      updated_at: null,
    })
    await expectHttpError(update(admin, undefined, 0), 400)
    await expectHttpError(update(admin, '0.5.4-rc.1', 0), 400)
    await expectHttpError(update(admin, '0.05.4', 0), 400)
    await expectHttpError(update(admin, '0.5.4', -1), 400)

    const results = await Promise.allSettled([
      update(admin, 'v0.5.4', 0),
      update(admin, 'v0.5.4', 0),
    ])
    expect(results.filter((result) => result.status === 'fulfilled')).toHaveLength(1)
    expect(results.filter((result) => result.status === 'rejected')).toMatchObject([
      { reason: { statusCode: 409 } },
    ])
    const enabled = await read(admin)
    expect(enabled).toMatchObject({
      minimum_version: '0.5.4',
      revision: 1,
      updated_by: 'admin',
      updated_by_display_name: 'ADMIN',
    })
    expect(Number.isFinite(Date.parse(enabled.updated_at))).toBeTrue()
    expect(await update(admin, '0.5.4', 1)).toEqual(enabled)
    await expectHttpError(update(admin, null, 0), 409)
    expect(await update(admin, null, 1)).toMatchObject({
      minimum_version: null,
      revision: 2,
      updated_by: 'admin',
      updated_by_display_name: 'ADMIN',
    })
    await db.update(schema.profiles).set({ displayName: '' }).where(eq(schema.profiles.id, 'admin'))
    expect(await read(admin)).toMatchObject({ updated_by: 'admin', updated_by_display_name: null })
    expect(
      (await db.select().from(schema.irClientVersionPolicies)).map((row) => row.minimumVersion),
    ).toEqual(['0.5.4', null])
  })

  test('the shared submission policy rejects old single and course scores before writing', async () => {
    const { accessToken: admin } = await createAuthTokens('admin')
    const { accessToken: player } = await createAuthTokens('alice')
    const post = async (
      handler: Handler,
      payload: IrScoreSubmission | ReturnType<typeof coursePayload>,
    ) => {
      const request = event({ method: 'POST', body: { ...payload }, token: player })
      const body = await handler(request)
      return { status: request.node.res.statusCode ?? 200, body }
    }
    // Exact body: old Players cannot read statusMessage when Nitro adds `error: true`.
    const rejection = {
      status: 422,
      body: {
        statusCode: 422,
        statusMessage: 'BMZ Player v0.5.4 or later is required for score submission',
        data: { code: 'CLIENT_VERSION_UNSUPPORTED', minimum_version: '0.5.4' },
      },
    }
    const update = (minimum: string | null, revision: number) =>
      clientVersionPutHandler(
        event({
          method: 'PUT',
          token: admin,
          body: { minimum_version: minimum, expected_revision: revision },
        }),
      )

    const single = submission()
    const course = coursePayload([CHART_A], 'version-course')
    await update('0.5.4', 0)
    for (const version of ['0.5.3', '0.5.4-rc.1', '0.5.4-01', '', undefined]) {
      for (const [handler, payload] of [
        [scoresPostHandler, single],
        [courseScoresPostHandler, course],
      ] as const) {
        const request = { ...payload, client: { ...payload.client, version } } as typeof payload
        expect(await post(handler, request)).toEqual(rejection)
      }
    }
    expect(await db.select().from(schema.charts)).toHaveLength(0)
    expect(await db.select().from(schema.scores)).toHaveLength(0)
    expect(await db.select().from(schema.bestScores)).toHaveLength(0)
    expect(await db.select().from(schema.irCourses)).toHaveLength(0)
    expect(await db.select().from(schema.courseScores)).toHaveLength(0)
    expect(await db.select().from(schema.bestCourseScores)).toHaveLength(0)

    single.client.version = 'v0.5.4+build.1'
    single.play_options.source_kind = 'beatoraja'
    expect(await post(scoresPostHandler, single)).toMatchObject({
      status: 200,
      body: { accepted: true },
    })
    expect((await db.select().from(schema.scores))[0]?.sourceKind).toBe('beatoraja')
    const otherClient = submission()
    otherClient.client = { ...otherClient.client, name: 'OtherPlayer', version: 'legacy' }
    expect(await post(scoresPostHandler, otherClient)).toMatchObject({
      status: 200,
      body: { accepted: true },
    })
    course.client.version = '0.5.10'
    const accepted = await post(courseScoresPostHandler, course)
    expect(accepted.status).toBe(200)
    expect(accepted.body.course_score_id).toBeDefined()
    await update(null, 1)
    course.client.version = '0.5.3'
    course.idempotency_key = 'old-course-after-release'
    expect(await post(courseScoresPostHandler, course)).toMatchObject({
      status: 200,
      body: { accepted: true },
    })
    const legacy = submission()
    legacy.client.version = '0.5.3'
    expect(await post(scoresPostHandler, legacy)).toMatchObject({
      status: 200,
      body: { accepted: true },
    })
  })

  test('moderation precedes idempotent retries and the version floor on both score routes', async () => {
    const { accessToken: admin } = await createAuthTokens('admin')
    const { accessToken: player } = await createAuthTokens('alice')
    const post = (handler: Handler, body: Record<string, unknown>) =>
      handler(event({ method: 'POST', body, token: player }))
    const single = submission({ key: 'old-single' })
    const course = coursePayload([CHART_A], 'old-course')
    single.client.version = '0.5.3'
    course.client.version = '0.5.3'
    const originalSingle = await post(scoresPostHandler, { ...single })
    const originalCourse = await post(courseScoresPostHandler, course)
    await clientVersionPutHandler(
      event({
        method: 'PUT',
        token: admin,
        body: { minimum_version: '0.5.4', expected_revision: 0 },
      }),
    )

    const evidence = { client_signature: 'obsolete' }
    expect(await post(scoresPostHandler, { ...single, evidence })).toMatchObject({
      accepted: true,
      score_id: originalSingle.score_id,
    })
    await db.delete(schema.bestCourseScores)
    expect(await post(courseScoresPostHandler, { ...course, evidence })).toMatchObject({
      accepted: true,
      course_score_id: originalCourse.course_score_id,
      best_updated: true,
    })
    expect(await db.select().from(schema.scores)).toHaveLength(1)
    expect(await db.select().from(schema.courseScores)).toHaveLength(1)
    await expectHttpError(
      post(scoresPostHandler, { ...single, result: { ...single.result, max_combo: 99 } }),
      409,
    )
    await expectHttpError(
      post(courseScoresPostHandler, { ...course, result: { ...course.result, bp: 6 } }),
      409,
    )

    const requests = [
      [scoresPostHandler, { ...single }],
      [courseScoresPostHandler, course],
    ] as const
    await setChartStatus(CHART_A, 'blocked')
    for (const [handler, body] of requests) {
      await expectHttpError(post(handler, body), 403, 'CHART_BLOCKED')
      await expectHttpError(
        post(handler, { ...body, idempotency_key: 'blocked-new' }),
        403,
        'CHART_BLOCKED',
      )
    }
    await setUserStatus('alice', 'submit_suspended')
    for (const [handler, body] of requests) {
      await expectHttpError(post(handler, body), 403, 'ACCOUNT_SUSPENDED')
      await expectHttpError(
        post(handler, { ...body, idempotency_key: 'suspended-new' }),
        403,
        'ACCOUNT_SUSPENDED',
      )
    }
  })

  test('charts of a user can be listed, narrowed to sole uploads, and blocked together', async () => {
    const admin = await createAuthTokens('admin')
    const regular = await createAuthTokens('alice')
    const CHART_C = 'c'.repeat(64)
    await submitScore({ id: 'alice' }, submission(), [], 10)
    await submitScore({ id: 'alice' }, submission({ sha256: CHART_B, key: 'b1' }), [], 10)
    await submitScore(
      { id: 'alice' },
      submission({ sha256: CHART_B, key: 'b2', exScore: 300 }),
      [],
      10,
    )
    await submitScore({ id: 'alice' }, submission({ sha256: CHART_C, key: 'c1' }), [], 10)
    await submitScore({ id: 'bob' }, submission({ key: 'bob-a' }), [], 10)

    const list = (params: Record<string, string>, query = '') =>
      userChartsHandler(event({ params, path: `/charts${query}`, token: admin.accessToken }))
    const all = await list({ id: 'alice' })
    expect(all.pagination.total).toBe(3)
    expect(new Set(all.charts.map((c: { sha256: string }) => c.sha256))).toEqual(
      new Set([CHART_A, CHART_B, CHART_C]),
    )
    expect(all.charts.find((c: { sha256: string }) => c.sha256 === CHART_B)).toMatchObject({
      user_score_count: 2,
      player_count: 1,
      status: 'active',
      revision: 0,
    })
    expect(all.charts.find((c: { sha256: string }) => c.sha256 === CHART_A)).toMatchObject({
      user_score_count: 1,
      player_count: 2,
    })

    // 他のユーザーもスコアを送った譜面（CHART_A）は除く。
    const sole = await list({ id: 'alice' }, '?sole=1')
    expect(sole.pagination.total).toBe(2)
    expect(sole.charts.map((c: { sha256: string }) => c.sha256).sort()).toEqual([CHART_B, CHART_C])

    // 一覧の revision で、譜面タブと同じ一括操作 API に送れる。
    const result = await chartStatusHandler(
      event({
        method: 'POST',
        body: {
          items: sole.charts.map((c: { sha256: string; revision: number }) => ({
            sha256: c.sha256,
            expected_revision: c.revision,
          })),
          status: 'blocked',
          reason: 'illegal uploads',
        },
        token: admin.accessToken,
      }),
    )
    expect(result.results.map((r: { result: string }) => r.result)).toEqual(['changed', 'changed'])
    const after = await list({ id: 'alice' }, '?sole=1')
    expect(
      after.charts.every(
        (c: { status: string; revision: number }) => c.status === 'blocked' && c.revision === 1,
      ),
    ).toBeTrue()
    expect((await list({ id: 'bob' })).charts.map((c: { status: string }) => c.status)).toEqual([
      'active',
    ])

    await expectHttpError(
      userChartsHandler(event({ params: { id: 'alice' }, token: regular.accessToken })),
      403,
    )
  })

  test('ban, restore, chart block, and bulk changes are audited atomically', async () => {
    const admin = await createAuthTokens('admin')
    const bobSession = await createAuthTokens('bob')
    const banned = await userStatusHandler(
      event({
        method: 'POST',
        params: { id: 'bob' },
        body: { status: 'banned', reason: 'cheating', expected_revision: 0 },
        token: admin.accessToken,
      }),
    )
    expect(banned).toMatchObject({ result: 'changed', status: 'banned', revision: 1 })
    expect(
      (await db.select().from(schema.sessions).where(eq(schema.sessions.userId, 'bob'))).every(
        (session) => session.revokedReason === 'admin',
      ),
    ).toBeTrue()
    expect(
      await requireIrUser(event({ token: bobSession.accessToken })).catch((e) => e.statusCode),
    ).toBe(401)

    // 同じ状態への再変更は unchanged でログを増やさない。
    const repeated = await changeUserModeration({
      actorId: 'admin',
      adminUserIds: ADMIN_IDS,
      userId: 'bob',
      status: 'banned',
      reason: 'again',
      expectedRevision: 1,
    })
    expect(repeated.result).toBe('unchanged')

    const restored = await userStatusHandler(
      event({
        method: 'POST',
        params: { id: 'bob' },
        body: { status: 'active', reason: 'appeal accepted', expected_revision: 1 },
        token: admin.accessToken,
      }),
    )
    expect(restored).toMatchObject({ result: 'changed', status: 'active', revision: 2 })

    await submitScore({ id: 'alice' }, submission(), [], 10)
    await submitScore({ id: 'alice' }, submission({ sha256: CHART_B }), [], 10)
    const bulk = await chartStatusHandler(
      event({
        method: 'POST',
        body: {
          items: [
            { sha256: CHART_A, expected_revision: 0 },
            { sha256: CHART_B, expected_revision: 0 },
          ],
          status: 'blocked',
          reason: 'confirmed infringement',
          note: 'ticket #1',
        },
        token: admin.accessToken,
      }),
    )
    expect(bulk.summary).toEqual({ changed: 2, unchanged: 0, conflict: 0 })
    // 再試行は安全 (unchanged)。古い revision の譜面は conflict として個別に返す。
    const retry = await changeChartModeration({
      actorId: 'admin',
      items: [
        { sha256: CHART_A, expectedRevision: 1 },
        { sha256: CHART_B, expectedRevision: 0 },
      ],
      status: 'blocked',
      reason: 'retry',
    })
    expect(retry.map((item) => item.result)).toEqual(['unchanged', 'conflict'])

    const logs = await auditLogsHandler(
      event({ path: '/api/v1/admin/moderation/audit-logs', token: admin.accessToken }),
    )
    const relevant = logs.logs.filter((log) => ['bob', CHART_A, CHART_B].includes(log.target_id))
    expect(
      relevant.slice(0, 4).map((log) => [log.action, log.previous_status, log.new_status]),
    ).toEqual(
      expect.arrayContaining([
        ['chart_block', 'active', 'blocked'],
        ['chart_block', 'active', 'blocked'],
        ['user_restore', 'banned', 'active'],
        ['user_ban', 'active', 'banned'],
      ]),
    )
    const chartLog = relevant.find((log) => log.target_id === CHART_A)
    expect(chartLog.actor).toEqual({ id: 'admin', display_name: 'ADMIN' })
    expect(chartLog.metadata).toMatchObject({ note: 'ticket #1', batch_size: 2 })
    expect(JSON.stringify(logs)).not.toContain('@example.invalid')

    const filtered = await listAuditLogs({
      targetType: 'user',
      targetId: 'bob',
      limit: 10,
      offset: 0,
    })
    // 同じミリ秒のログは UUID 順になるため、各操作のレスポンスと照合する。
    expect(filtered.logs).toHaveLength(2)
    expect(filtered.logs).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          id: banned.audit_log_id,
          action: 'user_ban',
          metadata: expect.objectContaining({ revision: 1 }),
        }),
        expect.objectContaining({
          id: restored.audit_log_id,
          action: 'user_restore',
          metadata: expect.objectContaining({ revision: 2 }),
        }),
      ]),
    )
    const byActor = await listAuditLogs({ actorId: 'nobody', limit: 10, offset: 0 })
    expect(byActor.logs).toHaveLength(0)
  })

  test('invalid input is rejected without changes', async () => {
    const admin = await createAuthTokens('admin')
    const invalidBodies = [
      { status: 'deleted', reason: 'x', expected_revision: 0 },
      { status: 'banned', reason: '   ', expected_revision: 0 },
      { status: 'banned', reason: 'x'.repeat(1001), expected_revision: 0 },
      { status: 'banned', reason: 'x', expected_revision: -1 },
      { status: 'banned', reason: 'x' },
    ]
    for (const body of invalidBodies) {
      await expectHttpError(
        userStatusHandler(
          event({ method: 'POST', params: { id: 'bob' }, body, token: admin.accessToken }),
        ),
        400,
      )
    }
    await expectHttpError(
      userStatusHandler(
        event({
          method: 'POST',
          params: { id: 'missing' },
          body: { status: 'banned', reason: 'x', expected_revision: 0 },
          token: admin.accessToken,
        }),
      ),
      404,
    )
    const invalidCharts = [
      { items: [], status: 'blocked', reason: 'x' },
      { items: [{ sha256: 'xyz', expected_revision: 0 }], status: 'blocked', reason: 'x' },
      {
        items: [
          { sha256: CHART_A, expected_revision: 0 },
          { sha256: CHART_A, expected_revision: 0 },
        ],
        status: 'blocked',
        reason: 'x',
      },
      {
        items: Array.from({ length: 51 }, (_, i) => ({
          sha256: i.toString(16).padStart(64, '0'),
          expected_revision: 0,
        })),
        status: 'blocked',
        reason: 'x',
      },
      { items: [{ sha256: CHART_A, expected_revision: 0 }], status: 'removed', reason: 'x' },
    ]
    for (const body of invalidCharts) {
      await expectHttpError(
        chartStatusHandler(event({ method: 'POST', body, token: admin.accessToken })),
        400,
      )
    }
    expect(await db.select().from(schema.userModeration)).toHaveLength(0)
    expect(await db.select().from(schema.chartModeration)).toHaveLength(0)
  })

  test('stale revisions conflict instead of overwriting newer decisions', async () => {
    const admin = await createAuthTokens('admin')
    await setUserStatus('bob', 'submit_suspended')
    await expectHttpError(
      userStatusHandler(
        event({
          method: 'POST',
          params: { id: 'bob' },
          body: { status: 'active', reason: 'stale screen', expected_revision: 0 },
          token: admin.accessToken,
        }),
      ),
      409,
    )
    // 同時に送られた2つの変更のうち、1つだけが適用されログも1件だけ残る。
    const before = (await listAuditLogs({ targetId: 'carol', limit: 100, offset: 0 })).pagination
      .total
    const results = await Promise.all(
      (['banned', 'submit_suspended'] as const).map((status) =>
        changeUserModeration({
          actorId: 'admin',
          adminUserIds: ADMIN_IDS,
          userId: 'carol',
          status,
          reason: 'race',
          expectedRevision: 0,
        }),
      ),
    )
    expect(results.map((result) => result.result).sort()).toEqual(['changed', 'conflict'])
    const after = await listAuditLogs({ targetId: 'carol', limit: 100, offset: 0 })
    expect(after.pagination.total).toBe(before + 1)
    const winner = results.find((result) => result.result === 'changed')!
    expect(after.logs[0]!.new_status).toBe(winner.status)
  })

  test('a failed audit write rolls back the status change and session revocation', async () => {
    await createAuthTokens('carol')
    await client.execute(
      `CREATE TRIGGER fail_audit BEFORE INSERT ON moderation_audit_logs BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END`,
    )
    try {
      await expect(
        changeUserModeration({
          actorId: 'admin',
          adminUserIds: ADMIN_IDS,
          userId: 'carol',
          status: 'banned',
          reason: 'x',
          expectedRevision: 0,
        }),
      ).rejects.toThrow()
    } finally {
      await client.execute('DROP TRIGGER fail_audit')
    }
    expect(await db.select().from(schema.userModeration)).toHaveLength(0)
    const sessions = await db
      .select()
      .from(schema.sessions)
      .where(eq(schema.sessions.userId, 'carol'))
    expect(sessions.every((session) => session.revokedAt === null)).toBeTrue()
  })

  test('audit logs cannot be modified or deleted', async () => {
    await setChartStatus(CHART_A, 'under_review')
    await expect(client.execute('DELETE FROM moderation_audit_logs')).rejects.toThrow('append-only')
    await expect(client.execute("UPDATE moderation_audit_logs SET reason = 'x'")).rejects.toThrow(
      'append-only',
    )
  })

  test('search finds users and charts by every supported key without auto-expanding MD5', async () => {
    await submitScore({ id: 'alice' }, submission({ md5: MD5_B }), [], 10)
    await submitScore({ id: 'bob' }, submission({ sha256: CHART_B, md5: MD5_B }), [], 10)
    expect((await searchUsers({ search: 'ALIC', limit: 10, offset: 0 })).users[0]!.id).toBe('alice')
    expect((await searchUsers({ search: 'bob@example', limit: 10, offset: 0 })).users[0]!.id).toBe(
      'bob',
    )
    expect((await searchUsers({ search: 'carol', limit: 10, offset: 0 })).users[0]!.email).toBe(
      'carol@example.invalid',
    )

    const byMd5 = await searchCharts({ search: MD5_B, field: 'md5', limit: 10, offset: 0 })
    expect(byMd5.charts.map((chart) => chart.sha256).sort()).toEqual([CHART_A, CHART_B])
    const byTitle = await searchCharts({ search: 'Blocked', field: 'title', limit: 10, offset: 0 })
    expect(
      byTitle.charts.map((chart) => [chart.sha256, chart.player_count, chart.score_count]),
    ).toEqual([[CHART_B, 1, 1]])
    // 1件だけブロックしても同じ MD5 の別 SHA-256 は変わらない。
    await setChartStatus(CHART_B, 'blocked')
    const blocked = await searchCharts({
      search: '',
      field: 'any',
      status: 'blocked',
      limit: 10,
      offset: 0,
    })
    expect(blocked.charts.map((chart) => chart.sha256)).toEqual([CHART_B])
    const active = await searchCharts({
      search: MD5_B,
      field: 'md5',
      status: 'active',
      limit: 10,
      offset: 0,
    })
    expect(active.charts.map((chart) => chart.sha256)).toEqual([CHART_A])
    const unregistered = await searchCharts({
      search: 'd'.repeat(64),
      field: 'sha256',
      limit: 10,
      offset: 0,
    })
    expect(unregistered.charts).toMatchObject([
      { sha256: 'd'.repeat(64), registered: false, revision: 0 },
    ])
  })
})
