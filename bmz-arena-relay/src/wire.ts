// Reads `ToRelay` frames and writes `FromRelay` frames. The `body` of a `send` holds 64-bit
// integers that `JSON.parse` would change, so what is forwarded is never the result of a parse:
// it is cut out of the received text and put into the `msg` as it is. The output matches
// `serde_json` of `crates/bmz-arena-proto/src/relay.rs` byte for byte.

import { MAX_BODY_DEPTH, MAX_JOIN_NAME_CHARS } from './limits'

export type Recipient = 'all' | { seat: number }

export type Frame =
  | { type: 'join'; room: string; name: string; protocol: number; ticket: string | null }
  | { type: 'resume'; room: string; seat: number; token: string }
  | { type: 'send'; to: Recipient; rawBody: string }
  | { type: 'leave' }
  /** A `type` this relay does not know: ignored. */
  | { type: 'unknown' }
  /** Breaks the protocol. */
  | { type: 'invalid' }

export interface SeatInfo {
  seat: number
  name: string
  conn: number
  membership_id: number
  down_ms: number | null
  lapsed_conn?: number
}

export interface Welcome {
  seat: number
  conn: number
  membership_id: number
  token: string
  host: number
  capacity: number
  resumed: boolean
  seats: SeatInfo[]
}

export type CloseReason =
  | 'left'
  | 'host_left'
  | 'host_lost'
  | 'kicked'
  | 'resume_refused'
  | 'full'
  | 'not_found'
  | 'version_mismatch'
  | 'relay_error'

const SEND_START = '{"type":"send",'
const SEND_PREFIX = /^\{"type":"send","to":(?:"all"|\{"seat":(0|[1-9]\d{0,2})\}),"body":/
const INVALID: Frame = { type: 'invalid' }

/**
 * Whether `text` is exactly one object, nested no deeper than `MAX_BODY_DEPTH`, judged by its
 * brackets and strings only.
 */
export function isSingleObject(text: string): boolean {
  if (text[0] !== '{') return false
  const open: string[] = []
  let inString = false
  for (let i = 0; i < text.length; i++) {
    const c = text[i]
    if (inString) {
      if (c === '\\') i++
      else if (c === '"') inString = false
    } else if (c === '"') {
      inString = true
    } else if (c === '{' || c === '[') {
      open.push(c === '{' ? '}' : ']')
      if (open.length > MAX_BODY_DEPTH) return false
    } else if (c === '}' || c === ']') {
      if (open.pop() !== c) return false
      if (open.length === 0) return i === text.length - 1
    }
  }
  return false
}

/**
 * Whether the receiver can read `value`: no number out of range and no lone surrogate. A repeated
 * `type` and missing fields are not looked at here; the receiver drops such a message.
 */
function isReadable(value: unknown): boolean {
  if (typeof value === 'number') return Number.isFinite(value)
  if (typeof value === 'string') return value.isWellFormed()
  if (typeof value !== 'object' || value === null) return true
  return Object.entries(value).every(([key, item]) => key.isWellFormed() && isReadable(item))
}

/** Checks a body without changing it. The depth is bounded first. */
function isValidBody(rawBody: string): boolean {
  if (!isSingleObject(rawBody)) return false
  try {
    return isReadable(JSON.parse(rawBody))
  } catch {
    return false
  }
}

function parseSend(text: string): Frame {
  const match = SEND_PREFIX.exec(text)
  if (!match || !text.endsWith('}')) return INVALID
  const rawBody = text.slice(match[0].length, -1)
  if (!isValidBody(rawBody)) return INVALID
  if (match[1] === undefined) return { type: 'send', to: 'all', rawBody }
  const seat = Number(match[1])
  return seat > 255 ? INVALID : { type: 'send', to: { seat }, rawBody }
}

function isTooLong(name: string): boolean {
  // A character is at most two UTF-16 units, so a huge name is not split up to be counted.
  if (name.length <= MAX_JOIN_NAME_CHARS) return false
  return name.length > 2 * MAX_JOIN_NAME_CHARS || [...name].length > MAX_JOIN_NAME_CHARS
}

function isInteger(value: unknown, max: number): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= max
}

export function parseFrame(text: string): Frame {
  if (text.startsWith(SEND_START)) return parseSend(text)
  let value: unknown
  try {
    value = JSON.parse(text)
  } catch {
    return INVALID
  }
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return INVALID
  const frame = value as Record<string, unknown>
  const { type, room, name, protocol, ticket = null, seat, token } = frame
  switch (type) {
    case 'join':
      if (typeof room !== 'string' || typeof name !== 'string') return INVALID
      if (isTooLong(name)) return INVALID
      if (!isInteger(protocol, 0xffff_ffff)) return INVALID
      if (ticket !== null && typeof ticket !== 'string') return INVALID
      return { type, room, name, protocol, ticket }
    case 'resume':
      if (typeof room !== 'string' || typeof token !== 'string') return INVALID
      if (!isInteger(seat, 255)) return INVALID
      return { type, room, seat, token }
    case 'leave':
      return { type }
    // A `send` has to start as `parseSend` expects.
    case 'send':
      return INVALID
    default:
      return typeof type === 'string' ? { type: 'unknown' } : INVALID
  }
}

// The objects are built field by field: the order of the keys is the order of the Rust fields.

export function welcomeText(w: Welcome): string {
  return JSON.stringify({
    type: 'welcome',
    seat: w.seat,
    conn: w.conn,
    membership_id: w.membership_id,
    token: w.token,
    host: w.host,
    capacity: w.capacity,
    resumed: w.resumed,
    seats: w.seats.map((s) => ({
      seat: s.seat,
      name: s.name,
      conn: s.conn,
      membership_id: s.membership_id,
      down_ms: s.down_ms,
      lapsed_conn: s.lapsed_conn,
    })),
  })
}

export function joinedText(seat: number, name: string, conn: number, membershipId: number): string {
  return JSON.stringify({ type: 'joined', seat, name, conn, membership_id: membershipId })
}

export function leftText(seat: number): string {
  return JSON.stringify({ type: 'left', seat })
}

export function downText(seat: number): string {
  return JSON.stringify({ type: 'down', seat })
}

export function upText(seat: number, conn: number): string {
  return JSON.stringify({ type: 'up', seat, conn })
}

export function msgText(from: number, conn: number, rawBody: string): string {
  return `{"type":"msg","from":${from},"conn":${conn},"body":${rawBody}}`
}

export function closedText(reason: CloseReason): string {
  return JSON.stringify({ type: 'closed', reason })
}
