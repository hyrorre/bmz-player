// The state of one room, without any Cloudflare type. Every operation takes the time and returns
// what to do with the sockets; `room.ts` carries it out. It behaves like the model of the relay
// that `bmz-arena`'s `Session` is tested against (`crates/bmz-arena/tests/common/mod.rs`, `Net`).
//
// Nothing here is asynchronous, so what one input causes is written and sent before the next
// input is looked at. That keeps the order of the messages and of the notices.

import { Buffer } from 'node:buffer'
import { createHash } from 'node:crypto'
import { checkTicket } from './guard'
import * as limits from './limits'
import {
  type CloseReason,
  closedText,
  downText,
  type Frame,
  joinedText,
  leftText,
  msgText,
  parseFrame,
  type SeatInfo,
  upText,
  welcomeText,
} from './wire'

export interface StoredRoom {
  room_id: string
  capacity: number
  created_at_ms: number
  /** Present until the host has entered. */
  host_ticket_hash?: string
  next_conn: number
  next_membership: number
  closed?: { reason: CloseReason; at_ms: number }
}

export interface StoredSeat {
  name: string
  membership_id: number
  conn: number
  token_hash: string
  down_since_ms?: number
  lapsed_conn?: number
}

/** The synchronous key-value storage of a SQLite Durable Object (`ctx.storage.kv`). */
export interface Store {
  get<T>(key: string): T | undefined
  put<T>(key: string, value: T): void
  delete(key: string): unknown
}

/** What survives hibernation with a socket. */
export type Attachment =
  | { pending: true; accepted_at_ms: number; stale_pong?: StalePong }
  | { seat: number; conn: number; connected_at_ms: number; stale_pong?: StalePong }
  | { closed: true }

/**
 * A `ping` answer of the runtime that lay ahead of the clock: it was given before the clock went
 * back. The runtime keeps naming it until the next `ping`, so it is remembered and never counts,
 * not even once the clock has caught up with it.
 */
export interface StalePong {
  at_ms: number
  /** When it was found. The silence of the connection is counted from here. */
  found_at_ms: number
}

export type Effect =
  | { type: 'send'; socket: string; text: string }
  | { type: 'close'; socket: string; code: number }
  | { type: 'attach'; socket: string; attachment: Attachment }

interface Socket {
  attachment: Exclude<Attachment, { closed: true }>
  /**
   * Kept in memory only, as are the rate limits. After hibernation it starts again from the time
   * the connection entered, or from the runtime's last `ping` answer if that is later (`seen`).
   * After the clock went back it starts from when that was found (`StalePong`).
   */
  lastSeen: number
  messages: number
  bytes: number
  refilledAt: number
}

const HOST = 1
const ROOM_KEY = 'room'
const seatKey = (seat: number) => `seat:${seat}`

export function hashSecret(secret: string): string {
  return createHash('sha256').update(secret).digest('hex')
}

export function randomSecret(): string {
  return Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString('hex')
}

/** Trimmed as Rust's `str::trim`, cut to 32 characters, and never a lone surrogate. */
export function cleanName(name: string, seat: number): string {
  // From the ends one character at a time: a `+$` pattern takes quadratic time on a long run of
  // spaces that is not at the end. Every white space character is one UTF-16 unit.
  const space = /^\p{White_Space}$/u
  let start = 0
  let end = name.length
  while (start < end && space.test(name[start])) start++
  while (end > start && space.test(name[end - 1])) end--
  const trimmed = name.slice(start, end).replace(/\p{Surrogate}/gu, '\uFFFD')
  return [...trimmed].slice(0, limits.NAME_MAX_CHARS).join('') || `player${seat}`
}

/** Whether a connection that has not entered took too long to do so. */
function joinExpired(attachment: Socket['attachment'], now: number): boolean {
  return 'pending' in attachment && now >= attachment.accepted_at_ms + limits.JOIN_WAIT_MS
}

export class RoomCore {
  private room: StoredRoom | undefined
  private seats = new Map<number, StoredSeat>()
  private sockets = new Map<string, Socket>()
  /** The socket of each seat that is connected. */
  private bySeat = new Map<number, string>()
  private sweepAt: number | undefined
  private effects: Effect[] = []

