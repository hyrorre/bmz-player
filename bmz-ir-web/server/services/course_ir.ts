import { createHash, randomUUID } from 'node:crypto'
import { and, eq, sql } from 'drizzle-orm'
import { db, schema } from 'hub:db'
import { isUniqueConstraintError } from '../utils/db_errors'
import { assertCanSubmit } from './moderation/enforcement'
import { isDeviceType, normalizeDoubleOption } from './ir/common'
import { assertSupportedClientVersion } from './ir/client_version'
import { IrIdempotencyCollisionError } from './ir/idempotency'
import { fillMissingMetadata } from './ir/metadata'
import {
  MAX_COURSE_CHARTS,
  MAX_METADATA_CHARS,
  MAX_URL_CHARS,
  requireOptionalText,
  validateSubmissionJsonLimits,
} from './ir/input_limits'
import {
  arrangeOptionsFromPlayOptions,
  asRuleMode,
  CLEAR_RANK,
  isRecord,
  normalizeGaugeName,
  requireHex,
  requireFiniteNumber,
  requireNonNegativeInteger,
  resolveVerification,
  stableStringify,
  validateSeedOptions,
  type IrRequestUser,
} from './ir'
import type {
  IrArrangeOptions,
  IrDeviceType,
  IrRuleMode,
  IrVerificationStatus,
} from '../../shared/types/ir'

const LN_POLICY_ALIASES = new Map([
  ['AutoLn', 'AutoLn'],
  ['AutoCn', 'AutoCn'],
  ['AutoHcn', 'AutoHcn'],
  ['ForceLn', 'ForceLn'],
  ['ForceCn', 'ForceCn'],
  ['ForceHcn', 'ForceHcn'],
  ['ForceHln', 'ForceHln'],
  ['auto_ln', 'AutoLn'],
  ['auto_cn', 'AutoCn'],
  ['auto_hcn', 'AutoHcn'],
  ['force_ln', 'ForceLn'],
  ['force_cn', 'ForceCn'],
  ['force_hcn', 'ForceHcn'],
  ['force_hln', 'ForceHln'],
])

export interface CourseScoreSubmission {
  client: { name: string; version: string; platform: string }
  course: {
    course_hash: string
    title?: string
    kind?: 'dan' | 'course'
    charts: string[]
    constraints?: Record<string, unknown>
    source_url?: string | null
  }
  rule: {
    gauge: string
    /** 元profile集約とconstraint適用後のLnScorePolicy。過去のAuto値も受理する。 */
    ln_policy: string
    rule_mode: IrRuleMode
    scoring: 'bms_ex_score_v1'
  }
  result: {
    clear: string
    course_clear: boolean
    course_failed: boolean
    played_entries: number
    trophies?: string[]
    ex_score: number
    max_ex_score: number
    max_combo: number
    bp: number
    judges: Record<string, unknown>
    gauge_value: number
    entries: Record<string, unknown>[]
    played_at?: string | number | null
  }
  play_options: { device_type: IrDeviceType } & Record<string, unknown>
  evidence?: Record<string, unknown>
  idempotency_key: string
}

export interface CourseSubmitResponse {
  accepted: boolean
  course_score_id: string
  best_updated: boolean
  server_received_at: string
}

/** course identity: 譜面 sha256 リスト + constraints の canonical JSON の SHA256。 */
export function computeCourseHash(charts: string[], constraints: Record<string, unknown>): string {
  const canonical = stableStringify({ charts, constraints })
  return createHash('sha256').update(canonical).digest('hex')
}

