import { describe, expect, test } from 'bun:test'
import { cleanName, RoomCore } from '../src/core'
import { Harness, join, resume, ROOM, send, TICKET } from './harness'

const closed = (reason: string) => ({ type: 'closed', reason })

// Every case runs twice: with the room kept in memory, and made anew from the storage before each
// input (hibernation).
describe.each([false, true])('rebuilt before every input: %p', (rebuild) => {
  const room = (capacity = 2) => new Harness(capacity, rebuild)

  test('join: welcome to the one, joined to the others', () => {
    const r = room()
    const { host, guest } = r.pair()
    expect(host.welcome).toMatchObject({ seat: 1, host: 1, capacity: 2, resumed: false, seats: [] })
    expect(guest.welcome).toMatchObject({ seat: 2, host: 1, resumed: false })
    expect(guest.welcome.seats).toEqual([
      {
        seat: 1,
        name: 'host',
        conn: host.welcome.conn,
        membership_id: host.welcome.membership_id,
        down_ms: null,
      },
    ])
    expect(r.last(host.socket)).toEqual({
      type: 'joined',
      seat: 2,
      name: 'guest',
      conn: guest.welcome.conn,
      membership_id: guest.welcome.membership_id,
    })
    expect(r.frames(guest.socket)).toHaveLength(1)
    expect(guest.welcome.token).not.toBe(host.welcome.token)
  })

  test('a room that is not there, or whose host is not', () => {
    const none = new Harness(null, rebuild)
    const socket = none.open(join(TICKET))
    expect(none.last(socket)).toEqual(closed('not_found'))
    expect(none.closeCode(socket)).toBe(1000)

    const r = room()
    for (const text of [join(null), join('wrong'), join(TICKET).replace(ROOM, 'ZZZZ2222')]) {
      expect(r.last(r.open(text))).toEqual(closed('not_found'))
    }
    expect(r.last(r.open(resume(1, 'token')))).toEqual(closed('resume_refused'))
    expect(r.host().welcome.seat).toBe(1)
  })

  test('the ticket of the host works once, and a refused join does not use it up', () => {
    const r = room()
    expect(r.last(r.open(join(TICKET, 'n', 1)))).toEqual(closed('version_mismatch'))
    r.host()
    // Used again it is the ticket of a guest like any other: never the host's seat.
    expect(r.enter(join(TICKET)).welcome.seat).toBe(2)
  })

  test('full, and another protocol', () => {
    const r = room()
    r.pair()
    expect(r.last(r.open(join()))).toEqual(closed('full'))
    expect(r.last(r.open(join(null, 'n', 3)))).toEqual(closed('version_mismatch'))
  })

  test('a lost connection is told to the others and resumes on a new conn', () => {
    const r = room()
    const { host, guest } = r.pair()
    r.disconnect(guest.socket)
    expect(r.last(host.socket)).toEqual({ type: 'down', seat: 2 })
    r.now += 1200
    const back = r.back(guest)
    expect(back.welcome).toMatchObject({
      seat: 2,
      resumed: true,
      membership_id: guest.welcome.membership_id,
      token: guest.welcome.token,
    })
    expect(back.welcome.conn).toBeGreaterThan(guest.welcome.conn)
    expect(r.last(host.socket)).toEqual({ type: 'up', seat: 2, conn: back.welcome.conn })
    // The token stays the same for the whole entry.
    r.disconnect(back.socket)
    expect(r.back(back).welcome.resumed).toBe(true)
  })

  test('a down seat is in the welcome of the one that resumes', () => {
    const r = room()
    const { host, guest } = r.pair()
    r.disconnect(guest.socket)
    r.now += 500
    r.disconnect(host.socket)
    r.now += 700
    expect(r.back(host).welcome.seats[0]).toMatchObject({ seat: 2, down_ms: 1200 })
  })

  test('messages to a seat that is down are dropped', () => {
    const r = room()
    const { host, guest } = r.pair()
    r.disconnect(guest.socket)
    r.message(host.socket, send({ seat: 2 }, '{}'))
    r.message(host.socket, send('all', '{}'))
    expect(r.frames(r.back(guest).socket)).toHaveLength(1)
  })

  test('resume of a seat that still looks connected: down first, no time passed', () => {
    const r = room()
    const { host, guest } = r.pair()
    r.now += 20_000
    r.seen(host.socket)
    const back = r.back(guest)
    expect(r.closeCode(guest.socket)).toBe(4001)
    expect(r.frames(host.socket).slice(-2)).toEqual([
      { type: 'down', seat: 2 },
      { type: 'up', seat: 2, conn: back.welcome.conn },
    ])
    r.disconnect(host.socket)
    expect(r.back(host).welcome.seats[0].lapsed_conn).toBeUndefined()
  })

  test('nothing from an older connection is delivered', () => {
    const r = room()
    const { host, guest } = r.pair()
    r.back(guest)
    const before = r.texts(host.socket).length
    r.message(guest.socket, send('all', '{}'))
    expect(r.texts(host.socket)).toHaveLength(before)
    expect(r.closeCode(guest.socket)).toBeDefined()
  })

  test('resume with a wrong token or for no seat', () => {
    const r = room()
    const { guest } = r.pair()
    r.disconnect(guest.socket)
    expect(r.last(r.open(resume(2, 'wrong')))).toEqual(closed('resume_refused'))
    expect(r.last(r.open(resume(1, guest.welcome.token)))).toEqual(closed('resume_refused'))
    expect(r.last(r.open(resume(7, guest.welcome.token)))).toEqual(closed('resume_refused'))
  })

  test.each([
    [14_999, false],
    [15_000, true],
  ])('a drop of %i ms sets lapsed_conn: %p', (ms, lapsed) => {
    const r = room()
    const { host, guest } = r.pair()
    r.disconnect(guest.socket)
    r.now += ms
    r.back(guest)
    r.disconnect(host.socket)
    const seat = r.back(host).welcome.seats[0]
    expect(seat.lapsed_conn).toBe(lapsed ? guest.welcome.conn : undefined)
  })

  test('lapsed_conn is one value per entry, whatever the drops, and empty for a new entry', () => {
    const r = room()
    let { host, guest } = r.pair()
    const drop = (ms: number) => {
      r.disconnect(guest.socket)
      r.now += ms
      r.seen(host.socket)
      guest = r.back(guest)
    }
    const lapsed = () => {
      r.disconnect(host.socket)
      host = r.back(host)
      return host.welcome.seats[0].lapsed_conn
    }
    drop(16_000)
    drop(16_000)
    const last = guest.welcome.conn
    drop(16_000)
    drop(100)
    drop(100)
    expect(lapsed()).toBe(last)
    r.message(guest.socket, '{"type":"leave"}')
    guest = r.guest()
    expect(lapsed()).toBeUndefined()
  })

  test('the guest leaves', () => {
    const r = room()
    const { host, guest } = r.pair()
    r.message(guest.socket, '{"type":"leave"}')
    expect(r.closeCode(guest.socket)).toBe(1000)
    expect(r.last(host.socket)).toEqual({ type: 'left', seat: 2 })
    expect(r.last(r.open(resume(2, guest.welcome.token)))).toEqual(closed('resume_refused'))
    // The close of the socket that left tells nothing more.
    r.disconnect(guest.socket)
    expect(r.last(host.socket)).toEqual({ type: 'left', seat: 2 })
  })

  test('the host leaves and the room is closed', () => {
    const r = room()
    const { host, guest } = r.pair()
    r.message(host.socket, '{"type":"leave"}')
    expect(r.last(guest.socket)).toEqual(closed('host_left'))
    expect(r.closeCode(guest.socket)).toBe(1000)
    expect(r.closeCode(host.socket)).toBe(1000)
    expect(r.last(r.open(resume(2, guest.welcome.token)))).toEqual(closed('host_left'))
    expect(r.last(r.open(join()))).toEqual(closed('not_found'))
    r.advance(5 * 60_000)
    expect(r.values.size).toBe(0)
    expect(r.last(r.open(resume(2, guest.welcome.token)))).toEqual(closed('not_found'))
  })

  test('the guest seat is held for 30 seconds', () => {
    const r = room()
    const { host, guest } = r.pair()
    r.disconnect(guest.socket)
    r.now += 29_999
    r.seen(host.socket)
    r.advance(0)
    expect(r.last(host.socket)).toEqual({ type: 'down', seat: 2 })
    r.seen(host.socket)
    r.advance(1)
    expect(r.last(host.socket)).toEqual({ type: 'left', seat: 2 })
    expect(r.last(r.open(resume(2, guest.welcome.token)))).toEqual(closed('resume_refused'))
    const next = r.guest()
    expect(next.welcome.seat).toBe(2)
    expect(next.welcome.conn).toBeGreaterThan(guest.welcome.conn)
    expect(next.welcome.membership_id).toBeGreaterThan(guest.welcome.membership_id)
  })

  test('a resume at 30 seconds is too late even before the alarm ran', () => {
    const r = room()
    const { guest } = r.pair()
    r.disconnect(guest.socket)
    r.now += 30_000
    expect(r.last(r.open(resume(2, guest.welcome.token)))).toEqual(closed('resume_refused'))
  })

  test.each([9_999, 10_000, 10_001])('a join after %d ms, before the alarm ran', (wait) => {
    const r = room()
    r.host()
    const socket = r.accept()
    r.now += wait
    r.message(socket, join())
    if (wait < 10_000) {
      expect(r.last(socket)).toMatchObject({ type: 'welcome', seat: 2 })
    } else {
      expect(r.closeCode(socket)).toBe(4000)
      expect(r.frames(socket)).toEqual([])
    }
  })

  test.each([9_999, 10_000, 10_001])('a resume after %d ms, before the alarm ran', (wait) => {
    const r = room()
    const { host, guest } = r.pair()
    const told = r.frames(host.socket).length
    const socket = r.accept()
    r.now += wait
    r.seen(host.socket)
    r.seen(guest.socket)
    r.message(socket, resume(2, guest.welcome.token))
    if (wait < 10_000) {
      expect(r.last(socket)).toMatchObject({ type: 'welcome', resumed: true })
      expect(r.closeCode(guest.socket)).toBe(4001)
      return
    }
    expect(r.closeCode(socket)).toBe(4000)
    expect(r.frames(socket)).toEqual([])
    // The connection of the seat stays, and nobody is told of a drop.
    expect(r.closeCode(guest.socket)).toBeUndefined()
    expect(r.frames(host.socket)).toHaveLength(told)
    r.message(guest.socket, send('all', '{"type":"x"}'))
    expect(r.last(host.socket)).toMatchObject({ type: 'msg', from: 2 })
  })

  test('a host that is away for 30 seconds closes the room', () => {
    const r = room()
    const { host, guest } = r.pair()
    r.disconnect(host.socket)
    r.now += 29_999
    r.seen(guest.socket)
    r.advance(0)
    expect(r.last(guest.socket)).toEqual({ type: 'down', seat: 1 })
    r.seen(guest.socket)
    r.advance(1)
    expect(r.last(guest.socket)).toEqual(closed('host_lost'))
    expect(r.last(r.open(resume(1, host.welcome.token)))).toEqual(closed('host_lost'))
  })

  test('a room whose host does not come is removed after 60 seconds', () => {
    const r = room()
    r.advance(59_999)
    expect(r.values.size).toBe(1)
    r.advance(1)
    expect(r.values.size).toBe(0)
    expect(r.last(r.open(join(TICKET)))).toEqual(closed('not_found'))
  })
})