  constructor(private store: Store) {
    this.room = store.get<StoredRoom>(ROOM_KEY)
    for (let seat = 1; seat <= limits.MAX_CAPACITY; seat++) {
      const stored = store.get<StoredSeat>(seatKey(seat))
      if (stored) this.seats.set(seat, stored)
    }
  }

  /** Takes back a socket that outlived the memory of the room (hibernation). */
  restore(socket: string, attachment: Attachment | null, now: number): void {
    if (!attachment || 'closed' in attachment) return
    if ('seat' in attachment) {
      const seat = this.seats.get(attachment.seat)
      if (!seat || seat.conn !== attachment.conn || seat.down_since_ms !== undefined) return
      this.bySeat.set(attachment.seat, socket)
    }
    const since = 'seat' in attachment ? attachment.connected_at_ms : attachment.accepted_at_ms
    const lastSeen = Math.max(since, attachment.stale_pong?.found_at_ms ?? since)
    this.sockets.set(socket, this.socket(attachment, lastSeen, now))
  }

  /** The effects are those of the deadlines that were due, whether the room is made or not. */
  create(
    roomId: string,
    capacity: number,
    hostTicket: string,
    now: number,
  ): { created: boolean; effects: Effect[] } {
    this.expire(now)
    if (this.room) return { created: false, effects: this.take() }
    this.room = {
      room_id: roomId,
      capacity,
      created_at_ms: now,
      host_ticket_hash: hashSecret(hostTicket),
      next_conn: 0,
      next_membership: 0,
    }
    this.saveRoom()
    return { created: true, effects: this.take() }
  }

  /**
   * A new connection. It is never turned away: silent connections could otherwise keep a device
   * from resuming. The oldest of those that have not entered makes room.
   */
  accept(socket: string, now: number): Effect[] {
    this.expire(now)
    const pending = [...this.sockets]
      .flatMap(([id, { attachment }]) =>
        'pending' in attachment ? [{ id, at: attachment.accepted_at_ms }] : [],
      )
      .sort((a, b) => a.at - b.at)
    for (const { id } of pending.slice(0, Math.max(0, pending.length - limits.MAX_PENDING + 1))) {
      this.drop(id, limits.CLOSE_NO_JOIN, now)
    }
    const attachment = { pending: true, accepted_at_ms: now } as const
    this.sockets.set(socket, this.socket(attachment, now, now))
    this.effects.push({ type: 'attach', socket, attachment })
    return this.take()
  }

  /** A frame arrived. `data` is `null` for a binary one. */
  message(socket: string, data: string | null, now: number): Effect[] {
    this.expire(now)
    const entry = this.sockets.get(socket)
    if (!entry) {
      // Dropped before: an older connection delivers nothing.
      this.effects.push({ type: 'close', socket, code: limits.CLOSE_REPLACED })
      return this.take()
    }
    if (joinExpired(entry.attachment, now)) {
      // The alarm may run late.
      this.drop(socket, limits.CLOSE_NO_JOIN, now)
      return this.take()
    }
    entry.lastSeen = now
    if (data === null) {
      this.drop(socket, limits.CLOSE_VIOLATION, now)
    } else if (!this.withinLimits(entry, Buffer.byteLength(data), now)) {
      this.drop(socket, limits.CLOSE_OVER_LIMIT, now)
    } else {
      this.frame(socket, entry, parseFrame(data), now)
    }
    return this.take()
  }

  /** The connection is gone: closed, failed, or a send to it threw. */
  closed(socket: string, now: number): Effect[] {
    this.expire(now)
    this.drop(socket, limits.CLOSE_NORMAL, now)
    return this.take()
  }

  /**
   * The runtime last answered a `ping` of the socket at `at`. Told before every input, so that a
   * clock that went back is noticed at the first one. Its effects come with those of the input.
   */
  seen(socket: string, at: number, now: number): void {
    const entry = this.sockets.get(socket)
    if (!entry || entry.attachment.stale_pong?.at_ms === at) return
    const ahead = at > now
    entry.lastSeen = ahead ? now : Math.max(entry.lastSeen, at)
    // A newer answer replaces the stale one for good. Kept, it would match a later answer that
    // happens to carry the same time.
    if (!ahead && !entry.attachment.stale_pong) return
    const stale_pong = ahead ? { at_ms: at, found_at_ms: now } : undefined
    entry.attachment = { ...entry.attachment, stale_pong }
    this.effects.push({ type: 'attach', socket, attachment: entry.attachment })
  }

