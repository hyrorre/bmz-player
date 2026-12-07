import { createError } from 'h3'
import {
  IrScoreDeleteConflictError,
  IrScoreNotFoundError,
  deleteSelfScoreById,
} from '../../../../services/ir'
import { requireIrUser } from '../../../../utils/auth'
import { assertSameOriginForCookieMutation } from '../../../../utils/csrf'
import { SCORE_CLEANUP_RATE_LIMIT, checkUserRateLimit } from '../../../../utils/rate_limit'

export default defineEventHandler(async (event) => {
  const user = await requireIrUser(event)
  assertSameOriginForCookieMutation(event)
  await checkUserRateLimit(event, 'score_cleanup', user.id, SCORE_CLEANUP_RATE_LIMIT)

  const id = getRouterParam(event, 'id')?.trim()
  if (!id) {
    throw createError({ statusCode: 400, statusMessage: 'score id is required' })
  }

  try {
    return await deleteSelfScoreById(user, id)
  } catch (error) {
    if (error instanceof IrScoreNotFoundError) {
      throw createError({ statusCode: 404, statusMessage: error.message })
    }
    if (error instanceof IrScoreDeleteConflictError) {
      throw createError({ statusCode: 409, statusMessage: error.message })
    }
    throw error
  }
})
