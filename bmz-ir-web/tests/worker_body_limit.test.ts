import { beforeEach, expect, mock, test } from 'bun:test'
import {
  createApp,
  createRouter,
  deleteCookie,
  eventHandler,
  getHeader,
  readBody,
  toNodeListener,
} from 'h3'
import { fetchNodeRequestHandler, type NodeRequestHandler } from 'node-mock-http'
import requestBodyMiddleware from '../server/middleware/00.request-body'
import sessionCsrfMiddleware from '../server/middleware/01.session-csrf'
import { assertSameOriginForCookieMutation } from '../server/utils/csrf'
import { MAX_REPLAY_BYTES } from '../shared/constants/ir'
import { MAX_REQUEST_BODY_BYTES } from '../shared/utils/request_body_limit'

const fetchHandler = mock(async (request: Request) => new Response(await request.arrayBuffer()))
const scheduled = mock(() => {})
mock.module('nitropack/presets/cloudflare/runtime/cloudflare-module', () => ({
  default: { fetch: fetchHandler, scheduled },
}))
const { default: worker } = await import('../worker')
const run = (request: Request) => worker.fetch(request as never, {} as never, {} as never)
beforeEach(() => fetchHandler.mockClear())

test('GET and HEAD with empty streams are safe to forward to the asset binding', async () => {
  for (const method of ['HEAD', 'GET']) {
    const request = new Request('https://ir.example.invalid/table/ln_header.json?v=1', {
      method,
      redirect: 'manual',
      headers: { 'content-length': '0', 'if-none-match': '"table"' },
    })
    Object.defineProperty(request, 'body', { value: new Blob([]).stream() })
    fetchHandler.mockImplementationOnce(async (forwarded) => {
      expect(forwarded).not.toBe(request)
      expect(forwarded.body).toBeNull()
      expect(forwarded.headers.has('content-length')).toBe(false)
      expect(forwarded.headers.get('if-none-match')).toBe('"table"')
      const asset = new Request(forwarded)
      expect(asset.method).toBe(method)
      expect(asset.url).toBe(request.url)
      expect(asset.redirect).toBe('manual')
      return new Response(null)
    })
    expect((await run(request)).status).toBe(200)
  }
})

test('GET and HEAD enforce the stream limit even without a declared length', async () => {
  for (const method of ['GET', 'HEAD']) {
    for (const extra of [0, 1]) {
      const request = new Request('https://ir.example.invalid/manual', {
        method,
        headers: { 'transfer-encoding': 'chunked' },
      })
      const body = new Blob([new Uint8Array(MAX_REQUEST_BODY_BYTES + extra)]).stream()
      Object.defineProperty(request, 'body', { value: body })
      const calls = fetchHandler.mock.calls.length
      expect((await run(request)).status).toBe(extra ? 413 : 200)
      expect(fetchHandler).toHaveBeenCalledTimes(calls + (extra ? 0 : 1))
      if (!extra) {
        const forwarded = fetchHandler.mock.calls.at(-1)?.[0]
        expect(forwarded?.headers.has('transfer-encoding')).toBe(false)
        expect(forwarded?.body).toBeNull()
      }
    }
  }
})

function nitroApp() {
  return createApp({
    onRequest(event) {
      const req = event.node.req
      if (
        !('__unenv__' in req) ||
        !req.__unenv__ ||
        typeof req.__unenv__ !== 'object' ||
        !('_platform' in req.__unenv__)
      )
        throw new Error('missing Nitro platform')
      event.context._platform = req.__unenv__._platform
    },
  }).use(requestBodyMiddleware)
}

test('DELETE keeps its bounded body across Nitro’s bodyless Node adapter', async () => {
  const app = nitroApp().use(
    eventHandler(async (event) => (await readBody(event)) ?? { empty: true }),
  )
  // node-mock-http supplies the subset of Node's request/response used by H3.
  const handler = toNodeListener(app) as unknown as NodeRequestHandler
  for (const [path, payload] of [
    ['/api/v1/charts/abc/self-scores', { scope: 'all_buckets' }],
    ['/api/v1/charts/abc/self-scores', { scope: 'bucket', rule_mode: 'bms' }],
    ['/api/v1/account', { current_password: 'test' }],
    ['/api/v1/scores/id', undefined],
  ] as const) {
    // Nitro passes headers and platform context, but no body, for DELETE.
    fetchHandler.mockImplementationOnce(async (request) =>
      fetchNodeRequestHandler(handler, path, {
        method: request.method,
        headers: request.headers,
        context: { _platform: { cloudflare: { request } } },
      }),
    )
    const response = await run(
      new Request('https://ir.example.invalid' + path, {
        method: 'DELETE',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(payload),
      }),
    )
    expect(response.status).toBe(200)
    expect(await response.json()).toEqual(payload ?? { empty: true })
  }
})