export function validateCourseScoreSubmission(value: unknown): CourseScoreSubmission {
  if (!isRecord(value)) {
    throw new Error('payload must be an object')
  }
  const payload = value as unknown as CourseScoreSubmission
  if (!isRecord(payload.client) || !isRecord(payload.course) || !isRecord(payload.rule)) {
    throw new Error('client, course, and rule are required')
  }
  if (!isRecord(payload.result)) {
    throw new Error('result is required')
  }
  requireOptionalText(payload.course.title, MAX_METADATA_CHARS, 'course.title')
  requireOptionalText(payload.course.source_url, MAX_URL_CHARS, 'course.source_url')
  validateSubmissionJsonLimits(payload.play_options, payload.evidence)
  requireHex(payload.course.course_hash, 64, 'course.course_hash')
  if (!Array.isArray(payload.course.charts) || payload.course.charts.length === 0) {
    throw new Error('course.charts must be a non-empty array')
  }
  if (payload.course.charts.length > MAX_COURSE_CHARTS) {
    throw new Error(`course.charts exceeds ${MAX_COURSE_CHARTS} entries`)
  }
  for (const sha of payload.course.charts) {
    requireHex(sha, 64, 'course.charts[]')
  }
  // identity の自己申告が定義と一致することを検証する。
  const expected = computeCourseHash(payload.course.charts, payload.course.constraints ?? {})
  if (expected !== payload.course.course_hash) {
    throw new Error('course.course_hash does not match the course definition')
  }
  payload.rule.ln_policy = normalizeCourseLnPolicy(payload.rule.ln_policy)
  payload.rule.rule_mode = asRuleMode(payload.rule.rule_mode)
  if (payload.rule.scoring !== 'bms_ex_score_v1') {
    throw new Error('rule.scoring is unsupported')
  }
  payload.rule.gauge = normalizeGaugeName(payload.rule.gauge)
  for (const field of ['ex_score', 'max_ex_score', 'max_combo', 'bp', 'played_entries'] as const) {
    requireNonNegativeInteger(payload.result[field], `result.${field}`)
  }
  if (
    payload.result.ex_score > payload.result.max_ex_score ||
    payload.result.max_combo > payload.result.max_ex_score / 2
  ) {
    throw new Error('result score or combo exceeds result.max_ex_score')
  }
  requireFiniteNumber(payload.result.gauge_value, 'result.gauge_value')
  if (!isRecord(payload.result.judges)) {
    throw new Error('result.judges must be an object')
  }
  if (!Array.isArray(payload.result.entries)) {
    throw new Error('result.entries must be an array')
  }
  for (const [index, entry] of payload.result.entries.entries()) {
    if (!isRecord(entry)) {
      throw new Error(`result.entries[${index}] must be an object`)
    }
  }
  if (typeof payload.result.course_clear !== 'boolean') {
    throw new Error('result.course_clear must be a boolean')
  }
  if (typeof payload.result.course_failed !== 'boolean') {
    throw new Error('result.course_failed must be a boolean')
  }
  if (payload.result.played_entries === 0) {
    throw new Error('result.played_entries must be at least 1')
  }
  if (payload.result.entries.length !== payload.result.played_entries) {
    throw new Error('result.entries length must match result.played_entries')
  }
  if (payload.result.played_entries > payload.course.charts.length) {
    throw new Error('result.played_entries exceeds course.charts length')
  }
  if (
    !payload.result.course_failed &&
    payload.result.played_entries !== payload.course.charts.length
  ) {
    throw new Error('a non-failed course must include every chart')
  }
  if (payload.result.course_failed && payload.result.course_clear) {
    throw new Error('a failed course cannot be course_clear')
  }
  if (typeof payload.result.clear !== 'string') {
    throw new Error('result.clear must be a string')
  }
  const expectedClear = courseResultClearType(payload.rule.gauge, payload.result.course_failed)
  const legacyAssistLamp =
    expectedClear === 'LightAssistEasy' && payload.result.clear === 'AssistEasy'
  if (payload.result.clear !== expectedClear && !legacyAssistLamp) {
    throw new Error(`result.clear must be ${expectedClear} for the final course state`)
  }
  if (!payload.idempotency_key || typeof payload.idempotency_key !== 'string') {
    throw new Error('idempotency_key is required')
  }
  if (!isRecord(payload.play_options) || !isDeviceType(payload.play_options.device_type)) {
    throw new Error('play_options.device_type is invalid')
  }
  validateSeedOptions(payload.play_options)
  normalizeDoubleOption(payload.play_options.double_option)
  return payload
}

function courseResultClearType(gauge: string, courseFailed: boolean): string {
  if (courseFailed) {
    return 'Failed'
  }
  switch (gauge) {
    case 'AssistEasy':
      return 'LightAssistEasy'
    case 'Easy':
      return 'Easy'
    case 'Normal':
    case 'Class':
      return 'Normal'
    case 'Hard':
    case 'ExClass':
      return 'Hard'
    case 'ExHard':
    case 'Hazard':
    case 'ExHardClass':
      return 'ExHard'
    default:
      throw new Error('rule.gauge is invalid')
  }
}

