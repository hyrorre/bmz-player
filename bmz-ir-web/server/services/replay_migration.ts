import { randomUUID } from 'node:crypto'
import { gzipSync } from 'node:zlib'
import { and, eq, exists, gt, isNotNull, isNull, sql } from 'drizzle-orm'
import { blob } from 'hub:blob'
import { db, schema } from 'hub:db'
import { readReplayFile } from './replay_file'
import { UNVERIFIED_REPLAY_RETENTION_MS } from './storage_cleanup'

const objects = schema.replayObjects
const queue = schema.replayBlobDeletions
type Row = typeof objects.$inferSelect

interface Options {
  adminId: string
  direction: 'compress' | 'restore'
  dryRun: boolean
  limit: number
  after: string
}

export async function migrateReplayStorage(options: Options) {
  const rows = await db
    .select()
    .from(objects)
    .where(
      and(
        eq(objects.status, 'verified'),
        eq(objects.format, 'bmz-replay-v1'),
        eq(objects.storageEncoding, options.direction === 'compress' ? 'identity' : 'gzip'),
        isNotNull(objects.objectPath),
        gt(objects.id, options.after),
      ),
    )
    .orderBy(objects.id)
    .limit(options.limit)
  const results = []
  for (const row of rows) {
    try {
      results.push({ id: row.id, ...(await migrateOne(row, options)) })
    } catch (error) {
      // A thrown batch may have committed. Leave deletion to the durable queue.
      console.error('Replay storage migration failed', row.id, error)
      results.push({ id: row.id, status: 'failed' })
    }
  }
  const next = rows.length === options.limit ? rows.at(-1)!.id : null
  console.info('Replay storage migration', { ...options, next, results })
  return { next, results }
}

async function migrateOne(row: Row, options: Options) {
  const oldPath = row.objectPath!
  const stored = await blob.get(oldPath)
  if (!stored || row.sizeBytes == null) throw new Error('Missing replay or size')
  const original = await readReplayFile(stored, row)
  if (!original?.verified) throw new Error('Original replay mismatch')
  const compress = options.direction === 'compress'
  const storageEncoding = compress ? ('gzip' as const) : ('identity' as const)
  const bytes = compress ? gzipSync(original.bytes, { level: 6 }) : original.bytes
  const sizes = { before: stored.size, after: bytes.length }
  if (compress && bytes.length >= stored.size) return { status: 'skipped', ...sizes }
  if (options.dryRun) return { status: 'preview', ...sizes }

  const objectPath = `replay-storage/${row.playerId}/${row.scoreId}/${randomUUID()}`
  const expires = new Date(Date.now() + UNVERIFIED_REPLAY_RETENTION_MS)
  await db.insert(queue).values({ objectPath, nextAttemptAt: expires })
  await blob.put(objectPath, bytes, { contentType: 'application/octet-stream' })
  const replacement = { objectPath, storageEncoding, storedSizeBytes: bytes.length }
  const saved = await blob.get(objectPath)
  if (!saved || !(await readReplayFile(saved, { ...row, ...replacement }))?.verified)
    throw new Error('Replacement replay mismatch')

  // Only the holder of a live reservation may publish. Retire the previous
  // generation and release the new reservation in the same D1 transaction.
  const adopt = db
    .update(objects)
    .set({ ...replacement, updatedAt: new Date() })
    .where(
      and(
        eq(objects.id, row.id),
        eq(objects.scoreId, row.scoreId),
        eq(objects.playerId, row.playerId),
        eq(objects.objectPath, oldPath),
        eq(objects.status, 'verified'),
        eq(objects.hash, row.hash),
        eq(objects.format, row.format),
        eq(objects.sizeBytes, row.sizeBytes),
        eq(objects.updatedAt, row.updatedAt),
        eq(objects.storageEncoding, row.storageEncoding),
        row.storedSizeBytes === null
          ? isNull(objects.storedSizeBytes)
          : eq(objects.storedSizeBytes, row.storedSizeBytes),
        sql`unixepoch('subsec') * 1000 < ${expires.getTime()}`,
        exists(
          db
            .select({ path: queue.objectPath })
            .from(queue)
            .where(and(eq(queue.objectPath, objectPath), eq(queue.nextAttemptAt, expires))),
        ),
      ),
    )
    .returning({ id: objects.id })
  const adopted = and(eq(objects.id, row.id), eq(objects.objectPath, objectPath))
  const retire = db
    .insert(queue)
    .select(
      db
        .select({
          objectPath: sql<string>`${oldPath}`.as('object_path'),
          nextAttemptAt: sql<number>`${Date.now() + UNVERIFIED_REPLAY_RETENTION_MS}`.as(
            'next_attempt_at',
          ),
          failedAttempts: sql<number>`0`.as('failed_attempts'),
        })
        .from(objects)
        .where(adopted),
    )
    .onConflictDoUpdate({
      target: queue.objectPath,
      // An existing reservation must not shorten the retention window.
      set: { nextAttemptAt: sql`max(${queue.nextAttemptAt}, excluded.next_attempt_at)` },
    })
  const release = db
    .delete(queue)
    .where(
      and(
        eq(queue.objectPath, objectPath),
        exists(db.select({ id: objects.id }).from(objects).where(adopted)),
      ),
    )
  const [changed] = await db.batch([adopt, retire, release])
  if (!changed.length) {
    await db.insert(queue).values({ objectPath }).onConflictDoNothing()
    return { status: 'conflict', ...sizes }
  }
  return { status: 'changed', ...sizes }
}
