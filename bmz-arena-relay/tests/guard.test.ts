import { describe, expect, mock, test } from 'bun:test'
import { authMode, isLocalHost } from '../src/guard'

// `index.ts` exports the Durable Object, which imports a module only the Workers runtime has.
mock.module('cloudflare:workers', () => import('./runtime'))
const { default: worker } = await import('../src/index')

const env = (mode?: string) =>
  ({
    ARENA_AUTH_MODE: mode,
    ROOM: {
      idFromName: () => {
        throw new Error('reached a room')
      },
    },
  }) as unknown as Env

const status = async (mode: string | undefined, host: string, path: string, method = 'GET') => {
  const request = new Request(`http://relay.invalid${path}`, { method, headers: { Host: host } })
  return (await worker.fetch(request, env(mode))).status
}

describe.each([undefined, '', 'closed', 'open', 'OPEN-LOCAL', 'ticket'])('mode %p', (mode) => {
  test('everything but /health is 503', async () => {
    expect(await status(mode, 'localhost:8787', '/health')).toBe(200)
    expect(await status(mode, 'localhost:8787', '/rooms', 'POST')).toBe(503)
    expect(await status(mode, 'localhost:8787', '/rooms/ABCD2345/ws')).toBe(503)
    expect(await status(mode, 'localhost:8787', '/')).toBe(503)
  })
})

test('open-local answers loopback host names only', async () => {
  for (const host of ['localhost', 'localhost:8787', '127.0.0.1:8787', '[::1]', '[::1]:8787']) {
    expect(await status('open-local', host, '/health')).toBe(200)
  }
  for (const host of [
    'example.com',
    'bmz-arena-relay.example.workers.dev',
    'localhost.example.com',
    '127.0.0.1.example.com',
    '192.168.0.2:8787',
    'localhost@example.com',
    '',
  ]) {
    expect(await status('open-local', host, '/health')).toBe(403)
    expect(await status('open-local', host, '/rooms', 'POST')).toBe(403)
  }
  expect(isLocalHost(null)).toBe(false)
  expect(authMode('open-local')).toBe('open-local')
})

test.each(['closed', 'open-local'])('%s: a web page is 403', async (mode) => {
  for (const origin of ['http://localhost:8787', 'https://example.com', 'null']) {
    for (const [path, method] of [
      ['/health', 'GET'],
      ['/rooms', 'POST'],
      ['/rooms/ABCD2345/ws', 'GET'],
    ]) {
      const headers = { Host: 'localhost', Origin: origin }
      const request = new Request(`http://relay.invalid${path}`, { method, headers })
      expect((await worker.fetch(request, env(mode))).status).toBe(403)
    }
  }
})

test('unknown paths are 404', async () => {
  for (const [path, method] of [
    ['/', 'GET'],
    ['/rooms', 'GET'],
    ['/rooms/ABCD2345/ws', 'GET'],
    ['/rooms/abcd2345/ws', 'GET'],
    ['/health', 'POST'],
  ]) {
    expect(await status('open-local', 'localhost', path, method)).toBe(404)
  }
})