function normalizeCourseLnPolicy(value: unknown): string {
  if (typeof value !== 'string') {
    throw new Error('rule.ln_policy is invalid')
  }
  const normalized = LN_POLICY_ALIASES.get(value.trim())
  if (!normalized) {
    throw new Error('rule.ln_policy is invalid')
  }
  return normalized
}

function courseArrangeOptions(
  playOptions: CourseScoreSubmission['play_options'],
  chartCount: number,
): (IrArrangeOptions | null)[] {
  function arrangement(options: Record<string, unknown> | undefined) {
    const value = arrangeOptionsFromPlayOptions(options)
    return value.arrange_1p || value.arrange_2p ? value : null
  }

  const fallback = arrangement(playOptions)
  const entries = playOptions.entry_randomizations
  const options = Array.isArray(entries)
    ? entries.slice(0, chartCount).map((entry) => arrangement(isRecord(entry) ? entry : undefined))
    : []
  if (!options.some(Boolean)) return fallback ? [fallback] : []
  options[0] ??= fallback
  return options
}

export async function submitCourseScore(
  user: IrRequestUser,
  payload: CourseScoreSubmission,
): Promise<CourseSubmitResponse> {
  // course_hash は course.charts から計算され、validate で一致を確認済み。
  // 構成譜面のいずれかが hidden / blocked なら、再送も含めて登録しない。
  await assertCanSubmit(user.id, payload.course.charts)
  const findExisting = () =>
    db.query.courseScores.findFirst({
      where: and(
        eq(schema.courseScores.playerId, user.id),
        eq(schema.courseScores.idempotencyKey, payload.idempotency_key),
      ),
    })
  const prior = await findExisting()
  if (!prior) await assertSupportedClientVersion(payload.client)

  const clearRank = CLEAR_RANK[payload.result.clear] ?? 0
  const verification = prior?.verification ?? (await resolveVerification(user.id, payload))

  const deviceType = payload.play_options.device_type
  // best 更新と同じ値を参照するため、DB default に任せずアプリ側で
  // 受信時刻を確定させる。
  const serverReceivedAt = new Date()
  const courseScoreId = randomUUID()
  const insert = {
    id: courseScoreId,
    serverReceivedAt,
    playerId: user.id,
    courseHash: payload.course.course_hash,
    clientName: payload.client.name,
    clientVersion: payload.client.version,
    platform: payload.client.platform,
    gauge: payload.rule.gauge,
    lnPolicy: payload.rule.ln_policy,
    doubleOption: normalizeDoubleOption(payload.play_options.double_option),
    ruleMode: payload.rule.rule_mode,
    scoring: payload.rule.scoring,
    clearType: payload.result.clear,
    clearRank,
    courseClear: payload.result.course_clear,
    courseFailed: payload.result.course_failed,
    playedEntries: payload.result.played_entries,
    trophies: payload.result.trophies ?? [],
    exScore: payload.result.ex_score,
    maxExScore: payload.result.max_ex_score,
    maxCombo: payload.result.max_combo,
    bp: payload.result.bp,
    judges: payload.result.judges,
    gaugeValue: payload.result.gauge_value,
    entries: payload.result.entries,
    arrangeOptions: courseArrangeOptions(payload.play_options, payload.course.charts.length),
    playedAt: playedAtDate(payload.result.played_at),
    deviceType,
    evidence: payload.evidence ?? {},
    verification,
    idempotencyKey: payload.idempotency_key,
  }

  const checkExisting = (existing: typeof schema.courseScores.$inferSelect) => {
    // Compare persisted gameplay fields. Evidence and client version can change
    // on a retry; they must not replace the original verification result.
    const ignored = new Set([
      'id',
      'serverReceivedAt',
      'clientName',
      'clientVersion',
      'platform',
      'evidence',
      'verification',
    ])
    for (const key of Object.keys(insert) as (keyof typeof insert)[]) {
      if (ignored.has(key)) continue
      // Older rows have no saved arrangements. A retry must still recover their best.
      if (key === 'arrangeOptions' && existing.arrangeOptions.length === 0) continue
      const actual = existing[key]
      const expected = insert[key]
      const normalize = (value: unknown) => (value instanceof Date ? value.getTime() : value)
      if (stableStringify(normalize(actual)) !== stableStringify(normalize(expected))) {
        throw new IrIdempotencyCollisionError()
      }
    }
  }
  if (prior) checkExisting(prior)
  await upsertCourse(payload)

  let score: { id: string; serverReceivedAt: Date; verification: IrVerificationStatus } = {
    id: courseScoreId,
    serverReceivedAt,
    verification,
  }
  try {
    if (prior) {
      score = prior
    } else {
      await db.insert(schema.courseScores).values(insert)
    }
  } catch (error) {
    if (!isUniqueConstraintError(error)) {
      throw error
    }
    // idempotency 重複。既存 score を採用し、best 更新を再試行する。
    const existing = await findExisting()
    if (!existing) {
      throw new Error('failed to insert course score')
    }
    checkExisting(existing)
    score = existing
  }

  // D1 batch 内で直前に作った course_score_id を best_course_scores から
  // 参照すると FK で失敗するため、course score を先に確定保存してから
  // best を更新する。重複 retry 時もここで best の復旧を試みる。
  const bestUpdated = await upsertBestCourseScore(
    user.id,
    payload,
    score,
    clearRank,
    score.verification,
  )

  if (score.id !== courseScoreId) {
    return {
      accepted: true,
      course_score_id: score.id,
      best_updated: bestUpdated,
      server_received_at: score.serverReceivedAt.toISOString(),
    }
  }

  return {
    accepted: true,
    course_score_id: courseScoreId,
    best_updated: bestUpdated,
    server_received_at: serverReceivedAt.toISOString(),
  }
}

