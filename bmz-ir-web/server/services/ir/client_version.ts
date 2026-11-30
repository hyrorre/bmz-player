import { desc } from 'drizzle-orm'
import { createError, setResponseStatus, type H3Event } from 'h3'
import { db, schema } from 'hub:db'
import {
  meetsMinimumClientVersion,
  normalizeMinimumClientVersion,
  type ClientVersionPolicy,
} from '../../../shared/utils/clientVersion'

export async function getClientVersionPolicy(): Promise<ClientVersionPolicy> {
  const current = await db.query.irClientVersionPolicies.findFirst({
    orderBy: [desc(schema.irClientVersionPolicies.revision)],
  })
  return {
    minimum_version: current?.minimumVersion ?? null,
    revision: current?.revision ?? 0,
    updated_by: current?.updatedBy ?? null,
    updated_at: current?.updatedAt.toISOString() ?? null,
  }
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

  const current = await getClientVersionPolicy()
  if (current.revision === revision) {
    if (current.minimum_version === minimum) return current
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
    if (saved) {
      return {
        minimum_version: saved.minimumVersion,
        revision: saved.revision,
        updated_by: saved.updatedBy,
        updated_at: saved.updatedAt.toISOString(),
      }
    }
  }
  throw createError({ statusCode: 409, statusMessage: 'Client version policy has changed' })
}

export async function clientVersionRejection(
  event: H3Event,
  client: { name: unknown; version: unknown },
) {
  if (typeof client.name !== 'string' || client.name.trim().toLowerCase() !== 'bmz') return
  const { minimum_version: minimum } = await getClientVersionPolicy()
  if (minimum !== null && !meetsMinimumClientVersion(client.version, minimum)) {
    const statusMessage = `BMZ Player v${minimum} or later is required for score submission`
    // Desktop releases omit Accept. Return JSON directly so Nitro cannot negotiate an HTML error.
    setResponseStatus(event, 422, statusMessage)
    return {
      statusCode: 422,
      statusMessage,
      data: { code: 'CLIENT_VERSION_UNSUPPORTED', minimum_version: minimum },
    }
  }
}