test('conn and membership_id only grow', () => {
  const r = new Harness(8)
  const conns: number[] = []
  const memberships: number[] = []
  const note = (peer: ReturnType<Harness['host']>) => {
    conns.push(peer.welcome.conn)
    if (!peer.welcome.resumed) memberships.push(peer.welcome.membership_id)
    return peer
  }
  note(r.host())
  let guest = note(r.guest())
  guest = note(r.back(guest))
  r.message(guest.socket, '{"type":"leave"}')
  note(r.back(note(r.guest())))
  for (const list of [conns, memberships]) {
    expect(list).toEqual([...new Set(list)].sort((a, b) => a - b))
  }
  expect(memberships).toHaveLength(3)
})

test('seats of a larger room: the smallest free one, and messages to one seat', () => {
  const r = new Harness(3)
  const { host, guest } = r.pair()
  const third = r.guest()
  expect(third.welcome.seat).toBe(3)
  r.message(host.socket, send({ seat: 3 }, '{}'))
  expect(r.last(third.socket).type).toBe('msg')
  expect(r.last(guest.socket).type).toBe('joined')
  r.message(guest.socket, '{"type":"leave"}')
  expect(r.guest().welcome.seat).toBe(2)
})

test('connections that do not enter', () => {
  const r = new Harness()
  const sockets = [r.accept(), r.accept(), r.accept(), r.accept()]
  r.advance(9_999)
  expect(r.closeCode(sockets[0])).toBeUndefined()
  r.advance(1)
  expect(sockets.map((s) => r.closeCode(s))).toEqual([4000, 4000, 4000, 4000])
})

