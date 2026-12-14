import { validateReplayFile } from '../../../../../services/replay_file'
import { and, eq, exists, inArray, sql } from 'drizzle-orm'
import { createHash, randomUUID } from 'node:crypto'
import { blob } from 'hub:blob'
import { db, schema } from 'hub:db'
import { requireScoreWriteAllowed } from '../../../../../services/moderation/enforcement'
import {
  deleteRetiredReplayBlob,
  UNVERIFIED_REPLAY_RETENTION_MS,
} from '../../../../../services/storage_cleanup'
import { requireIrUser } from '../../../../../utils/auth'
import { REPLAY_UPLOAD_RATE_LIMIT, checkUserRateLimit } from '../../../../../utils/rate_limit'
import { readReplayBody } from '../../../../../utils/replay_body'

/**
 * リプレイ本体のアップロード。
 *
 * score_id はランキング API 経由で公開されるため、認証と replay object の
 * 所有者チェックがないと第三者が先にアップロードして verify を失敗させる
 * 妨害や、blob への任意書き込みが可能になる。upload-url 発行側と同じく
 * 本人のみ許可する。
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

  const replay = await db.query.replayObjects.findFirst({
    columns: { id: true, objectPath: true, status: true, hash: true, format: true },
    where: and(
      eq(schema.replayObjects.scoreId, scoreId),
      eq(schema.replayObjects.playerId, user.id),
      inArray(schema.replayObjects.status, ['pending_upload', 'verified']),
    ),
  })
  if (!replay?.objectPath) {
    const score = await db.query.scores.findFirst({
      columns: { id: true },
      where: and(eq(schema.scores.id, scoreId), eq(schema.scores.playerId, user.id)),
    })
    if (!score) {
      throw createError({
        statusCode: 404,
        statusMessage: 'Score not found',
        data: { code: 'SCORE_NOT_FOUND' },
      })
    }
    throw createError({ statusCode: 404, statusMessage: 'Replay upload intent not found' })
  }

  if (getQuery(event).upload_id !== replay.objectPath.split('/').at(-1)) {
    throw createError({ statusCode: 409, statusMessage: 'Replay upload intent changed' })
  }
  const body = await readReplayBody(event)
  if (body.length === 0) {
    throw createError({ statusCode: 400, statusMessage: 'Replay body is required' })
  }
  try {
    validateReplayFile(body, replay.format)
  } catch {
    throw createError({ statusCode: 400, statusMessage: 'Invalid replay file' })
  }
  if (replay.status === 'verified') {
    if (createHash('sha256').update(body).digest('hex') !== replay.hash) {
      throw createError({ statusCode: 409, statusMessage: 'Replay differs from verified bytes' })
    }
    return { uploaded: true, size_bytes: body.length }
  }
  // Concurrent PUTs must never overwrite bytes that verification has already read.
  const objectPath = `${replay.objectPath}/${randomUUID()}`
  // Reserve cleanup before writing R2. Even if the process stops or D1 fails
  // after PUT, scheduled cleanup can find the unadopted generation.
  const queue = schema.replayBlobDeletions
  const expiresAt = new Date(Date.now() + UNVERIFIED_REPLAY_RETENTION_MS)
  await db.insert(queue).values({ objectPath, nextAttemptAt: expiresAt })
  await blob.put(objectPath, body, {
    contentType: 'application/octet-stream',
  })
  const adopt = db
    .update(schema.replayObjects)
    .set({
      objectPath,
      status: 'uploaded',
      storageEncoding: 'identity',
      storedSizeBytes: body.length,
      sizeBytes: body.length,
      updatedAt: new Date(),
    })
    .where(
      and(
        eq(schema.replayObjects.id, replay.id),
        eq(schema.replayObjects.objectPath, replay.objectPath),
        eq(schema.replayObjects.status, 'pending_upload'),
        sql`unixepoch('subsec') * 1000 < ${expiresAt.getTime()}`,
        exists(
          db
            .select({ objectPath: queue.objectPath })
            .from(queue)
            .where(and(eq(queue.objectPath, objectPath), eq(queue.nextAttemptAt, expiresAt))),
        ),
      ),
    )
    .returning({ id: schema.replayObjects.id })
  // Publication and removal of the reservation commit together. A lost DB
  // acknowledgement is ambiguous, so never delete bytes on a thrown error.
  const [changed] = await db.batch([
    adopt,
    db.delete(queue).where(
      and(
        eq(queue.objectPath, objectPath),
        exists(
          db
            .select({ id: schema.replayObjects.id })
            .from(schema.replayObjects)
            .where(
              and(
                eq(schema.replayObjects.id, replay.id),
                eq(schema.replayObjects.objectPath, objectPath),
              ),
            ),
        ),
      ),
    ),
  ])
  if (changed.length === 0) {
    // Cleanup may have consumed an expired reservation before R2 completed.
    await db.insert(queue).values({ objectPath }).onConflictDoNothing()
    await deleteRetiredReplayBlob(objectPath)
    throw createError({ statusCode: 409, statusMessage: 'Replay upload intent changed' })
  }

  return { uploaded: true, size_bytes: body.length }
})
