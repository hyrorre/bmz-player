// A `RoomCore` with a fake clock and a map as its storage, and sockets that only record.

import { type Attachment, type Effect, RoomCore, type Store } from '../src/core'
import type { Recipient, Welcome } from '../src/wire'

export const ROOM = 'ABCD2345'
export const TICKET = 'host-ticket'

export function send(to: Recipient, body: string): string {
  return `{"type":"send","to":${JSON.stringify(to)},"body":${body}}`
}

export function join(ticket: string | null = null, name = 'n', protocol = 2): string {
  return JSON.stringify({ type: 'join', room: ROOM, name, protocol, ticket })
}

export function resume(seat: number, token: string): string {
  return JSON.stringify({ type: 'resume', room: ROOM, seat, token })
}

export interface Peer {
  socket: string
  welcome: Welcome
}

export class Harness {
  now = 1_000_000
  writes = 0
  values = new Map<string, string>()
  core: RoomCore
  private attachments = new Map<string, Attachment>()
  private sent = new Map<string, string[]>()
  private codes = new Map<string, number>()
  /** The runtime keeps the time of its last `ping` answer with the socket. */
  private answered = new Map<string, number>()
  private nextSocket = 0

  readonly store: Store = {
    get: <T>(key: string): T | undefined => {
      const value = this.values.get(key)
      return value === undefined ? undefined : (JSON.parse(value) as T)
    },
    put: (key, value) => {
      this.writes++
      this.values.set(key, JSON.stringify(value))
    },
    delete: (key) => this.values.delete(key),
  }

  /** `rebuild`: make the room anew from the storage before every input, as after hibernation. */
  constructor(
    capacity: number | null = 2,
    private rebuild = false,
  ) {
    this.core = new RoomCore(this.store)
    if (capacity !== null) this.create(capacity, TICKET)
  }

  create(capacity: number, ticket: string): boolean {
    const { created, effects } = this.ready().create(ROOM, capacity, ticket, this.now)
    this.apply(effects)
    return created
  }

  /** The room as `room.ts` has it at an input: told of the `ping` answers first. */
  private ready(): RoomCore {
    if (this.rebuild) {
      this.core = new RoomCore(this.store)
      for (const [socket, attachment] of this.attachments) {
        this.core.restore(socket, attachment, this.now)
      }
    }
    for (const [socket, at] of this.answered) this.core.seen(socket, at, this.now)
    return this.core
  }

  private apply(effects: Effect[]): void {
    for (const effect of effects) {
      if (effect.type === 'attach') {
        this.attachments.set(effect.socket, structuredClone(effect.attachment))
      } else if (effect.type === 'send') {
        this.sent.set(effect.socket, [...this.texts(effect.socket), effect.text])
      } else {
        this.codes.set(effect.socket, effect.code)
        this.attachments.delete(effect.socket)
      }
    }
  }

  accept(): string {
    const socket = `s${++this.nextSocket}`
    this.apply(this.ready().accept(socket, this.now))
    return socket
  }

  message(socket: string, data: string | null): void {
    this.apply(this.ready().message(socket, data, this.now))
  }

  disconnect(socket: string): void {
    this.apply(this.ready().closed(socket, this.now))
  }

  /** The runtime answers a `ping`, without the room. */
  seen(socket: string): void {
    this.answered.set(socket, this.now)
  }

  /** Moves the clock and runs the alarm. */
  advance(ms: number): void {
    this.now += ms
    this.apply(this.ready().tick(this.now))
  }

  texts(socket: string): string[] {
    return this.sent.get(socket) ?? []
  }

  frames(socket: string): any[] {
    return this.texts(socket).map((text) => JSON.parse(text))
  }

  last(socket: string): any {
    return this.frames(socket).at(-1)
  }

  closeCode(socket: string): number | undefined {
    return this.codes.get(socket)
  }

  /** A new connection that sends `text`. */
  open(text: string): string {
    const socket = this.accept()
    this.message(socket, text)
    return socket
  }

  enter(text: string): Peer {
    const socket = this.open(text)
    const welcome = this.last(socket)
    if (welcome?.type !== 'welcome') throw new Error(`no welcome: ${JSON.stringify(welcome)}`)
    return { socket, welcome }
  }

  host(): Peer {
    return this.enter(join(TICKET, 'host'))
  }

  guest(name = 'guest'): Peer {
    return this.enter(join(null, name))
  }

  pair(): { host: Peer; guest: Peer } {
    return { host: this.host(), guest: this.guest() }
  }

  back(peer: Peer): Peer {
    return this.enter(resume(peer.welcome.seat, peer.welcome.token))
  }
}
