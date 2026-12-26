// Starts `wrangler dev` and plays a room through real WebSockets. Not run by default:
//   ARENA_RELAY_E2E=1 bun test bmz-arena-relay/tests/e2e.test.ts

import { afterAll, beforeAll, describe, expect, test } from 'bun:test'
import { type ChildProcess, execFileSync, spawn } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

const PORT = 8791
const HTTP = `http://127.0.0.1:${PORT}`
const WS = `ws://127.0.0.1:${PORT}`
const root = join(import.meta.dir, '../..')

class Client {
  private frames: string[] = []
  private waiting: ((text: string) => void)[] = []
  readonly socket: WebSocket
  readonly opened: Promise<void>
  readonly closed: Promise<number>

  constructor(room: string) {
    this.socket = new WebSocket(`${WS}/rooms/${room}/ws`)
    this.opened = new Promise((done, fail) => {
      this.socket.onopen = () => done()
      this.socket.onerror = () => fail(new Error('the socket failed'))
    })
    this.closed = new Promise((done) => (this.socket.onclose = (event) => done(event.code)))
    this.socket.onmessage = (event) => {
      const waiter = this.waiting.shift()
      if (waiter) waiter(String(event.data))
      else this.frames.push(String(event.data))
    }
  }

  async send(text: string): Promise<void> {
    await this.opened
    this.socket.send(text)
  }

  text(): Promise<string> {
    const frame = this.frames.shift()
    if (frame !== undefined) return Promise.resolve(frame)
    return new Promise((done) => this.waiting.push(done))
  }

  async next(): Promise<any> {
    return JSON.parse(await this.text())
  }
}

