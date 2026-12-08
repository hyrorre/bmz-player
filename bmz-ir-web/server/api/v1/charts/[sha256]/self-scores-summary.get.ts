import { createError } from 'h3'
import { getSelfChartScoreDeleteSummary, requireHex } from '../../../../services/ir'
import type { SelfChartScoreDeleteSummary } from '../../../../services/ir'
import { requireIrUser } from '../../../../utils/auth'

export default defineEventHandler(async (event): Promise<SelfChartScoreDeleteSummary> => {
  const sha256 = getRouterParam(event, 'sha256')?.trim()
  if (!sha256) {
    throw createError({ statusCode: 400, statusMessage: 'chart sha256 is required' })
  }
  try {
    requireHex(sha256, 64, 'sha256')
  } catch (error) {
    throw createError({
      statusCode: 400,
      statusMessage: error instanceof Error ? error.message : 'invalid sha256',
    })
  }
  const user = await requireIrUser(event)
  return await getSelfChartScoreDeleteSummary(user, sha256)
})