  /** Does everything that is due (the alarm). */
  tick(now: number): Effect[] {
    this.expire(now)
    for (const [socket, { attachment, lastSeen }] of [...this.sockets]) {
      if (joinExpired(attachment, now)) {
        this.drop(socket, limits.CLOSE_NO_JOIN, now)
      } else if (!('pending' in attachment) && now >= lastSeen + limits.IDLE_MS) {
        this.drop(socket, limits.CLOSE_IDLE, now)
      }
    }
    this.sweepAt = this.sockets.size > 0 ? now + limits.SWEEP_MS : undefined
    return this.take()
  }

  /** When `tick` has to run next, or `null` when nothing waits. */
  nextDeadline(now: number): number | null {
    const times: number[] = []
    if (this.sockets.size > 0) {
      // Also set anew when the clock went back, which would leave it far ahead.
      if (this.sweepAt === undefined || this.sweepAt > now + limits.SWEEP_MS) {
        this.sweepAt = now + limits.SWEEP_MS
      }
      times.push(this.sweepAt)
    } else {
      this.sweepAt = undefined
    }
    for (const { attachment } of this.sockets.values()) {
      if ('pending' in attachment) times.push(attachment.accepted_at_ms + limits.JOIN_WAIT_MS)
    }
    for (const { down_since_ms } of this.seats.values()) {
      if (down_since_ms !== undefined) times.push(down_since_ms + limits.HOLD_MS)
    }
    if (this.room?.closed) times.push(this.room.closed.at_ms + limits.CLOSED_KEEP_MS)
    else if (this.room?.host_ticket_hash !== undefined) {
      times.push(this.room.created_at_ms + limits.EMPTY_ROOM_MS)
    }
    return times.length > 0 ? Math.min(...times) : null
  }

  private socket(attachment: Socket['attachment'], lastSeen: number, now: number): Socket {
    return {
      attachment,
      lastSeen,
      messages: limits.MESSAGES_BURST,
      bytes: limits.BYTES_BURST,
      refilledAt: now,
    }
  }

  private take(): Effect[] {
    const effects = this.effects
    this.effects = []
    return effects
  }

  private withinLimits(entry: Socket, size: number, now: number): boolean {
    const seconds = Math.max(0, now - entry.refilledAt) / 1000
    entry.refilledAt = now
    entry.messages = Math.min(
      limits.MESSAGES_BURST,
      entry.messages + seconds * limits.MESSAGES_PER_SEC,
    )
    entry.bytes = Math.min(limits.BYTES_BURST, entry.bytes + seconds * limits.BYTES_PER_SEC)
    entry.messages -= 1
    entry.bytes -= size
    return size <= limits.MAX_FRAME_BYTES && entry.messages >= 0 && entry.bytes >= 0
  }

  /**
   * A time that lies ahead of the clock was written before the clock went back. It is taken as
   * now, so that no deadline waits for the clock to catch up.
   */
  private clampTimes(now: number): void {
    const room = this.room
    if (room) {
      const ahead = room.created_at_ms > now || (room.closed?.at_ms ?? now) > now
      room.created_at_ms = Math.min(room.created_at_ms, now)
      if (room.closed) room.closed.at_ms = Math.min(room.closed.at_ms, now)
      if (ahead) this.saveRoom()
    }
    for (const [seat, stored] of this.seats) {
      if (stored.down_since_ms !== undefined && stored.down_since_ms > now) {
        stored.down_since_ms = now
        this.store.put(seatKey(seat), stored)
      }
    }
    for (const [socket, entry] of this.sockets) {
      entry.lastSeen = Math.min(entry.lastSeen, now)
      const { attachment } = entry
      const since = 'seat' in attachment ? attachment.connected_at_ms : attachment.accepted_at_ms
      const stale = attachment.stale_pong
      if (since <= now && (stale?.found_at_ms ?? now) <= now) continue
      const stale_pong = stale && { ...stale, found_at_ms: Math.min(stale.found_at_ms, now) }
      entry.attachment =
        'seat' in attachment
          ? { ...attachment, connected_at_ms: Math.min(since, now), stale_pong }
          : { ...attachment, accepted_at_ms: Math.min(since, now), stale_pong }
      this.effects.push({ type: 'attach', socket, attachment: entry.attachment })
    }
  }