test('silent connections cannot keep the host from resuming', () => {
  const r = new Harness()
  const { host, guest } = r.pair()
  const silent = [r.accept()]
  for (let i = 1; i < 4; i++) {
    r.now += 1
    silent.push(r.accept())
  }
  r.disconnect(host.socket)
  const back = r.back(host)
  expect(back.welcome.resumed).toBe(true)
  expect(r.last(guest.socket)).toEqual({ type: 'up', seat: 1, conn: back.welcome.conn })
  // The oldest one made room, the others wait on.
  expect(silent.map((s) => r.closeCode(s))).toEqual([4000, undefined, undefined, undefined])
})

test('a silent connection is dropped even when the room is rebuilt before every input', () => {
  const r = new Harness(2, true)
  const { host, guest } = r.pair()
  r.now += 4_000
  r.seen(host.socket)
  r.advance(3_999)
  expect(r.closeCode(guest.socket)).toBeUndefined()
  r.advance(1)
  expect(r.closeCode(guest.socket)).toBe(4009)
  expect(r.closeCode(host.socket)).toBeUndefined()
})

describe('the clock goes back', () => {
  const HOUR = 3_600_000

  test('the next check is not left far ahead', () => {
    const r = new Harness()
    r.pair()
    r.core.nextDeadline(r.now)
    expect(r.core.nextDeadline(r.now - HOUR)).toBe(r.now - HOUR + 5_000)
  })

  test.each([false, true])('a drop is counted from the new now (rebuilt: %p)', (rebuild) => {
    const r = new Harness(2, rebuild)
    const { host, guest } = r.pair()
    r.disconnect(guest.socket)
    r.now -= HOUR
    r.seen(host.socket)
    r.advance(0)
    expect(JSON.parse(r.values.get('seat:2')!).down_since_ms).toBe(r.now)
    r.now += 29_999
    r.seen(host.socket)
    r.advance(1)
    expect(r.last(host.socket)).toEqual({ type: 'left', seat: 2 })
  })

  test('the empty room, the closed room and a connection that has not entered', () => {
    const empty = new Harness()
    empty.now -= HOUR
    empty.advance(0)
    empty.advance(60_000)
    expect(empty.values.size).toBe(0)

    const r = new Harness()
    const { host } = r.pair()
    r.message(host.socket, '{"type":"leave"}')
    const pending = r.accept()
    r.now -= HOUR
    r.advance(0)
    r.advance(10_000)
    expect(r.closeCode(pending)).toBe(4000)
    r.advance(5 * 60_000)
    expect(r.values.size).toBe(0)
  })

  test('a silent connection is still dropped', () => {
    const r = new Harness(2, true)
    const { host, guest } = r.pair()
    r.now -= HOUR
    r.seen(host.socket)
    r.advance(0)
    r.now += 4_000
    r.seen(host.socket)
    r.advance(4_000)
    expect(r.closeCode(guest.socket)).toBe(4009)
    expect(r.closeCode(host.socket)).toBeUndefined()
  })

  // The runtime keeps naming the answer from before the clock went back.
  describe.each([false, true])('after a ping of both (rebuilt: %p)', (rebuild) => {
    const pinged = (back: number) => {
      const r = new Harness(2, rebuild)
      const { host, guest } = r.pair()
      r.now += HOUR
      for (const { socket } of [host, guest]) r.seen(socket)
      r.advance(0)
      r.now -= back
      r.message(host.socket, send('all', '{}'))
      return { r, host, guest }
    }

    test.each([1_000, 5_000, 10_000, 60_000, 2 * HOUR])(
      'the one that fell silent is dropped as usual (back by %p ms)',
      (back) => {
        const { r, host, guest } = pinged(back)
        const start = r.now
        while (r.closeCode(guest.socket) === undefined && r.now < start + 100_000) {
          r.now += 1_000
          if ((r.now - start) % 2_000 === 0) r.seen(host.socket)
          if ((r.now - start) % 5_000 === 0) r.advance(0)
        }
        expect(r.now - start).toBe(10_000)
        expect(r.closeCode(guest.socket)).toBe(4009)
        expect(r.last(host.socket)).toEqual({ type: 'down', seat: 2 })
        expect(r.closeCode(host.socket)).toBeUndefined()
      },
    )

    test('those that go on pinging are kept, also when the clock goes back again', () => {
      const { r, host, guest } = pinged(60_000)
      for (let i = 1; i <= 100; i++) {
        r.now += 1_000
        if (i === 30) r.now -= 20_000
        if (i % 2 === 0) for (const { socket } of [host, guest]) r.seen(socket)
        if (i % 5 === 0) r.advance(0)
      }
      expect(r.closeCode(host.socket)).toBeUndefined()
      expect(r.closeCode(guest.socket)).toBeUndefined()
    })

    test('a second step back does not leave the silence counted from ahead', () => {
      const { r, guest } = pinged(60_000)
      r.now -= HOUR
      r.advance(0)
      r.advance(7_999)
      expect(r.closeCode(guest.socket)).toBeUndefined()
      r.advance(1)
      expect(r.closeCode(guest.socket)).toBe(4009)
    })

    test('an answer from before the entry does not count after it either', () => {
      const r = new Harness(2, rebuild)
      const host = r.host()
      const socket = r.accept()
      r.seen(socket)
      r.now -= 10_000
      r.message(socket, join(null))
      expect(r.last(socket).type).toBe('welcome')
      for (let i = 0; i < 2; i++) {
        r.now += 5_000
        r.seen(host.socket)
        r.advance(0)
      }
      expect(r.closeCode(socket)).toBe(4009)
    })
  })
})

