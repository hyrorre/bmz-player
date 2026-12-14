import { randomUUID } from 'node:crypto'
import { and, eq, isNull, sql } from 'drizzle-orm'
import { db, schema } from 'hub:db'
import { blob } from 'hub:blob'
import { isError } from 'h3'
import { requireScoreWriteAllowed } from '../../../../../services/moderation/enforcement'
import { deleteRetiredReplayBlob } from '../../../../../services/storage_cleanup'
import { requireIrUser } from '../../../../../utils/auth'
import { REPLAY_UPLOAD_RATE_LIMIT, checkUserRateLimit } from '../../../../../utils/rate_limit'

/**
 * リプレイアップロード用の PUT endpoint URL を発行する。
 *
 * - score は自分のもので、submit 時に replay hash を申告していること。
 * - replay_objects を pending_upload で upsert し、アップロード完了後は
 *   `POST /api/v1/scores/{id}/replay/verify` で hash 検証する。
 */
export default defineEventHandler(async (event) => {
  const user = await requireIrUser(event)
  await checkUserRateLimit(event, 'replay_upload', user.id, REPLAY_UPLOAD_RATE_LIMIT)
  const scoreId = getRouterParam(event, 'id')
  if (!scoreId) {
    throw createError({ statusCode: 400, statusMessage: 'score id is required' })
  }
  // 送信停止・BAN・非公開譜面のスコアにはリプレイを追加しない。
  await requireScoreWriteAllowed(user.id, scoreId)

  const score = await db.query.scores.findFirst({
    columns: { id: true, playerId: true, replayHash: true, replayFormat: true },
    where: and(eq(schema.scores.id, scoreId), eq(schema.scores.playerId, user.id)),
  })
  if (!score) {
    throw createError({
      statusCode: 404,
      statusMessage: 'Score not found',
      data: { code: 'SCORE_NOT_FOUND' },
    })
  }
  if (!score.replayHash) {
    throw createError({ statusCode: 409, statusMessage: 'Score has no declared replay hash' })
  }

  const uploadTarget = (path: string) => {
    const uploadUrl = new URL(`/api/v1/scores/${score.id}/replay/upload`, getRequestURL(event))
    uploadUrl.searchParams.set('upload_id', path.split('/').at(-1)!)
    return { upload_url: uploadUrl.toString(), path, required_hash: score.replayHash }
  }

  const previous = await db.query.replayObjects.findFirst({
    columns: { id: true, objectPath: true, status: true, hash: true },
    where: eq(schema.replayObjects.scoreId, score.id),
  })
  // A client may retry after losing the verify response. Preserve the published
  // bytes even if it stops before PUT. Only a confirmed missing blob needs repair.
  if (
    previous?.status === 'verified' &&
    previous.objectPath &&
    previous.hash === score.replayHash
  ) {
    try {
      await blob.head(previous.objectPath)
      return uploadTarget(previous.objectPath)
    } catch (error) {
      if (!isError(error) || error.statusCode !== 404) throw error
    }
  }

  const objectPath = `${user.id}/${score.id}/${randomUUID()}`
  const values = {
    id: randomUUID(),
    scoreId: score.id,
    playerId: user.id,
    objectPath,
    hash: score.replayHash,
    format: score.replayFormat ?? 'bmz-replay-v1',
    status: 'pending_upload' as const,
    updatedAt: new Date(),
  }
  const replace = db
    .insert(schema.replayObjects)
    .values(values)
    .onConflictDoUpdate({
      target: schema.replayObjects.scoreId,
      set: {
        objectPath: values.objectPath,
        hash: values.hash,
        format: values.format,
        status: values.status,
        sizeBytes: null,
        storageEncoding: 'identity',
        storedSizeBytes: null,
        updatedAt: values.updatedAt,
      },
      // Do not lose the path of a PUT that completed after the snapshot. It
      // must either be cleaned up here or fail its own conditional update.
      setWhere: previous
        ? and(
            eq(schema.replayObjects.id, previous.id),
            eq(schema.replayObjects.status, previous.status),
            previous.objectPath === null
              ? isNull(schema.replayObjects.objectPath)
              : eq(schema.replayObjects.objectPath, previous.objectPath),
          )
        : sql`false`,
    })
    .returning({ id: schema.replayObjects.id })
  // Record the old path in the same transaction, only if this intent won.
  // An interrupted response or failed R2 delete must not lose the last reference.
  const retire =
    previous?.objectPath &&
    db
      .insert(schema.replayBlobDeletions)
      .select(
        db
          .select({
            objectPath: sql<string>`${previous.objectPath}`.as('object_path'),
            nextAttemptAt: sql<number>`0`.as('next_attempt_at'),
            failedAttempts: sql<number>`0`.as('failed_attempts'),
          })
          .from(schema.replayObjects)
          .where(
            and(
              eq(schema.replayObjects.scoreId, score.id),
              eq(schema.replayObjects.objectPath, objectPath),
            ),
          ),
      )
      .onConflictDoNothing()
  const changed = retire ? (await db.batch([replace, retire]))[0] : await replace
  if (changed.length === 0) {
    throw createError({ statusCode: 409, statusMessage: 'Replay upload intent changed' })
  }

  if (previous?.objectPath) {
    await deleteRetiredReplayBlob(previous.objectPath)
  }

  return uploadTarget(objectPath)
})
