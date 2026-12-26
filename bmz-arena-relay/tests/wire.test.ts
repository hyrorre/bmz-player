import { describe, expect, test } from 'bun:test'
import { RoomCore } from '../src/core'
import { MAX_FRAME_BYTES } from '../src/limits'
import { isSingleObject, msgText, parseFrame } from '../src/wire'
import { Harness, send } from './harness'

const big = '{"type":"beat","host_seq":18446744073709551615,"n":9007199254740993}'

describe('send', () => {
  test('cuts the body out as it was received', () => {
    expect(parseFrame(send('all', big))).toEqual({ type: 'send', to: 'all', rawBody: big })
    expect(parseFrame(send({ seat: 2 }, big))).toEqual({
      type: 'send',
      to: { seat: 2 },
      rawBody: big,
    })
  })

  test('64-bit integers arrive unchanged', () => {
    const room = new Harness()
    const { host, guest } = room.pair()
    room.message(host.socket, send('all', big))
    expect(room.texts(guest.socket).at(-1)).toBe(msgText(1, host.welcome.conn, big))
    expect(room.texts(guest.socket).at(-1)).toContain('18446744073709551615')
    expect(room.texts(guest.socket).at(-1)).toContain('9007199254740993}')
  })

  test.each([
    '{}',
    '{"a":[{"b":[]}],"c":{}}',
    '{"a":"} ] { ["}',
    '{"a":"\\"},\\"from\\":9,{"}',
    '{"a":"\\\\"}',
    '{"}":1}',
  ])('takes the object %s', (body) => {
    expect(isSingleObject(body)).toBe(true)
    expect(parseFrame(send('all', body))).toMatchObject({ rawBody: body })
  })

  test.each([
    // Keys added after the body, and other ways to get out of it.
    '{"type":"beat"},"from":9',
    '{"type":"beat"},"from":9,"x":{}',
    '{},{}',
    '{"a":"\\\\"},"from":"}"',
    '{}}',
    '{"a":1',
    '{"a":"}',
    '{"a":[}]',
    '{} ',
    ' {}',
    '[]',
    '1',
    '"{}"',
    '',
  ])('refuses the body %s', (body) => {
    expect(parseFrame(send('all', body))).toEqual({ type: 'invalid' })
  })

  test.each([
    '{"type":"send", "to":"all","body":{}}',
    '{"type":"send","to":"everyone","body":{}}',
    '{"type":"send","to":{"seat":256},"body":{}}',
    '{"type":"send","to":{"seat":01},"body":{}}',
    '{"type":"send","body":{},"to":"all"}',
    '{"to":"all","type":"send","body":{}}',
    '{"type":"send","to":"all","body":{}} ',
  ])('refuses another shape: %s', (text) => {
    expect(parseFrame(text)).toEqual({ type: 'invalid' })
  })
})

describe('what the receiver could not read', () => {
  const nested = (depth: number) => `${'{"a":'.repeat(depth - 1)}{}${'}'.repeat(depth - 1)}`

  test.each([
    '{x}',
    '{"a":1 "b":2}',
    '{"a":1e999999}',
    '{"a":[-1e999999]}',
    '{"a":"\\ud800"}',
    '{"a":["\\udc00x"]}',
    '{"\\ud800":1}',
    nested(101),
  ])('cuts off the sender of %s', (body) => {
    const room = new Harness()
    const { host, guest } = room.pair()
    room.message(host.socket, send('all', body))
    expect(room.closeCode(host.socket)).toBe(4002)
    expect(room.last(guest.socket)).toEqual({ type: 'down', seat: 1 })
  })

  test.each([
    '{"a":18446744073709551615,"b":9007199254740993}',
    '{"\\ud83d\\ude00":"\\ud83d\\ude00 😀"}',
    nested(100),
  ])('forwards %s as it is', (body) => {
    const room = new Harness()
    const { host, guest } = room.pair()
    room.message(host.socket, send('all', body))
    expect(room.texts(guest.socket).at(-1)).toBe(msgText(1, host.welcome.conn, body))
  })
})

test('other frames', () => {
  expect(parseFrame('{"type":"leave"}')).toEqual({ type: 'leave' })
  expect(parseFrame('{"type":"future","a":1}')).toEqual({ type: 'unknown' })
  expect(parseFrame('{"type":"join","room":"r","name":"n","protocol":2}')).toMatchObject({
    ticket: null,
  })
  for (const text of ['', 'ping', '[]', 'null', '{}', '{"type":1}', '{"type":"join"}']) {
    expect(parseFrame(text)).toEqual({ type: 'invalid' })
  }
})

describe('frame limits', () => {
  const sized = (bytes: number) => {
    const empty = send('all', '{"a":""}')
    return send('all', `{"a":"${'x'.repeat(bytes - empty.length)}"}`)
  }

  test('a frame of the limit passes and one byte more cuts the connection', () => {
    const room = new Harness()
    const { host, guest } = room.pair()
    room.message(host.socket, sized(MAX_FRAME_BYTES))
    expect(room.closeCode(host.socket)).toBeUndefined()
    expect(room.last(guest.socket).type).toBe('msg')
    room.message(host.socket, sized(MAX_FRAME_BYTES + 1))
    expect(room.closeCode(host.socket)).toBe(4008)
    expect(room.last(guest.socket)).toEqual({ type: 'down', seat: 1 })
  })

  test('the size is counted in bytes', () => {
    const room = new Harness()
    const { host } = room.pair()
    room.message(host.socket, send('all', `{"a":"${'あ'.repeat(MAX_FRAME_BYTES / 3)}"}`))
    expect(room.closeCode(host.socket)).toBe(4008)
  })

  test('240 messages at once, then 120 a second', () => {
    const room = new Harness()
    const { host } = room.pair()
    room.now += 10_000
    for (let i = 0; i < 240; i++) room.message(host.socket, send('all', '{}'))
    room.now += 500
    for (let i = 0; i < 60; i++) room.message(host.socket, send('all', '{}'))
    expect(room.closeCode(host.socket)).toBeUndefined()
    room.message(host.socket, send('all', '{}'))
    expect(room.closeCode(host.socket)).toBe(4008)
  })

  test('2 MiB at once', () => {
    const room = new Harness()
    const { host } = room.pair()
    room.message(host.socket, sized(MAX_FRAME_BYTES))
    room.message(host.socket, sized(MAX_FRAME_BYTES - 1000))
    expect(room.closeCode(host.socket)).toBeUndefined()
    room.message(host.socket, sized(2000))
    expect(room.closeCode(host.socket)).toBe(4008)
  })

  test('the store is not written when forwarding', () => {
    const room = new Harness()
    const { host } = room.pair()
    const writes = room.writes
    room.message(host.socket, send('all', '{}'))
    expect(room.writes).toBe(writes)
    expect(room.core).toBeInstanceOf(RoomCore)
  })
})