  /** The deadlines of the stored state, which are met before any input is looked at. */
  private expire(now: number): void {
    this.clampTimes(now)
    // A seat that is up without a socket lost it while the room was not in memory.
    for (const [seat, stored] of this.seats) {
      if (stored.down_since_ms === undefined && !this.bySeat.has(seat)) this.markDown(seat, now)
    }
    const expired = [...this.seats]
      .flatMap(([seat, { down_since_ms }]) =>
        down_since_ms !== undefined && now >= down_since_ms + limits.HOLD_MS
          ? [{ seat, since: down_since_ms }]
          : [],
      )
      .sort((a, b) => a.since - b.since || a.seat - b.seat)
    for (const { seat } of expired) {
      if (!this.seats.has(seat)) continue
      if (seat === HOST) {
        this.closeRoom('host_lost', now)
      } else {
        this.removeSeat(seat)
        this.broadcast(seat, leftText(seat))
      }
    }
    const room = this.room
    if (!room) return
    const forget = room.closed
      ? now >= room.closed.at_ms + limits.CLOSED_KEEP_MS
      : room.host_ticket_hash !== undefined && now >= room.created_at_ms + limits.EMPTY_ROOM_MS
    if (forget) {
      this.store.delete(ROOM_KEY)
      this.room = undefined
    }
  }

  private frame(socket: string, entry: Socket, frame: Frame, now: number): void {
    const { attachment } = entry
    if (frame.type === 'unknown') return
    if ('pending' in attachment) {
      if (frame.type === 'join') return this.join(socket, entry, frame)
      if (frame.type === 'resume') return this.resume(socket, entry, frame, now)
    } else {
      if (this.seats.get(attachment.seat)?.conn !== attachment.conn) {
        return this.drop(socket, limits.CLOSE_REPLACED, now)
      }
      if (frame.type === 'send') {
        const text = msgText(attachment.seat, attachment.conn, frame.rawBody)
        if (frame.to === 'all') return this.broadcast(attachment.seat, text)
        const target = this.bySeat.get(frame.to.seat)
        if (target !== undefined) this.send(target, text)
        return
      }
      if (frame.type === 'leave') return this.leave(socket, attachment.seat, now)
    }
    this.drop(socket, limits.CLOSE_VIOLATION, now)
  }

  private join(socket: string, entry: Socket, frame: Extract<Frame, { type: 'join' }>): void {
    const room = this.room
    if (!room || room.closed || frame.room !== room.room_id) {
      return this.refuse(socket, 'not_found')
    }
    // Until the host is there, only the holder of the host's ticket gets an answer.
    const asHost = room.host_ticket_hash !== undefined
    if (asHost && (frame.ticket === null || hashSecret(frame.ticket) !== room.host_ticket_hash)) {
      return this.refuse(socket, 'not_found')
    }
    if (frame.protocol !== limits.PROTOCOL) return this.refuse(socket, 'version_mismatch')
    if (!asHost && !checkTicket(frame.ticket)) return this.refuse(socket, 'not_found')
    let seat = HOST
    while (this.seats.has(seat)) seat++
    if (seat > room.capacity) return this.refuse(socket, 'full')

    delete room.host_ticket_hash
    const token = randomSecret()
    const stored: StoredSeat = {
      name: cleanName(frame.name, seat),
      membership_id: ++room.next_membership,
      conn: ++room.next_conn,
      token_hash: hashSecret(token),
    }
    this.saveRoom()
    this.enter(socket, entry, seat, stored)
    this.welcome(socket, seat, token, false)
    this.broadcast(seat, joinedText(seat, stored.name, stored.conn, stored.membership_id))
  }

  private resume(
    socket: string,
    entry: Socket,
    frame: Extract<Frame, { type: 'resume' }>,
    now: number,
  ): void {
    const room = this.room
    if (!room || frame.room !== room.room_id) return this.refuse(socket, 'not_found')
    if (room.closed) return this.refuse(socket, room.closed.reason)
    const stored = this.seats.get(frame.seat)
    if (!stored || hashSecret(frame.token) !== stored.token_hash) {
      return this.refuse(socket, 'resume_refused')
    }
    // The relay still took the old connection as up: it drops first, and the others are told.
    const old = this.bySeat.get(frame.seat)
    if (old !== undefined) this.drop(old, limits.CLOSE_REPLACED, now)
    if (now - (stored.down_since_ms ?? now) >= limits.PLAY_RESUME_MS) {
      stored.lapsed_conn = stored.conn
    }
    stored.conn = ++room.next_conn
    delete stored.down_since_ms
    this.saveRoom()
    this.enter(socket, entry, frame.seat, stored)
    this.welcome(socket, frame.seat, frame.token, true)
    this.broadcast(frame.seat, upText(frame.seat, stored.conn))
  }