test('the Worker preserves the public HTTPS origin and cookie across Nitro body handling', async () => {
  const app = nitroApp().use(
    eventHandler(async (event) => {
      assertSameOriginForCookieMutation(event)
      return { cookie: getHeader(event, 'cookie'), body: await readBody(event) }
    }),
  )
  const handler = toNodeListener(app) as unknown as NodeRequestHandler
  const origin = 'https://ir.example.invalid'
  const payload = { scope: 'all_buckets' }
  const cookie = 'bmz-session=fixture'
  for (const [method, evidence, expected] of [
    ['POST', { origin }, 200],
    ['DELETE', { referer: origin + '/scores' }, 200],
    ['PUT', { 'sec-fetch-site': 'same-origin' }, 200],
    ['PUT', { origin: 'http://ir.example.invalid' }, 403],
    ['POST', { origin: origin + ':8443' }, 403],
    ['DELETE', { origin, 'sec-fetch-site': 'same-site' }, 403],
    ['DELETE', {}, 403],
  ] as const) {
    // Reproduce Nitro's Cloudflare module options, including URL.protocol's colon.
    fetchHandler.mockImplementationOnce(async (request) => {
      const url = new URL(request.url)
      return fetchNodeRequestHandler(handler, url.pathname, {
        host: url.hostname,
        protocol: url.protocol,
        method: request.method,
        headers: request.headers,
        body: method === 'DELETE' ? undefined : Buffer.from(await request.arrayBuffer()),
        context: { _platform: { cloudflare: { request, url } } },
      })
    })
    const response = await run(
      new Request(origin + '/api/v1/charts/abc/self-scores', {
        method,
        headers: { 'content-type': 'application/json', cookie, ...evidence },
        body: JSON.stringify(payload),
      }),
    )
    expect(response.status).toBe(expected)
    if (expected === 200) expect(await response.json()).toEqual({ cookie, body: payload })
  }
})

test('the Worker guards encoded session DELETE paths before the router clears the cookie', async () => {
  const router = createRouter().delete(
    '/api/_auth/session',
    eventHandler((event) => {
      deleteCookie(event, 'bmz-session')
      return { loggedOut: true }
    }),
  )
  const app = nitroApp().use(sessionCsrfMiddleware).use(router)
  const handler = toNodeListener(app) as unknown as NodeRequestHandler
  const origin = 'https://ir.example.invalid'
  for (const path of ['/api/%5Fauth/session', '/api/%5Fauth/session/?test=1']) {
    for (const [evidence, expected] of [
      [{}, 403],
      [{ origin: 'https://other.invalid' }, 403],
      [{ origin }, 200],
    ] as const) {
      fetchHandler.mockImplementationOnce(async (request) => {
        const url = new URL(request.url)
        // Nitro forwards the encoded path. H3 must route and guard the same URL.
        return fetchNodeRequestHandler(handler, url.pathname + url.search, {
          host: url.hostname,
          protocol: url.protocol,
          method: request.method,
          headers: request.headers,
          context: { _platform: { cloudflare: { request, url } } },
        })
      })
      const response = await run(
        new Request(origin + path, {
          method: 'DELETE',
          headers: { cookie: 'bmz-session=fixture', ...evidence },
        }),
      )
      expect(response.status).toBe(expected)
      if (expected === 403) expect(response.headers.getSetCookie()).toEqual([])
      else expect(response.headers.get('set-cookie')).toContain('bmz-session=;')
    }
  }
})

test('the Worker rejects an oversized stream before Nitro buffers it', async () => {
  let sent = 0
  let cancelled = false
  const body = new ReadableStream<Uint8Array>(
    {
      pull(controller) {
        sent++
        controller.enqueue(new Uint8Array(1024 * 1024))
      },
      cancel() {
        cancelled = true
      },
    },
    { highWaterMark: 0 },
  )
  const response = await run(
    new Request('https://ir.example.invalid/api/v1/scores/id/replay/upload', {
      method: 'PUT',
      body,
      duplex: 'half',
    } as RequestInit),
  )
  expect(response.status).toBe(413)
  expect(cancelled).toBe(true)
  expect(sent).toBe(5)
  expect(fetchHandler).not.toHaveBeenCalled()
})

test('the Worker delegates bounded bodies, GETs and scheduled events', async () => {
  const response = await run(
    new Request('https://ir.example.invalid/api/v1/scores/id/replay/upload', {
      method: 'PUT',
      body: new Uint8Array(MAX_REPLAY_BYTES),
    }),
  )
  expect((await response.arrayBuffer()).byteLength).toBe(MAX_REPLAY_BYTES)
  expect((await run(new Request('https://ir.example.invalid/api'))).status).toBe(200)
  expect(worker.scheduled).toBe(scheduled)
})

test('ordinary bodies accept exactly 256 KiB and reject one more byte on every other route', async () => {
  for (const [method, path] of [
    ['POST', '/api/v1/scores'],
    ['DELETE', '/api/v1/account'],
    ['POST', '/api/v1/course-scores'],
    ['POST', '/api/v1/scores/id/replay/upload-url'],
    ['POST', '/api/v1/scores/id/replay/upload'],
    ['PUT', '/api/v1/scores/id/replay/upload/extra'],
  ]) {
    const url = `https://ir.example.invalid${path}`
    expect(
      (await run(new Request(url, { method, body: new Uint8Array(MAX_REQUEST_BODY_BYTES) })))
        .status,
    ).toBe(200)
    const calls = fetchHandler.mock.calls.length
    expect(
      (await run(new Request(url, { method, body: new Uint8Array(MAX_REQUEST_BODY_BYTES + 1) })))
        .status,
    ).toBe(413)
    expect(fetchHandler.mock.calls).toHaveLength(calls)
  }
})