test('a silent connection is dropped after 8 seconds, a ping keeps it', () => {
  const r = new Harness()
  const { host, guest } = r.pair()
  r.now += 7_999
  r.seen(host.socket)
  r.advance(0)
  expect(r.closeCode(guest.socket)).toBeUndefined()
  r.advance(1)
  expect(r.closeCode(guest.socket)).toBe(4009)
  expect(r.closeCode(host.socket)).toBeUndefined()
  expect(r.last(host.socket)).toEqual({ type: 'down', seat: 2 })
})

test.each([
  ['a binary frame', null],
  ['a frame that is not one', 'x'],
  ['a second join', join()],
])('%s breaks the protocol of a seated connection', (_name, data) => {
  const r = new Harness()
  const { host, guest } = r.pair()
  r.message(guest.socket, data)
  expect(r.closeCode(guest.socket)).toBe(4002)
  expect(r.last(host.socket)).toEqual({ type: 'down', seat: 2 })
})

test('before entering: a send or a leave breaks the protocol, an unknown type does not', () => {
  const r = new Harness()
  for (const text of [send('all', '{}'), '{"type":"leave"}']) {
    expect(r.closeCode(r.open(text))).toBe(4002)
  }
  const socket = r.open('{"type":"future"}')
  expect(r.closeCode(socket)).toBeUndefined()
  r.message(socket, join(TICKET))
  expect(r.last(socket).type).toBe('welcome')
})

