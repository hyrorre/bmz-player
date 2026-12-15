import { createError, readBody, setHeader } from 'h3'
import { requireIrAdmin } from '../../../utils/admin'
import { migrateReplayStorage } from '../../../services/replay_migration'

export default defineEventHandler(async (event) => {
  const admin = await requireIrAdmin(event)
  setHeader(event, 'Cache-Control', 'no-store')
  const { direction, dryRun = true, limit = 1, after = '' } = (await readBody(event)) ?? {}
  if (
    (direction !== 'compress' && direction !== 'restore') ||
    typeof dryRun !== 'boolean' ||
    !Number.isInteger(limit) ||
    limit < 1 ||
    limit > 5 ||
    typeof after !== 'string' ||
    after.length > 128
  ) {
    throw createError({ statusCode: 400, statusMessage: 'Invalid replay storage options' })
  }
  return migrateReplayStorage({ adminId: admin.id, direction, dryRun, limit, after })
})
