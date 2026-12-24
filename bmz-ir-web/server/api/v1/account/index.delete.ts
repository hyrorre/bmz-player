import { eq, or } from 'drizzle-orm'
import { db, schema } from 'hub:db'
import { requireIrAuthentication } from '../../../utils/auth'
import { readPassword } from '../../../utils/auth_input'

interface DeleteAccountBody {
  current_password?: string
}

export default defineEventHandler(async (event) => {
  const { user, viaCookie } = await requireIrAuthentication(event)
  const body = await readBody<DeleteAccountBody | null>(event)
  const currentPassword = readPassword(body?.current_password)

  if (!currentPassword) {
    throw createError({ statusCode: 400, statusMessage: 'current_password is required' })
  }

  const account = await db.query.users.findFirst({
    columns: { passwordHash: true },
    where: eq(schema.users.id, user.id),
  })
  if (!account || !(await verifyPassword(account.passwordHash, currentPassword))) {
    throw createError({ statusCode: 401, statusMessage: 'Invalid current password' })
  }

  await db.batch([
    db.delete(schema.bestCourseScores).where(eq(schema.bestCourseScores.playerId, user.id)),
    db.delete(schema.bestScores).where(eq(schema.bestScores.playerId, user.id)),
    db
      .delete(schema.rivalRelationships)
      .where(
        or(
          eq(schema.rivalRelationships.ownerPlayerId, user.id),
          eq(schema.rivalRelationships.targetPlayerId, user.id),
        ),
      ),
    db.delete(schema.deviceKeys).where(eq(schema.deviceKeys.playerId, user.id)),
    db.delete(schema.courseScores).where(eq(schema.courseScores.playerId, user.id)),
    // The BEFORE DELETE trigger queues R2 paths before scores cascade to replay_objects.
    // A failed batch rolls back both the account deletion and its cleanup queue.
    db.delete(schema.scores).where(eq(schema.scores.playerId, user.id)),
    db.delete(schema.sessions).where(eq(schema.sessions.userId, user.id)),
    db.delete(schema.profiles).where(eq(schema.profiles.id, user.id)),
    db.delete(schema.users).where(eq(schema.users.id, user.id)),
  ])

  if (viaCookie) {
    await clearUserSession(event)
  }

  return { deleted: true }
})