test('a seat whose socket was lost with the memory is down at the next input', () => {
  const r = new Harness()
  r.pair()
  const { now } = r
  const rebuilt = new RoomCore(r.store)
  rebuilt.tick(now)
  expect(JSON.parse(r.values.get('seat:1')!).down_since_ms).toBe(now)
  expect(JSON.parse(r.values.get('seat:2')!).down_since_ms).toBe(now)
})

test('the next deadline', () => {
  const r = new Harness()
  expect(r.core.nextDeadline(r.now)).toBe(r.now + 60_000)
  const { host, guest } = r.pair()
  const start = r.now
  expect(r.core.nextDeadline(start)).toBe(start + 5_000)
  // Asking again does not push the check back.
  expect(r.core.nextDeadline(start + 3_000)).toBe(start + 5_000)
  r.disconnect(host.socket)
  r.disconnect(guest.socket)
  expect(r.core.nextDeadline(r.now)).toBe(start + 30_000)
})

test('a name with a huge run of spaces is cleaned at once', () => {
  const name = `a${' '.repeat(160_000)}a`
  const start = performance.now()
  expect(cleanName(name, 2)).toBe(`a${' '.repeat(31)}`)
  expect(performance.now() - start).toBeLessThan(200)
})

test('a name of more than 4096 characters breaks the protocol', () => {
  const r = new Harness()
  expect(r.host().welcome.seat).toBe(1)
  expect(r.enter(join(null, '😀'.repeat(4096))).welcome.seat).toBe(2)
  expect(r.closeCode(r.open(join(null, 'a'.repeat(4097))))).toBe(4002)
})

