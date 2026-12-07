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
import { SCORE_SUBMIT_RATE_LIMIT, checkUserRateLimit } from '../../utils/rate_limit'
import type { IrRankingScope } from '../../../shared/types/ir'

export default defineEventHandler(async (event) => {
  const user = await requireIrUser(event)
  // オフライン分の一括 sync (数十件程度) は許容しつつ書き込み spam を抑える。
  await checkUserRateLimit(event, 'score_submit', user.id, SCORE_SUBMIT_RATE_LIMIT)

  let payload
  try {
    payload = validateScoreSubmission(await readBody(event))
  } catch (error) {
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
      throw createError({ statusCode: 400, statusMessage: error.message })
    }
    throw error
  }
})

function parseRankingScopes(value: string): IrRankingScope[] {
  const scopes = value
    .split(',')
    .map((scope) => scope.trim())
    .filter(Boolean)
  return scopes.map((scope) => parseRankingScope(scope))
}
