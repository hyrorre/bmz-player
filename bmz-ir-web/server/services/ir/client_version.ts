import { desc, eq } from 'drizzle-orm'
import { createError, setResponseStatus, type H3Event } from 'h3'
import { db, schema } from 'hub:db'
import {
  meetsMinimumClientVersion,
  normalizeMinimumClientVersion,
  type ClientVersionPolicy,
} from '../../../shared/utils/clientVersion'

function latestClientVersionPolicy() {
  return db.query.irClientVersionPolicies.findFirst({
    orderBy: [desc(schema.irClientVersionPolicies.revision)],
  })
}

async function policyResponse(
  current: typeof schema.irClientVersionPolicies.$inferSelect | undefined,
): Promise<ClientVersionPolicy> {
  const profile = current
    ? await db.query.profiles.findFirst({
        columns: { displayName: true },
        where: eq(schema.profiles.id, current.updatedBy),
      })
    : undefined
  return {
    minimum_version: current?.minimumVersion ?? null,
    revision: current?.revision ?? 0,
    updated_by: current?.updatedBy ?? null,
    updated_by_display_name: profile?.displayName || null,
    updated_at: current?.updatedAt.toISOString() ?? null,
  }
}

export async function getClientVersionPolicy(): Promise<ClientVersionPolicy> {
  return policyResponse(await latestClientVersionPolicy())
}

export async function updateClientVersionPolicy(
  actorId: string,
  body: unknown,
): Promise<ClientVersionPolicy> {
  const input = body as { minimum_version?: unknown; expected_revision?: unknown } | null
  const desired = input?.minimum_version
  const minimum = desired === null ? null : normalizeMinimumClientVersion(desired)
  const revision = input?.expected_revision
  if (
    minimum === undefined ||
    typeof revision !== 'number' ||
    !Number.isSafeInteger(revision) ||
    revision < 0
  ) {
    throw createError({ statusCode: 400, statusMessage: 'Invalid client version policy' })
  }

  const current = await latestClientVersionPolicy()
  if ((current?.revision ?? 0) === revision) {
    if ((current?.minimumVersion ?? null) === minimum) return policyResponse(current)
    const [saved] = await db
      .insert(schema.irClientVersionPolicies)
      .values({
        revision: revision + 1,
        minimumVersion: minimum,
        updatedBy: actorId,
        updatedAt: new Date(),
      })
      .onConflictDoNothing({ target: schema.irClientVersionPolicies.revision })
      .returning()
    if (saved) return policyResponse(saved)
  }
  throw createError({ statusCode: 409, statusMessage: 'Client version policy has changed' })
}

export class IrClientVersionError extends Error {
  constructor(readonly minimumVersion: string) {
    super(`BMZ Player v${minimumVersion} or later is required for score submission`)
    this.name = 'IrClientVersionError'
  }
}

export async function assertSupportedClientVersion(client: { name: unknown; version: unknown }) {
  if (!isBmzClient(client)) return
  const error = clientVersionError(client, (await latestClientVersionPolicy())?.minimumVersion)
  if (error) throw error
}

/** 最新方針の最低バージョンだけを読む query。D1 の batch にまとめて使う。 */
export function latestMinimumClientVersionQuery() {
  return db
    .select({ minimumVersion: schema.irClientVersionPolicies.minimumVersion })
    .from(schema.irClientVersionPolicies)
    .orderBy(desc(schema.irClientVersionPolicies.revision))
    .limit(1)
}

/** 先に読んだ最低バージョンで判定する。BMZ Player 以外の client は対象外。 */
export function clientVersionError(
  client: { name: unknown; version: unknown },
  minimum: string | null | undefined,
): IrClientVersionError | null {
  if (!isBmzClient(client)) return null
  return minimum != null && !meetsMinimumClientVersion(client.version, minimum)
    ? new IrClientVersionError(minimum)
    : null
}

function isBmzClient(client: { name: unknown }) {
  return typeof client.name === 'string' && client.name.trim().toLowerCase() === 'bmz'
}

/**
 * Nitro の標準エラー本文は `"error": true` を含み、v0.5.4 以前の Player はその本文から
 * statusMessage を読めない。古い Player にも更新案内を出すため、この本文だけ直接返す。
 */
export function clientVersionErrorResponse(event: H3Event, error: IrClientVersionError) {
  setResponseStatus(event, 422, error.message)
  return {
    statusCode: 422,
    statusMessage: error.message,
    data: { code: 'CLIENT_VERSION_UNSUPPORTED', minimum_version: error.minimumVersion },
  }
}