test('names are trimmed, cut to 32 characters, and filled in', () => {
  expect(cleanName('  \u3000a b\u0085 ', 2)).toBe('a b')
  expect(cleanName('😀'.repeat(40), 2)).toBe('😀'.repeat(32))
  expect(cleanName('a\ud800', 2)).toBe('a\ufffd')
  expect(cleanName('   ', 2)).toBe('player2')
})

test('only the hashes of the secrets are stored', () => {
  const r = new Harness()
  const { host, guest } = r.pair()
  const stored = [...r.values.values()].join()
  for (const secret of [TICKET, host.welcome.token, guest.welcome.token]) {
    expect(stored).not.toContain(secret)
  }
  expect(host.welcome.token).toMatch(/^[0-9a-f]{64}$/)
})

test.each([false, true])(
  'joined carries the membership_id of the seat, not its conn (rebuilt: %p)',
  (rebuild) => {
    const r = new Harness(3, rebuild)
    const { host, guest } = r.pair()
    r.disconnect(guest.socket)
    r.now += 1200
    r.back(guest)
    const third = r.guest('third')
    // The conns have moved on, the membership_id has not.
    expect(third.welcome.membership_id).not.toBe(third.welcome.conn)
    expect(r.last(host.socket)).toEqual({
      type: 'joined',
      seat: 3,
      name: 'third',
      conn: third.welcome.conn,
      membership_id: third.welcome.membership_id,
    })
  },
)

test.each([false, true])('a room that exists is not made anew (rebuilt: %p)', (rebuild) => {
  const r = new Harness(2, rebuild)
  const { host, guest } = r.pair()
  expect(r.create(4, 'another-ticket')).toBe(false)
  // Still the room of two seats: a third one is full.
  expect(r.last(r.open(join(null)))).toEqual(closed('full'))
  expect(host.welcome).toMatchObject({ seat: 1, capacity: 2 })
  expect(guest.welcome.seat).toBe(2)
})

test('a socket that was replaced is not restored to its seat, and what it sends is refused', () => {
  const r = new Harness(2)
  const { guest } = r.pair()
  const stale = { seat: 2, conn: guest.welcome.conn, connected_at_ms: r.now }
  r.disconnect(guest.socket)
  r.now += 1000
  r.back(guest)
  // The memory is made anew, and the old socket is still known to the runtime.
  const rebuilt = new RoomCore(r.store)
  rebuilt.restore('stale', stale, r.now)
  expect(rebuilt.message('stale', send('all', '{}'), r.now)).toEqual([
    { type: 'close', socket: 'stale', code: 4001 },
  ])
})

/** Runs the alarm at each time `nextDeadline` names, up to `until`, as the runtime does. */
function runAlarms(r: Harness, until: number): void {
  for (let i = 0; i < 100; i++) {
    const next = r.core.nextDeadline(r.now)
    if (next === null || next > until) return
    r.advance(Math.max(0, next - r.now))
  }
  throw new Error('the alarm does not move on')
}

test('the alarm runs at the closed room deadline that nextDeadline names', () => {
  const r = new Harness()
  const { host } = r.pair()
  const closedAt = r.now
  r.message(host.socket, '{"type":"leave"}')
  runAlarms(r, closedAt + 5 * 60_000 - 1)
  expect(r.values.size).toBe(1)
  runAlarms(r, closedAt + 5 * 60_000)
  expect(r.values.size).toBe(0)
})

test('the alarm runs when a waiting connection is due, not only at the next sweep', () => {
  const r = new Harness()
  const first = r.accept()
  r.advance(3_000)
  const second = r.accept()
  runAlarms(r, r.now + 7_000)
  expect(r.closeCode(first)).toBe(4000)
  expect(r.closeCode(second)).toBeUndefined()
  runAlarms(r, r.now + 3_000)
  expect(r.closeCode(second)).toBe(4000)
})