  private leave(socket: string, seat: number, now: number): void {
    this.forget(socket, limits.CLOSE_NORMAL)
    this.bySeat.delete(seat)
    if (seat === HOST) {
      this.closeRoom('host_left', now)
    } else {
      this.removeSeat(seat)
      this.broadcast(seat, leftText(seat))
    }
  }

  private enter(socket: string, entry: Socket, seat: number, stored: StoredSeat): void {
    this.seats.set(seat, stored)
    this.store.put(seatKey(seat), stored)
    // `lastSeen` is the time of the frame that enters.
    const { stale_pong } = entry.attachment
    entry.attachment = { seat, conn: stored.conn, connected_at_ms: entry.lastSeen, stale_pong }
    this.bySeat.set(seat, socket)
    this.effects.push({ type: 'attach', socket, attachment: entry.attachment })
  }

  private welcome(socket: string, seat: number, token: string, resumed: boolean): void {
    const room = this.room!
    const me = this.seats.get(seat)!
    const now = this.sockets.get(socket)!.lastSeen
    const others: SeatInfo[] = [...this.seats]
      .filter(([other]) => other !== seat)
      .sort(([a], [b]) => a - b)
      .map(([other, s]) => ({
        seat: other,
        name: s.name,
        conn: s.conn,
        membership_id: s.membership_id,
        down_ms: s.down_since_ms === undefined ? null : Math.max(0, now - s.down_since_ms),
        lapsed_conn: s.lapsed_conn,
      }))
    this.send(
      socket,
      welcomeText({
        seat,
        conn: me.conn,
        membership_id: me.membership_id,
        token,
        host: HOST,
        capacity: room.capacity,
        resumed,
        seats: others,
      }),
    )
  }

  private refuse(socket: string, reason: CloseReason): void {
    this.send(socket, closedText(reason))
    this.forget(socket, limits.CLOSE_NORMAL)
  }

  /** Closes a socket and takes no more of it. */
  private forget(socket: string, code: number): void {
    this.sockets.delete(socket)
    this.effects.push({ type: 'attach', socket, attachment: { closed: true } })
    this.effects.push({ type: 'close', socket, code })
  }

  /** A connection dropped. A seat it held is kept for `HOLD_MS`. */
  private drop(socket: string, code: number, now: number): void {
    const entry = this.sockets.get(socket)
    if (!entry) return
    this.forget(socket, code)
    const { attachment } = entry
    if ('seat' in attachment && this.bySeat.get(attachment.seat) === socket) {
      this.bySeat.delete(attachment.seat)
      this.markDown(attachment.seat, now)
    }
  }

  private markDown(seat: number, now: number): void {
    const stored = this.seats.get(seat)
    if (!stored || stored.down_since_ms !== undefined) return
    stored.down_since_ms = now
    this.store.put(seatKey(seat), stored)
    this.broadcast(seat, downText(seat))
  }

  private removeSeat(seat: number): void {
    this.seats.delete(seat)
    this.store.delete(seatKey(seat))
  }

  private closeRoom(reason: CloseReason, now: number): void {
    for (const seat of [...this.seats.keys()]) {
      const socket = this.bySeat.get(seat)
      if (socket !== undefined) this.refuse(socket, reason)
      this.removeSeat(seat)
    }
    this.bySeat.clear()
    if (!this.room) return
    delete this.room.host_ticket_hash
    this.room.closed = { reason, at_ms: now }
    this.saveRoom()
  }

  private send(socket: string, text: string): void {
    this.effects.push({ type: 'send', socket, text })
  }

  /** To every connected seat but `except`. */
  private broadcast(except: number, text: string): void {
    for (const [seat, socket] of this.bySeat) if (seat !== except) this.send(socket, text)
  }

  private saveRoom(): void {
    this.store.put(ROOM_KEY, this.room)
  }
}
