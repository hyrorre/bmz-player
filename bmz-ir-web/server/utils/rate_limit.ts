import { createHash } from 'node:crypto'
import { lt, sql } from 'drizzle-orm'
import { createError, setHeader, type H3Event } from 'h3'
import { db, schema } from 'hub:db'
import { rateLimitClientIp } from './client_ip'

export type RateLimitAction = (typeof schema.authRateLimits.$inferInsert)['action']
export type RateLimitScope = 'email' | 'ip' | 'user'

export const RATE_LIMIT_WINDOW_MS = 15 * 60 * 1000
export const SCORE_SUBMIT_RATE_LIMIT = { user: 6000, ip: 12000 } as const
/**
 * バッチ送信の短時間 burst 上限（user 単位、1分あたりのスコア件数）。
 *
 * 15分の予算は単発 API と共有し、こちらはバッチ API だけで数える。BMZ Player は
 * 1件あたり 160 ms 以上の間隔（1分あたり最大 375 件）で送るため、正規の一括送信は届かない。
 */
export const SCORE_SUBMIT_BURST_LIMIT = { user: 1000, windowMs: 60 * 1000 } as const
export const SCORE_CLEANUP_RATE_LIMIT = { user: 6000, ip: 12000 } as const
export const REPLAY_UPLOAD_RATE_LIMIT = { user: 900, ip: 1800 } as const
export const DEVICE_KEY_CREATE_RATE_LIMIT = { user: 30, ip: 120 } as const

/**
 * 認証済み API 向けのレート制限。user id と IP の両方で数える。
 *
 * ウィンドウはオフライン分をまとめて sync する正規クライアントの
 * バースト (数十〜百件程度) を許容しつつ、書き込み spam を抑える値にする。
 */
export async function checkUserRateLimit(
  event: H3Event,
  action: RateLimitAction,
  userId: string,
  limits: { user: number; ip: number },
  now = Date.now(),
) {
  const ip = rateLimitClientIp(event)
  await Promise.all([
    incrementRateLimit(action, 'user', userId, limits.user, now, 'Too many requests', event),
    incrementRateLimit(action, 'ip', ip, limits.ip, now, 'Too many requests', event),
  ])
  await pruneExpiredRateLimits(now)
}

/** 認証前のエンドポイント (refresh 等) 向けの IP のみのレート制限。 */
export async function checkIpRateLimit(
  event: H3Event,
  action: RateLimitAction,
  limit: number,
  now = Date.now(),
) {
  const ip = rateLimitClientIp(event)
  await incrementRateLimit(action, 'ip', ip, limit, now, 'Too many requests', event)
  await pruneExpiredRateLimits(now)
}

/**
 * スコア送信の予算をリクエスト数ではなくスコア件数で消費する。
 *
 * 単発 API は 1、バッチ API は配列の要素数（不正・重複の要素も含む）を渡す。
 * user / IP（バッチ時は burst も）のカウンター更新を1回の D1 batch にまとめ、
 * どれかが上限を超えたら保存の前に 429 + Retry-After を返す。
 * 期限切れカウンターの削除は、その user の15分ウィンドウで最初の送信のときだけ行う。
 */
