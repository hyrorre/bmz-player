import { createError, getQuery, readBody } from 'h3'
import { IrIdempotencyCollisionError } from '../../services/ir/idempotency'
import { IrClientVersionError, clientVersionErrorResponse } from '../../services/ir/client_version'
import {
  IrDeletedScoreSubmissionError,
  IrEvidenceValidationError,
  parseRankingScope,
  submitScore,
  validateScoreSubmission,
} from '../../services/ir'
import { requireIrUser } from '../../utils/auth'
import { IrModerationError, moderationHttpError } from '../../services/moderation/enforcement'
import { consumeScoreSubmitRateLimit } from '../../utils/rate_limit'
import type { IrRankingScope } from '../../../shared/types/ir'
import { normalizeMinimumClientVersion } from '../../../shared/utils/clientVersion'

export default defineEventHandler(async (event) => {
  const user = await requireIrUser(event)
  // オフライン分の一括 sync (数十件程度) は許容しつつ書き込み spam を抑える。
  // バッチ API とスコア件数の予算を共有する。
  await consumeScoreSubmitRateLimit(event, user.id, 1)

  let body: unknown
  let payload
  try {
    body = await readBody(event)
    payload = validateScoreSubmission(body)
  } catch (error) {
    logScoreRejection(body, error)
    throw createError({
      statusCode: 400,
      statusMessage: error instanceof Error ? error.message : 'invalid score payload',
    })
  }
  const query = getQuery(event)
  const include = String(query.include ?? '')
  const rankingLimit = Math.max(1, Math.min(200, Number(query.ranking_limit ?? 100) || 100))
  const rankingScopes = include.split(',').includes('rankings')
    ? parseRankingScopes(String(query.ranking_scopes ?? 'global'))
    : []

  try {
    return await submitScore(user, payload, rankingScopes, rankingLimit)
  } catch (error) {
    if (error instanceof IrClientVersionError) {
      return clientVersionErrorResponse(event, error)
    }
    if (error instanceof IrModerationError) {
      throw moderationHttpError(error.code)
    }
    if (error instanceof IrDeletedScoreSubmissionError) {
      throw createError({
        statusCode: 410,
        statusMessage: error.message,
        data: { code: 'SCORE_DELETED' },
      })
    }
    if (error instanceof IrIdempotencyCollisionError) {
      throw createError({ statusCode: 409, statusMessage: error.message })
    }
    if (error instanceof IrEvidenceValidationError) {
      logScoreRejection(payload, error)
      throw createError({ statusCode: 400, statusMessage: error.message })
    }
    throw error
  }
})

// Never log a submitted field or an exception message verbatim. Parser errors
// can contain snippets of the request and version strings are client supplied.
function logScoreRejection(body: unknown, error: unknown) {
  const client = (body as { client?: { version?: unknown } } | null)?.client
  const message = error instanceof Error ? error.message : ''
  const reason = scoreRejectionReason(message, error instanceof IrEvidenceValidationError)
  console.warn('IR score rejected', {
    reason,
    clientVersion: normalizeMinimumClientVersion(client?.version) ?? 'unknown',
  })
}

function scoreRejectionReason(message: string, evidence: boolean) {
  if (evidence) return 'evidence'
  if (message === 'result.ex_score does not match result.judges') return 'ex_score_mismatch'
  if (message === 'result.judges exceeds result.notes') return 'judge_count'
  if (message === 'result score or combo exceeds result.notes') return 'score_or_combo'
  const fields = [
    'chart',
    'rule_mode',
    'rule',
    'result',
    'play_options',
    'idempotency_key',
    'ln_policy',
    'source_kind',
    'double_option',
    'applied_double_option',
  ]
  return fields.find((key) => message.startsWith(key)) ?? 'payload'
}

function parseRankingScopes(value: string): IrRankingScope[] {
  const scopes = value
    .split(',')
    .map((scope) => scope.trim())
    .filter(Boolean)
  return scopes.map((scope) => parseRankingScope(scope))
}
