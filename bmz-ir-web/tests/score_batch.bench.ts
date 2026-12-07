/**
 * スコア送信の負荷比較（単発 API を N 回 / バッチ API を ceil(N / 50) 回）。
 *
 * 隔離した in-memory SQLite（libsql）に migration を当て、実際の route・認証以外の処理・rate limit を
 * 動かす。本番や共有環境には送らない。D1 の呼び出し回数は libsql client の `execute`（1文）と
 * `batch`（複数文を1回）を数えた値で、D1 の `prepare().run()` / `batch()` と1対1に対応する。
 * 時間・CPU はこのマシンの Bun での値で、Workers 上の値ではない。
 *
 *   bun test ./bmz-ir-web/tests/score_batch.bench.ts
 *
 * 件数は `BMZ_IR_BENCH_SIZES=100,1000` のように変えられる（既定 100,1000,10000）。
 * `BMZ_IR_BENCH_MODES=batch` で片方だけを測れる（CPU プロファイル用）。
 */
import { afterAll, mock, setSystemTime, test } from 'bun:test'
import { createClient, type InStatement } from '@libsql/client'
import { createHash, generateKeyPairSync, sign } from 'node:crypto'
import { readdir, readFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { drizzle } from 'drizzle-orm/libsql'
import { createApp, createRouter, defineEventHandler, getHeader, toNodeListener } from 'h3'
import requestBodyMiddleware from '../server/middleware/00.request-body'
import * as schema from '../server/db/schema'
import type { IrScoreSubmission } from '../shared/types/ir'

const client = createClient({ url: 'file::memory:' })
const db = drizzle(client, { schema })
let authCalls = 0
mock.module('hub:db', () => ({ db, schema }))
mock.module('../server/utils/auth', () => ({
  requireIrUser: async (event: Parameters<typeof getHeader>[0]) => {
    authCalls += 1
    return { id: getHeader(event, 'x-test-user') ?? 'player' }
  },
}))
Object.assign(globalThis, { defineEventHandler })
const { default: batchHandler } = await import('../server/api/v1/scores/batch.post')
const { default: scoreHandler } = await import('../server/api/v1/scores.post')
const { canonicalSubmissionJson, verifySignedEvidence } =
  await import('../server/services/ir/verification')

const migrations = new URL('../../server/db/migrations/sqlite/', import.meta.url)
for (const name of (await readdir(migrations)).filter((name) => name.endsWith('.sql')).sort()) {
  await client.executeMultiple(await readFile(new URL(name, migrations), 'utf8'))
}
await db
  .insert(schema.users)
  .values({ id: 'player', email: 'bench@example.invalid', passwordHash: '' })
await db.insert(schema.profiles).values({ id: 'player' })
const keys = generateKeyPairSync('ed25519')
const publicKeyHex = keys.publicKey
  .export({ format: 'der', type: 'spki' })
  .subarray(-32)
  .toString('hex')

// D1 の呼び出しに当たる client の呼び出しと、その中の SQL 文を数える。
const calls = { execute: 0, batch: 0, statements: 0, rateLimitStatements: 0, dbWallMs: 0 }
async function timed<T>(promise: Promise<T>): Promise<T> {
  const started = performance.now()
  try {
    return await promise
  } finally {
    calls.dbWallMs += performance.now() - started
  }
}
function countStatement(statement: InStatement) {
  calls.statements += 1
  const sql = typeof statement === 'string' ? statement : statement.sql
  if (sql.includes('auth_rate_limits')) {
    calls.rateLimitStatements += 1
  }
}
const execute = client.execute.bind(client)
const batch = client.batch.bind(client)
Object.assign(client, {
  execute: (statement: InStatement) => {
    calls.execute += 1
    countStatement(statement)
    return timed(execute(statement))
  },
  batch: (statements: InStatement[], mode?: Parameters<typeof batch>[1]) => {
    calls.batch += 1
    statements.forEach(countStatement)
    return timed(batch(statements, mode))
  },
})

// 各要求のサーバー側の時間と CPU（同じプロセスの client 側の処理は含めない）。
// `jsMs` は要求の処理時間から DB 呼び出しを待った時間を引いたもの（Worker の CPU 時間の目安）。
type Sample = { wallMs: number; cpuMs: number; jsMs: number }
let samples: Sample[] = []
function measured(handler: (event: never) => Promise<unknown>) {
  return defineEventHandler(async (event) => {
    const cpu = process.cpuUsage()
    const started = performance.now()
    const dbBefore = calls.dbWallMs
    try {
      return await handler(event as never)
    } finally {
      const used = process.cpuUsage(cpu)
      const wallMs = performance.now() - started
      samples.push({
        wallMs,
        cpuMs: (used.user + used.system) / 1000,
        jsMs: wallMs - (calls.dbWallMs - dbBefore),
      })
    }
  })
}
const router = createRouter()
  .post('/api/v1/scores/batch', measured(batchHandler as never))
  .post('/api/v1/scores', measured(scoreHandler as never))
const server = createServer(toNodeListener(createApp().use(requestBodyMiddleware).use(router)))
await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
const { port } = server.address() as { port: number }
afterAll(async () => {
  setSystemTime()
  await new Promise((resolve) => server.close(resolve))
  client.close()
})

function submission(index: number, chart: string): IrScoreSubmission {
  const counts = { pgreat: 0, great: 0, good: 0, bad: 0, poor: 0, empty_poor: 0 }
  const ex = 100 + (index % 97)
  const payload: IrScoreSubmission = {
    client: { name: 'bmz', version: '0.5.5', platform: 'windows' },
    chart: {
      sha256: chart,
      title: `bench chart ${chart.slice(0, 8)}`,
      artist: 'bench',
      mode: '7K',
      level: 12,
      notes: { total: 1000, ln: 0, cn: 0, hcn: 0, mine: 0 },
    },
    rule: {
      play_mode: 'single',
      key_mode: '7K',
      gauge: 'Normal',
      ln_policy: 'ForceLn',
      effective_ln_mode: 'ln',
      rule_mode: 'Beatoraja',
      judge_algorithm: 'bmz_v1',
      scoring: 'bms_ex_score_v1',
    },
    result: {
      clear: index % 3 === 0 ? 'Hard' : 'Normal',
      played_at: 1_700_000_000 + index,
      judges: { fast: { ...counts, pgreat: Math.floor(ex / 2), great: ex % 2 }, slow: counts },
      ex_score: ex,
      max_combo: 500 + (index % 50),
      notes: 1000,
      min_bp: index % 40,
      min_cb: index % 20,
    },
    play_options: { device_type: 'keyboard', submission_source: 'local_backfill' },
    idempotency_key: `bench-${index}`,
  }
  const hash = createHash('sha256').update(canonicalSubmissionJson(payload)).digest()
  payload.evidence = {
    schema: 'bmz-score-evidence-v1',
    public_key_id: 'bench-key',
    canonical_hash: hash.toString('hex'),
    client_signature: sign(null, hash, keys.privateKey).toString('base64url'),
  }
  return payload
}

function chartFor(index: number, distribution: Distribution) {
  // 同じ譜面が多い: 20 譜面に集中。譜面が多い: 全スコアが別の譜面。
  const chart = distribution === 'same-chart' ? index % 20 : index
  return createHash('sha256').update(`chart-${chart}`).digest('hex')
}

type Distribution = 'same-chart' | 'many-charts'
type Mode = 'single' | 'batch'

async function resetDatabase() {
  await db.delete(schema.bestScores)
  await db.delete(schema.scores)
  await db.delete(schema.charts)
  await db.delete(schema.authRateLimits)
  await db.delete(schema.deviceKeys)
  await db.insert(schema.deviceKeys).values({
    id: 'bench-key',
    playerId: 'player',
    publicKey: publicKeyHex,
  })
}

function percentile(values: number[], ratio: number) {
  const sorted = [...values].sort((a, b) => a - b)
  return sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * ratio))] ?? 0
}

