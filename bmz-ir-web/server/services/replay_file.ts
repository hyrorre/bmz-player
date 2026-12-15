import { Buffer } from 'node:buffer'
import { createHash } from 'node:crypto'
import { crc32, inflateRawSync } from 'node:zlib'
import { MAX_REPLAY_BYTES } from '../../shared/constants/ir'
import { readLimitedBody, RequestBodyTooLarge } from '../../shared/utils/body_limit'

// gunzipSync accepts concatenated streams and zero padding. Enforce exactly
// one RFC 1952 member, including optional header fields and both trailer words.
function unpack(input: Uint8Array) {
  const b = Buffer.from(input.buffer, input.byteOffset, input.length)
  const flags = b[3]!
  if (b.length < 18 || b.readUInt16LE() !== 0x8b1f || b[2] !== 8 || flags & 0xe0) {
    throw new Error('Invalid gzip header')
  }
  const payloadEnd = b.length - 8
  let pos = 10
  if (flags & 4) {
    if (pos + 2 > payloadEnd) throw new Error('Invalid gzip header')
    pos += 2 + b.readUInt16LE(pos)
    if (pos >= payloadEnd) throw new Error('Invalid gzip header')
  }
  for (const flag of [8, 16]) {
    if (!(flags & flag)) continue
    const end = b.subarray(0, payloadEnd).indexOf(0, pos)
    if (end < 0 || end - pos > 65535) throw new Error('Invalid gzip header field')
    pos = end + 1
  }
  if (flags & 2) {
    if (pos + 2 >= payloadEnd) throw new Error('Invalid gzip header')
    if (b.readUInt16LE(pos) !== (crc32(b.subarray(0, pos)) & 0xffff))
      throw new Error('Invalid header CRC')
    pos += 2
  }
  if (pos >= payloadEnd) throw new Error('Invalid gzip header')
  const data = b.subarray(pos, payloadEnd)
  const { buffer, engine } = inflateRawSync(data, {
    info: true,
    maxOutputLength: MAX_REPLAY_BYTES,
  }) as unknown as {
    buffer: Buffer
    engine: { bytesWritten: number }
  }
  if (
    engine.bytesWritten !== data.length ||
    buffer.length !== b.readUInt32LE(b.length - 4) ||
    crc32(buffer) !== b.readUInt32LE(b.length - 8)
  )
    throw new Error('Invalid gzip trailer')
  return new Uint8Array(buffer)
}

function checkReplayFormat(bytes: Uint8Array, format: string) {
  if (!bytes.length || bytes.length > MAX_REPLAY_BYTES) throw new Error('Invalid replay length')
  const gzip = bytes[0] === 31 && bytes[1] === 139
  if (format !== (gzip ? 'bmz-replay-gzip-v1' : 'bmz-replay-v1'))
    throw new Error('Replay format mismatch')
  return gzip
}

export function validateReplayFile(bytes: Uint8Array, format: string) {
  const text = checkReplayFormat(bytes, format) ? unpack(bytes) : bytes
  if (!text.length) throw new Error('Empty replay')
  new TextDecoder('utf-8', { fatal: true }).decode(text)
}

interface ReplayStorage {
  format: string
  storageEncoding?: string | null
  storedSizeBytes?: number | null
  sizeBytes: number | null
  hash: string
}

export async function readReplayFile(
  stored: Blob,
  row: ReplayStorage,
  purpose: 'verify' | 'download' = 'verify',
) {
  // Only a complete read can establish corruption. Propagate transport
  // failures so a temporary outage cannot retire a verified generation.
  let input: Uint8Array<ArrayBuffer>
  try {
    input = await readLimitedBody(stored.stream(), String(stored.size), MAX_REPLAY_BYTES)
  } catch (error) {
    if (error instanceof RequestBodyTooLarge) return null
    throw error
  }
  if (input.length !== stored.size) throw new Error('Incomplete storage read')
  if (row.storedSizeBytes != null && row.storedSizeBytes !== input.length) return null
  const encoding = row.storageEncoding ?? 'identity'
  if (encoding !== 'identity' && !(encoding === 'gzip' && row.format === 'bmz-replay-v1'))
    throw new Error('Invalid replay storage encoding')
  let bytes: Uint8Array<ArrayBuffer>
  try {
    bytes = encoding === 'gzip' ? unpack(input) : input
    // PUT already checked the member and UTF-8. Downloads still bind the
    // restored file to its declared format, length and SHA-256.
    if (purpose === 'download') checkReplayFormat(bytes, row.format)
    else validateReplayFile(bytes, row.format)
  } catch {
    return null
  }
  const hash = createHash('sha256').update(bytes).digest('hex')
  return {
    bytes,
    hash,
    verified: hash === row.hash && (row.sizeBytes == null || bytes.length === row.sizeBytes),
  }
}
