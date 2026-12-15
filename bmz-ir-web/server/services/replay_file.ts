import { createHash } from 'node:crypto'
import { MAX_REPLAY_BYTES } from '../../shared/constants/ir'
import { readLimitedBody, RequestBodyTooLarge } from '../../shared/utils/body_limit'

// Replay files are opaque to Workers. Only the player decodes gzip and TOML.
export function matchesReplayFormat(bytes: Uint8Array, format: string) {
  const gzip = bytes[0] === 31 && bytes[1] === 139
  return (
    bytes.length > 0 &&
    bytes.length <= MAX_REPLAY_BYTES &&
    format === (gzip ? 'bmz-replay-gzip-v1' : 'bmz-replay-v1')
  )
}

interface ReplayStorage {
  format: string
  sizeBytes: number | null
  hash: string
}

export async function readReplayFile(stored: Blob, row: ReplayStorage) {
  // Only a complete read can establish corruption. Propagate transport
  // failures so a temporary outage cannot retire a verified generation.
  let bytes: Uint8Array<ArrayBuffer>
  try {
    bytes = await readLimitedBody(stored.stream(), String(stored.size), MAX_REPLAY_BYTES)
  } catch (error) {
    if (error instanceof RequestBodyTooLarge) return null
    throw error
  }
  if (bytes.length !== stored.size) throw new Error('Incomplete storage read')
  if (!matchesReplayFormat(bytes, row.format)) return null
  const hash = createHash('sha256').update(bytes).digest('hex')
  return {
    bytes,
    hash,
    verified: hash === row.hash && (row.sizeBytes == null || bytes.length === row.sizeBytes),
  }
}
