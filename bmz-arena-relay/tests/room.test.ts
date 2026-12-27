import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test'

mock.module('cloudflare:workers', () => import('./runtime'))
Object.assign(globalThis, { WebSocketRequestResponsePair: class {} })
const { ArenaRoom } = await import('../src/room')
import { join, send } from './harness'

const fail = () => {
  throw new Error('storage')
}
const socket = { deserializeAttachment: () => null, serializeAttachment() {}, close() {} } as any
const create = (capacity = 2) =>
  new Request('https://room/', {
    method: 'POST',
    body: JSON.stringify({ room_id: 'ABCD2345', capacity }),
  })

test.each<[string, (room: InstanceType<typeof ArenaRoom>) => unknown]>([
  ['fetch', (room) => room.fetch(create())],
  ['message', (room) => room.webSocketMessage(socket, 'x')],
  ['close', (room) => room.webSocketClose(socket)],
  ['error', (room) => room.webSocketError(socket)],
  ['alarm', (room) => room.alarm()],
])('an exception of the storage in %s throws the object away', async (_name, enter) => {
  const reasons: string[] = []
  const ctx = {
    setWebSocketAutoResponse() {},
    getWebSockets: () => [],
    getWebSocketAutoResponseTimestamp: () => null,
    abort: (reason: string) => reasons.push(reason),
    storage: {
      kv: { get: () => undefined, put: fail, delete: fail },
      setAlarm: fail,
      deleteAlarm: fail,
    },
  }
  await enter(new ArenaRoom(ctx as any, {} as Env))
  expect(reasons).toEqual(['arena room: storage'])
})

/** A WebSocket that records what is written to it. */
class FakeSocket {
  sent: string[] = []
  closedWith: number | undefined
  /** When the runtime last answered a `ping` of it, which the runtime does without the object. */
  answeredAt: Date | null = null
  failSend = false
  private attachment: unknown = null

  send(text: string) {
    if (this.failSend) throw new Error('connection gone')
    this.sent.push(text)
  }
  close(code: number) {
    this.closedWith = code
  }
  serializeAttachment(value: unknown) {
    this.attachment = structuredClone(value)
  }
  deserializeAttachment() {
    return this.attachment
  }
}

Object.assign(globalThis, {
  WebSocketPair: class {
    constructor() {
      Object.assign(this, { 0: new FakeSocket(), 1: new FakeSocket() })
    }
  },
})

/** The storage and the sockets the runtime holds for one room. */
function world() {
  const kv = new Map<string, string>()
  const open: FakeSocket[] = []
  const ctx = {
    setWebSocketAutoResponse() {},
    acceptWebSocket: (ws: FakeSocket) => open.push(ws),
    getWebSockets: () => open,
    getWebSocketAutoResponseTimestamp: (ws: FakeSocket) => ws.answeredAt,
    abort: (reason: string) => {
      throw new Error(reason)
    },
    storage: {
      kv: {
        get: (key: string) => {
          const value = kv.get(key)
          return value === undefined ? undefined : JSON.parse(value)
        },
        put: (key: string, value: unknown) => {
          kv.set(key, JSON.stringify(value))
        },
        delete: (key: string) => kv.delete(key),
      },
      setAlarm() {},
      deleteAlarm() {},
    },
  }
  /** A new object over the same storage, as after hibernation. */
  const make = () => new ArenaRoom(ctx as any, {} as Env)
  /** A new connection, accepted by the room. */
  const connect = async (room: InstanceType<typeof ArenaRoom>) => {
    await room.fetch(new Request('https://room/', { headers: { Upgrade: 'websocket' } }))
    return open.at(-1)! as unknown as FakeSocket & WebSocket
  }
  return { make, connect, open }
}

const frames = (ws: FakeSocket) => ws.sent.map((text) => JSON.parse(text))

/** Makes the room and returns the ticket its host enters with. */
async function makeRoom(room: InstanceType<typeof ArenaRoom>, capacity = 2): Promise<string> {
  const response = await room.fetch(create(capacity))
  return ((await response.json()) as { host_ticket: string }).host_ticket
}