async function run(size: number, distribution: Distribution, mode: Mode) {
  await resetDatabase()
  const payloads = Array.from({ length: size }, (_, index) =>
    submission(index, chartFor(index, distribution)),
  )
  // クライアントの送信間隔を模擬した時計（単発: 200 ms / 件、バッチ: 160 ms / 件）。
  let clock = Date.UTC(2026, 11, 8)
  setSystemTime(new Date(clock))
  samples = []
  authCalls = 0
  Object.assign(calls, { execute: 0, batch: 0, statements: 0, rateLimitStatements: 0, dbWallMs: 0 })
  let requests = 0
  let bytes = 0
  let failures = 0
  const heapBefore = process.memoryUsage().heapUsed
  let heapPeak = heapBefore
  const requestSize = mode === 'batch' ? 50 : 1
  for (let start = 0; start < payloads.length; start += requestSize) {
    const items = payloads.slice(start, start + requestSize)
    const body = mode === 'batch' ? JSON.stringify({ scores: items }) : JSON.stringify(items[0])
    bytes += Buffer.byteLength(body)
    requests += 1
    const response = await fetch(
      `http://127.0.0.1:${port}${mode === 'batch' ? '/api/v1/scores/batch' : '/api/v1/scores'}`,
      { method: 'POST', body, headers: { 'content-type': 'application/json' } },
    )
    const result = (await response.json()) as { results?: { status: string }[] }
    if (!response.ok) {
      failures += items.length
    } else if (result.results) {
      failures += result.results.filter(
        (item) => item.status !== 'created' && item.status !== 'existing',
      ).length
    }
    heapPeak = Math.max(heapPeak, process.memoryUsage().heapUsed)
    clock += (mode === 'batch' ? 160 : 200) * items.length
    setSystemTime(new Date(clock))
  }
  const stored = await client.execute('SELECT COUNT(*) AS count FROM scores')
  const wall = samples.map((sample) => sample.wallMs)
  const cpu = samples.map((sample) => sample.cpuMs)
  const js = samples.map((sample) => sample.jsMs)
  return {
    size,
    distribution,
    mode,
    requests,
    stored: Number(stored.rows[0]?.count ?? 0),
    failures,
    authCalls,
    d1Calls: calls.execute + calls.batch,
    executeCalls: calls.execute,
    batchCalls: calls.batch,
    sqlStatements: calls.statements,
    rateLimitStatements: calls.rateLimitStatements,
    requestBytes: bytes,
    serverWallMs: Math.round(wall.reduce((a, b) => a + b, 0)),
    serverCpuMs: Math.round(cpu.reduce((a, b) => a + b, 0)),
    dbWaitMs: Math.round(calls.dbWallMs),
    serverJsMs: Math.round(js.reduce((a, b) => a + b, 0)),
    perRequestWallMs: {
      p50: Number(percentile(wall, 0.5).toFixed(2)),
      p95: Number(percentile(wall, 0.95).toFixed(2)),
      max: Number(Math.max(...wall).toFixed(2)),
    },
    perRequestJsMs: {
      p50: Number(percentile(js, 0.5).toFixed(2)),
      p95: Number(percentile(js, 0.95).toFixed(2)),
      max: Number(Math.max(...js).toFixed(2)),
    },
    perRequestCpuMs: {
      p50: Number(percentile(cpu, 0.5).toFixed(2)),
      max: Number(Math.max(...cpu).toFixed(2)),
    },
    heapGrowthMiB: Number(((heapPeak - heapBefore) / 1024 / 1024).toFixed(1)),
  }
}

