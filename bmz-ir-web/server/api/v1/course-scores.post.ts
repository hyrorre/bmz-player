import { createError, readBody } from 'h3'
import { submitCourseScore, validateCourseScoreSubmission } from '../../services/course_ir'
import { IrEvidenceValidationError } from '../../services/ir'
import { IrIdempotencyCollisionError } from '../../services/ir/idempotency'
import { IrClientVersionError, clientVersionErrorResponse } from '../../services/ir/client_version'
import { requireIrUser } from '../../utils/auth'
import { IrModerationError, moderationHttpError } from '../../services/moderation/enforcement'
import { SCORE_SUBMIT_RATE_LIMIT, checkUserRateLimit } from '../../utils/rate_limit'

export default defineEventHandler(async (event) => {
  const user = await requireIrUser(event)
  // 単曲スコアと同じ score_submit アクションで数える。
  await checkUserRateLimit(event, 'score_submit', user.id, SCORE_SUBMIT_RATE_LIMIT)
  let payload
  try {
    payload = validateCourseScoreSubmission(await readBody(event))
  } catch (error) {
    throw createError({
      statusCode: 400,
      statusMessage: error instanceof Error ? error.message : 'invalid course score payload',
    })
  }
  try {
    return await submitCourseScore(user, payload)
  } catch (error) {
    if (error instanceof IrClientVersionError) {
      return clientVersionErrorResponse(event, error)
    }
    if (error instanceof IrModerationError) {
      throw moderationHttpError(error.code)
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