async function upsertCourse(payload: CourseScoreSubmission) {
  const values = {
    courseHash: payload.course.course_hash,
    title: payload.course.title ?? '',
    kind: payload.course.kind ?? 'course',
    charts: payload.course.charts,
    chartCount: payload.course.charts.length,
    constraints: payload.course.constraints ?? {},
    sourceUrl: payload.course.source_url ?? null,
    updatedAt: new Date(),
  }
  const courses = schema.irCourses
  await db
    .insert(courses)
    .values(values)
    .onConflictDoUpdate({
      target: courses.courseHash,
      set: {
        title: fillMissingMetadata(courses.title),
        kind: fillMissingMetadata(courses.kind),
        constraints: fillMissingMetadata(courses.constraints),
        sourceUrl: fillMissingMetadata(courses.sourceUrl),
      },
    })
}

async function upsertBestCourseScore(
  playerId: string,
  payload: CourseScoreSubmission,
  score: { id: string; serverReceivedAt: Date },
  clearRank: number,
  verification: IrVerificationStatus,
): Promise<boolean> {
  const values = {
    id: randomUUID(),
    playerId,
    courseHash: payload.course.course_hash,
    courseScoreId: score.id,
    exScore: payload.result.ex_score,
    clearType: payload.result.clear,
    clearRank,
    courseClear: payload.result.course_clear,
    maxCombo: payload.result.max_combo,
    bp: payload.result.bp,
    deviceType: payload.play_options.device_type,
    gauge: payload.rule.gauge,
    lnPolicy: payload.rule.ln_policy,
    doubleOption: normalizeDoubleOption(payload.play_options.double_option),
    ruleMode: payload.rule.rule_mode,
    scoring: payload.rule.scoring,
    playedAt: playedAtDate(payload.result.played_at),
    serverReceivedAt: score.serverReceivedAt,
    verification,
  }
  const best = schema.bestCourseScores
  const updated = await db
    .insert(best)
    .values(values)
    .onConflictDoUpdate({
      target: [
        best.playerId,
        best.courseHash,
        best.gauge,
        best.lnPolicy,
        best.doubleOption,
        best.ruleMode,
        best.scoring,
      ],
      set: {
        courseScoreId: values.courseScoreId,
        exScore: values.exScore,
        clearType: values.clearType,
        clearRank: values.clearRank,
        courseClear: values.courseClear,
        maxCombo: values.maxCombo,
        bp: values.bp,
        deviceType: values.deviceType,
        playedAt: values.playedAt,
        serverReceivedAt: values.serverReceivedAt,
        verification: values.verification,
      },
      // Compare against the committed best at write time. Lower BP wins ties.
      setWhere: sql`(excluded.ex_score, excluded.clear_rank, -excluded.bp, excluded.max_combo)
        > (${best.exScore}, ${best.clearRank}, -${best.bp}, ${best.maxCombo})`,
    })
    .returning({ id: best.id })
  return updated.length > 0
}

function playedAtDate(value: unknown): Date | null {
  if (typeof value === 'number' && Number.isFinite(value)) {
    return new Date(value * 1000)
  }
  if (typeof value === 'string' && value.length > 0) {
    return new Date(value)
  }
  return null
}
