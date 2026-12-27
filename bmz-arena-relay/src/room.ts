// The Durable Object of one room: connects the WebSockets, the storage and the alarm to
// `RoomCore`. WebSockets are accepted with the Hibernation API.

import { DurableObject } from 'cloudflare:workers'
import { type Attachment, type Effect, randomSecret, RoomCore } from './core'

export class ArenaRoom extends DurableObject<Env> {
  private core: RoomCore
  private ids = new Map<WebSocket, string>()
  private sockets = new Map<string, WebSocket>()
  private nextId = 0
  private alarmAt: number | undefined

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env)
    // Answered by the runtime without waking a hibernating object.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair('ping', 'pong'))
    this.core = new RoomCore(ctx.storage.kv)
    const now = Date.now()
    for (const ws of ctx.getWebSockets()) {
      this.core.restore(this.track(ws), ws.deserializeAttachment() as Attachment | null, now)
    }
  }

  async fetch(request: Request): Promise<Response> {
    if (request.headers.get('Upgrade')?.toLowerCase() !== 'websocket') {
      return this.create(request)
    }
    const [client, server] = Object.values(new WebSocketPair())
    this.guard(() => {
      const now = this.now()
      this.ctx.acceptWebSocket(server)
      this.apply(this.core.accept(this.track(server), now), now)
    })
    return new Response(null, { status: 101, webSocket: client })
  }

  webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): void {
    this.guard(() => {
      const now = this.now()
      const data = typeof message === 'string' ? message : null
      this.apply(this.core.message(this.idOf(ws, now), data, now), now)
    })
  }

  webSocketClose(ws: WebSocket): void {
    this.guard(() => {
      const now = this.now()
      const id = this.idOf(ws, now)
      this.apply(this.core.closed(id, now), now)
      // A socket that was dropped before has no close effect to forget it.
      this.ids.delete(ws)
      this.sockets.delete(id)
    })
  }

  webSocketError(ws: WebSocket): void {
    this.webSocketClose(ws)
  }

  alarm(): void {
    this.guard(() => {
      this.alarmAt = undefined
      const now = this.now()
      this.apply(this.core.tick(now), now)
    })
  }

  /** The time of an input. First tells the core what the runtime answered by itself. */
  private now(): number {
    const now = Date.now()
    for (const [ws, id] of this.ids) {
      const answered = this.ctx.getWebSocketAutoResponseTimestamp(ws)
      if (answered) this.core.seen(id, answered.getTime(), now)
    }
    return now
  }

  /**
   * After an exception the memory may be ahead of the storage, so the object is thrown away and
   * the next input builds it again from what was stored.
   */
  private guard(run: () => void): void {
    try {
      run()
    } catch (error) {
      this.ctx.abort(`arena room: ${error instanceof Error ? error.message : String(error)}`)
    }
  }

  /** `POST /rooms` of the Worker. */
  private async create(request: Request): Promise<Response> {
    const { room_id, capacity } = await request.json<{ room_id: string; capacity: number }>()
    const host_ticket = randomSecret()
    let created = false
    this.guard(() => {
      const now = this.now()
      const made = this.core.create(room_id, capacity, host_ticket, now)
      created = made.created
      this.apply(made.effects, now)
    })
    return created ? Response.json({ host_ticket }) : new Response('taken', { status: 409 })
  }

  private track(ws: WebSocket): string {
    const id = String(++this.nextId)
    this.ids.set(ws, id)
    this.sockets.set(id, ws)
    return id
  }

  private idOf(ws: WebSocket, now: number): string {
    const known = this.ids.get(ws)
    if (known !== undefined) return known
    const id = this.track(ws)
    this.core.restore(id, ws.deserializeAttachment() as Attachment | null, now)
    return id
  }

  private apply(effects: Effect[], now: number): void {
    // A failed send drops the seat, which adds effects to the queue.
    const queue = [...effects]
    for (let i = 0; i < queue.length; i++) {
      const effect = queue[i]
      const ws = this.sockets.get(effect.socket)
      if (!ws) continue
      if (effect.type === 'attach') {
        ws.serializeAttachment(effect.attachment)
      } else if (effect.type === 'send') {
        try {
          ws.send(effect.text)
        } catch {
          queue.push(...this.core.closed(effect.socket, now))
        }
      } else {
        try {
          ws.close(effect.code)
        } catch {
          // Already closed.
        }
        this.sockets.delete(effect.socket)
        this.ids.delete(ws)
      }
    }
    // Not awaited: the output gate holds the messages until the writes are done.
    const next = this.core.nextDeadline(now)
    if (next === null) {
      this.alarmAt = undefined
      void this.ctx.storage.deleteAlarm()
    } else if (next !== this.alarmAt) {
      this.alarmAt = next
      void this.ctx.storage.setAlarm(next)
    }
  }
}