export async function consumeScoreSubmitRateLimit(
  event: H3Event,
  userId: string,
  count: number,
  options: { burst?: boolean } = {},
  nowMs = Date.now(),
) {
  const now = new Date(nowMs)
  const windowStart = rateLimitWindowStart(nowMs)
  const ip = rateLimitClientIp(event)
  const counters: {
    values: Parameters<typeof rateLimitUpsertQuery>[1]
    limit: number
    windowMs: number
  }[] = [
    {
      values: {
        action: 'score_submit',
        scope: 'user',
        scopeHash: hashScope(userId),
        windowStart,
        now,
      },
      limit: SCORE_SUBMIT_RATE_LIMIT.user,
      windowMs: RATE_LIMIT_WINDOW_MS,
    },
    {
      values: { action: 'score_submit', scope: 'ip', scopeHash: hashScope(ip), windowStart, now },
      limit: SCORE_SUBMIT_RATE_LIMIT.ip,
      windowMs: RATE_LIMIT_WINDOW_MS,
    },
  ]
  if (options.burst) {
    counters.push({
      values: {
        action: 'score_submit_burst',
        scope: 'user',
        scopeHash: hashScope(userId),
        windowStart: rateLimitWindowStart(nowMs, SCORE_SUBMIT_BURST_LIMIT.windowMs),
        now,
      },
      limit: SCORE_SUBMIT_BURST_LIMIT.user,
      windowMs: SCORE_SUBMIT_BURST_LIMIT.windowMs,
    })
  }
  const [first, ...rest] = counters.map((counter) =>
    rateLimitUpsertQuery(db, counter.values, count),
  )
  const rows = await db.batch([first!, ...rest])
  const attempts = rows.map((row) => row[0]?.attempts ?? Number.POSITIVE_INFINITY)

  if (attempts[0] === count) {
    await pruneExpiredRateLimits(nowMs)
  }
  const retryAfter = counters.reduce(
    (latest, counter, index) =>
      attempts[index]! > counter.limit
        ? Math.max(
            latest,
            retryAfterFromWindowStart(counter.values.windowStart, nowMs, counter.windowMs),
          )
        : latest,
    0,
  )
  if (retryAfter > 0) {
    setHeader(event, 'Retry-After', retryAfter)
    throw createError({ statusCode: 429, statusMessage: 'Too many requests' })
  }
}

export async function incrementRateLimit(
  action: RateLimitAction,
  scope: RateLimitScope,
  scopeValue: string,
  limit: number,
  nowMs: number,
  statusMessage = 'Too many requests',
  event?: H3Event,
) {
  const scopeHash = hashScope(scopeValue)
  const windowStart = rateLimitWindowStart(nowMs)
  const now = new Date(nowMs)

  const attempts = await incrementRateLimitAttempt(db, {
    action,
    scope,
    scopeHash,
    windowStart,
    now,
  })
  if (attempts > limit) {
    if (event) {
      const retryAfterSeconds = retryAfterFromWindowStart(windowStart, nowMs)
      setHeader(event, 'Retry-After', retryAfterSeconds)
    }
    throw createError({ statusCode: 429, statusMessage })
  }
}

async function incrementRateLimitAttempt(
  database: Pick<typeof db, 'insert'>,
  values: RateLimitCounterValues,
): Promise<number> {
  const updated = await rateLimitUpsertQuery(database, values, 1).get()
  return updated.attempts
}

type RateLimitCounterValues = {
  action: RateLimitAction
  scope: RateLimitScope
  scopeHash: string
  windowStart: Date
  now: Date
}

/** カウンターを `count` 増やし、保存後の値を返す upsert。D1 の batch にも渡せる。 */
function rateLimitUpsertQuery(
  database: Pick<typeof db, 'insert'>,
  values: RateLimitCounterValues,
  count: number,
) {
  return database
    .insert(schema.authRateLimits)
    .values({
      action: values.action,
      scope: values.scope,
      scopeHash: values.scopeHash,
      windowStart: values.windowStart,
      attempts: count,
      updatedAt: values.now,
    })
    .onConflictDoUpdate({
      target: [
        schema.authRateLimits.action,
        schema.authRateLimits.scope,
        schema.authRateLimits.scopeHash,
        schema.authRateLimits.windowStart,
      ],
      set: {
        attempts: sql`${schema.authRateLimits.attempts} + ${count}`,
        updatedAt: values.now,
      },
    })
    .returning({ attempts: schema.authRateLimits.attempts })
}

export async function pruneExpiredRateLimits(now: number) {
  await db
    .delete(schema.authRateLimits)
    .where(lt(schema.authRateLimits.updatedAt, new Date(now - RATE_LIMIT_WINDOW_MS * 4)))
}

function hashScope(value: string): string {
  return createHash('sha256').update(value).digest('hex')
}

function rateLimitWindowStart(nowMs: number, windowMs = RATE_LIMIT_WINDOW_MS): Date {
  return new Date(Math.floor(nowMs / windowMs) * windowMs)
}

function retryAfterFromWindowStart(
  windowStart: Date,
  nowMs: number,
  windowMs = RATE_LIMIT_WINDOW_MS,
): number {
  const windowEndMs = windowStart.getTime() + windowMs
  return Math.max(1, Math.ceil((windowEndMs - nowMs) / 1000))
}

export const __test = {
  incrementRateLimitAttempt,
  rateLimitWindowStart,
  retryAfterFromWindowStart,
}