describe('the object around the core', () => {
  let clock: number
  const realNow = Date.now

  beforeEach(() => {
    clock = 1_000_000
    Date.now = () => clock
  })
  afterEach(() => {
    Date.now = realNow
  })

  test.each([false, true])(
    'a connection that was closed is not taken back, though it sends again (rebuilt: %p)',
    async (rebuild) => {
      const { make, connect } = world()
      const room = make()
      const ticket = await makeRoom(room)
      const ws = await connect(room)
      clock += 10_000
      room.alarm()
      expect(ws.closedWith).toBe(4000)
      // The runtime still lists the closed socket while it closes; what it sends is refused.
      const again = rebuild ? make() : room
      again.webSocketMessage(ws, join(ticket))
      expect(ws.sent).toEqual([])
    },
  )

  test('a send that fails drops that seat, the others get the message and then its down', async () => {
    const { make, connect } = world()
    const room = make()
    const ticket = await makeRoom(room, 3)
    const host = await connect(room)
    room.webSocketMessage(host, join(ticket, 'host'))
    const guest = await connect(room)
    room.webSocketMessage(guest, join(null, 'guest'))
    const third = await connect(room)
    room.webSocketMessage(third, join(null, 'third'))

    guest.failSend = true
    room.webSocketMessage(host, send('all', '{}'))
    expect(frames(third).slice(-2)).toEqual([
      { type: 'msg', from: 1, conn: 1, body: {} },
      { type: 'down', seat: 2 },
    ])
    expect(guest.closedWith).toBe(1000)
  })

  test('the alarm reads the answers to pings: a connection that only pings is kept', async () => {
    const { make, connect } = world()
    const room = make()
    const ticket = await makeRoom(room)
    const host = await connect(room)
    room.webSocketMessage(host, join(ticket, 'host'))
    const guest = await connect(room)
    room.webSocketMessage(guest, join(null, 'guest'))

    for (let i = 0; i < 3; i++) {
      clock += 4_000
      host.answeredAt = new Date(clock)
      room.alarm()
    }
    expect(guest.closedWith).toBe(4009)
    expect(host.closedWith).toBeUndefined()
  })

  test.each([false, true])(
    'a clock that goes back does not keep a connection that fell silent (rebuilt: %p)',
    async (rebuild) => {
      const { make, connect } = world()
      let room = make()
      const ticket = await makeRoom(room)
      const host = await connect(room)
      room.webSocketMessage(host, join(ticket, 'host'))
      const guest = await connect(room)
      room.webSocketMessage(guest, join(null, 'guest'))
      clock += 60_000
      host.answeredAt = guest.answeredAt = new Date(clock)
      room.alarm()

      clock -= 10_000
      room.webSocketMessage(host, send('all', '{}'))
      for (let i = 0; i < 2; i++) {
        clock += 5_000
        host.answeredAt = new Date(clock)
        if (rebuild) room = make()
        room.alarm()
      }
      expect(guest.closedWith).toBe(4009)
      expect(frames(host).at(-1)).toEqual({ type: 'down', seat: 2 })
      expect(host.closedWith).toBeUndefined()
    },
  )

  // The memory is made anew right after, so what is not sent with the answer would be lost.
  test.each([
    ['guest', { type: 'left', seat: 2 }],
    ['host', { type: 'closed', reason: 'host_lost' }],
  ])('a refused creation still tells that the seat of the %s ran out', async (gone, notice) => {
    const { make, connect } = world()
    const room = make()
    const ticket = await makeRoom(room)
    const host = await connect(room)
    room.webSocketMessage(host, join(ticket, 'host'))
    const guest = await connect(room)
    room.webSocketMessage(guest, join(null, 'guest'))
    const [lost, stays] = gone === 'host' ? [host, guest] : [guest, host]
    room.webSocketClose(lost)

    clock += 30_000
    const response = await room.fetch(create())
    expect(response.status).toBe(409)
    expect(frames(stays).at(-1)).toEqual(notice)
    expect(stays.closedWith).toBe(gone === 'host' ? 1000 : undefined)
    make().alarm()
    expect(frames(stays).filter(({ type }) => type === notice.type)).toHaveLength(1)
  })
})