describe.skipIf(!process.env.ARENA_RELAY_E2E)('wrangler dev', () => {
  let relay: ChildProcess
  let state: string
  let log = ''

  beforeAll(async () => {
    state = mkdtempSync(join(tmpdir(), 'bmz-arena-relay-'))
    const wrangler = join(root, 'node_modules/wrangler/bin/wrangler.js')
    relay = spawn(
      'node',
      [
        wrangler,
        'dev',
        '--config',
        'bmz-arena-relay/wrangler.jsonc',
        '--ip',
        '127.0.0.1',
        '--port',
        String(PORT),
        '--persist-to',
        state,
        '--var',
        'ARENA_AUTH_MODE:open-local',
      ],
      { cwd: root, stdio: ['ignore', 'pipe', 'pipe'] },
    )
    relay.stdout!.on('data', (data) => (log += data))
    relay.stderr!.on('data', (data) => (log += data))
    for (let i = 0; i < 200; i++) {
      if (
        await fetch(`${HTTP}/health`).then(
          (r) => r.ok,
          () => false,
        )
      )
        return
      await Bun.sleep(200)
    }
    throw new Error(`wrangler did not start:\n${log}`)
  }, 50_000)

  afterAll(() => {
    // Only the process started here, with its children (workerd).
    if (relay?.pid !== undefined && relay.exitCode === null) {
      if (process.platform === 'win32') {
        execFileSync('taskkill', ['/pid', String(relay.pid), '/t', '/f'], { stdio: 'ignore' })
      } else {
        relay.kill()
      }
    }
    try {
      rmSync(state, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 })
    } catch {
      // The files may still be held for a moment; they are in the temporary folder.
    }
  })

  test('create, join, forward, resume, leave, close', async () => {
    const created = await fetch(`${HTTP}/rooms`, {
      method: 'POST',
      body: JSON.stringify({ capacity: 2 }),
    })
    const { room_id, host_ticket } = (await created.json()) as {
      room_id: string
      host_ticket: string
    }
    expect(room_id).toMatch(/^[2-9A-HJKMNP-Z]{8}$/)
    const enter = (ticket: string | null) =>
      JSON.stringify({ type: 'join', room: room_id, name: 'e2e', protocol: 2, ticket })

    const host = new Client(room_id)
    await host.send(enter(host_ticket))
    expect(await host.next()).toMatchObject({ type: 'welcome', seat: 1 })

    host.socket.send('ping')
    expect(await host.text()).toBe('pong')

    const guest = new Client(room_id)
    await guest.send(enter(null))
    const welcome = await guest.next()
    expect(welcome).toMatchObject({ type: 'welcome', seat: 2, resumed: false })
    expect(await host.next()).toMatchObject({ type: 'joined', seat: 2 })

    const body =
      '{"type":"attempt","attempt_id":9007199254740993,"body":{"type":"prepare","sha256":"} \\" [",' +
      '"rules_revision":1,"players":[1,2],"seed":9007199254740993,' +
      '"bms_random_seed":18446744073709551615}}'
    host.socket.send(`{"type":"send","to":"all","body":${body}}`)
    expect(await guest.text()).toContain(`"from":1,"conn":1,"body":${body}}`)

    // A large frame, up to the limit of the relay.
    const large = `{"type":"x","a":"${'x'.repeat(1_000_000)}"}`
    guest.socket.send(`{"type":"send","to":{"seat":1},"body":${large}}`)
    expect(await host.text()).toBe(`{"type":"msg","from":2,"conn":2,"body":${large}}`)

    // Keys after the body are not forwarded: the sender is cut off instead.
    guest.socket.send('{"type":"send","to":"all","body":{},"from":1}')
    expect(await guest.closed).toBe(4002)
    expect(await host.next()).toEqual({ type: 'down', seat: 2 })

    const resume = JSON.stringify({ type: 'resume', room: room_id, seat: 2, token: welcome.token })
    const back = new Client(room_id)
    await back.send(resume)
    expect(await back.next()).toMatchObject({ type: 'welcome', resumed: true, seat: 2 })
    expect(await host.next()).toEqual({ type: 'up', seat: 2, conn: 3 })

    // A close by the device itself.
    back.socket.close()
    expect(await host.next()).toEqual({ type: 'down', seat: 2 })
    const again = new Client(room_id)
    await again.send(resume)
    expect(await again.next()).toMatchObject({ type: 'welcome', resumed: true })
    expect(await host.next()).toMatchObject({ type: 'up', seat: 2 })

    again.socket.send('{"type":"leave"}')
    expect(await again.closed).toBe(1000)
    expect(await host.next()).toEqual({ type: 'left', seat: 2 })

    const last = new Client(room_id)
    await last.send(enter(null))
    expect(await last.next()).toMatchObject({ type: 'welcome', seat: 2 })
    expect(await host.next()).toMatchObject({ type: 'joined', seat: 2 })
    host.socket.send('{"type":"leave"}')
    expect(await last.next()).toEqual({ type: 'closed', reason: 'host_left' })
    expect(await last.closed).toBe(1000)

    const late = new Client(room_id)
    await late.send(enter(null))
    expect(await late.next()).toEqual({ type: 'closed', reason: 'not_found' })
  }, 30_000)

  // The alarms and the runtime's ping answers, in real time.
  test('a connection that stops pinging is taken as dropped', async () => {
    const { room_id, host_ticket } = (await (
      await fetch(`${HTTP}/rooms`, { method: 'POST', body: '{"capacity":2}' })
    ).json()) as { room_id: string; host_ticket: string }
    const enter = (ticket: string | null) =>
      JSON.stringify({ type: 'join', room: room_id, name: 'e2e', protocol: 2, ticket })
    const host = new Client(room_id)
    await host.send(enter(host_ticket))
    await host.next()
    const guest = new Client(room_id)
    await guest.send(enter(null))
    await guest.next()
    await host.next()
    const pings = setInterval(() => host.socket.send('ping'), 2_000)
    try {
      let frame = await host.text()
      while (frame === 'pong') frame = await host.text()
      expect(JSON.parse(frame)).toEqual({ type: 'down', seat: 2 })
      expect(await guest.closed).toBe(4009)
    } finally {
      clearInterval(pings)
    }
    host.socket.send('{"type":"leave"}')
  }, 30_000)
})