const sizes = (process.env.BMZ_IR_BENCH_SIZES ?? '100,1000,10000')
  .split(',')
  .map((value) => Number(value.trim()))
  .filter((value) => Number.isInteger(value) && value > 0)

const modes = (process.env.BMZ_IR_BENCH_MODES ?? 'single,batch')
  .split(',')
  .map((value) => value.trim())
  .filter((value): value is Mode => value === 'single' || value === 'batch')

test(
  'score submission load: single API vs batch API',
  async () => {
    const rows = []
    for (const size of sizes) {
      for (const distribution of ['same-chart', 'many-charts'] as const) {
        for (const mode of modes) {
          const row = await run(size, distribution, mode)
          rows.push(row)
          console.log(JSON.stringify(row))
        }
      }
    }

    // 50件分の署名検証（canonical JSON・SHA-256・Ed25519）だけの CPU 時間。
    const signedPayloads = Array.from({ length: 50 }, (_, index) =>
      submission(index, chartFor(index, 'many-charts')),
    )
    const rounds = 20
    const cpu = process.cpuUsage()
    for (let round = 0; round < rounds; round += 1) {
      for (const payload of signedPayloads) {
        verifySignedEvidence(payload, publicKeyHex)
      }
    }
    const used = process.cpuUsage(cpu)
    console.log(
      JSON.stringify({
        verify50CpuMs: Number(((used.user + used.system) / 1000 / rounds).toFixed(2)),
      }),
    )
  },
  { timeout: 30 * 60 * 1000 },
)
