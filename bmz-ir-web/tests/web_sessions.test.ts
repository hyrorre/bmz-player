import { afterAll, beforeEach, expect, mock, test } from 'bun:test'
import { createClient } from '@libsql/client'
import { drizzle } from 'drizzle-orm/libsql'
import { readdir, readFile } from 'node:fs/promises'
import {
  createApp,
  createError,
  createRouter,
  defineEventHandler,
  readBody,
  toWebHandler,
} from 'h3'
import * as schema from '../server/db/schema'

// Use Nuxt's session helpers and sealed cookies across real H3 requests. In particular,
// replacing a session has different semantics from updating it.
const client = createClient({ url: 'file::memory:' })
const db = drizzle(client, { schema })
mock.module('hub:db', () => ({ db, schema }))
const useRuntimeConfig = () => ({
  nitro: { envPrefix: 'BMZ_IR_TEST_' },
  session: { name: 'bmz-session', password: 'local-test-only'.repeat(4) },
  ir: { adminUserIds: '', providerKey: 'local-test' },
})
mock.module('#imports', () => ({ useRuntimeConfig }))
const runtime = new URL('./runtime/server/', import.meta.resolve('nuxt-auth-utils'))
const sessions = await import(new URL('utils/session.js', runtime).href)
Object.assign(globalThis, {
  ...sessions,
  defineEventHandler,
  useRuntimeConfig,
  createError,
  readBody,
  verifyPassword: async (hash: string, password: string) => hash === `hash:${password}`,
  hashPassword: async (password: string) => `hash:${password}`,
})
const migrations = new URL('../../server/db/migrations/sqlite/', import.meta.url)
for (const name of (await readdir(migrations)).filter((name) => name.endsWith('.sql')).sort()) {
  await client.executeMultiple(await readFile(new URL(name, migrations), 'utf8'))
}
const { createAuthTokens, findUserByAccessToken } = await import('../server/utils/auth_tokens')
const authRoutes = createRouter()
  .get('/api/_auth/session', (await import(new URL('api/session.get.js', runtime).href)).default)
  .delete(
    '/api/_auth/session',
    (await import(new URL('api/session.delete.js', runtime).href)).default,
  )
const app = createApp()
  .use((await import('../server/middleware/01.session-csrf')).default)
  .use(authRoutes)
  .use('/api/v1/auth/login', (await import('../server/api/v1/auth/login.post')).default)
  .use('/api/v1/auth/register', (await import('../server/api/v1/auth/register.post')).default)
  .use('/api/v1/auth/refresh', (await import('../server/api/v1/auth/refresh.post')).default)
  .use('/api/v1/auth/logout', (await import('../server/api/v1/auth/logout.post')).default)
  .use('/api/v1/me', (await import('../server/api/v1/me.get')).default)
  .use('/api/v1/profile', (await import('../server/api/v1/profile.put')).default)
  .use('/api/v1/account/email', (await import('../server/api/v1/account/email.put')).default)
  .use('/api/v1/account/password', (await import('../server/api/v1/account/password.put')).default)
  .use('/api/v1/account', (await import('../server/api/v1/account/index.delete')).default)
const handle = toWebHandler(app)
const origin = 'http://ir.example.invalid'
function request(path: string, method: string, headers: Record<string, string>, body?: object) {
  return handle(
    new Request(origin + path, {
      method,
      headers: { host: new URL(origin).host, 'content-type': 'application/json', ...headers },
      body: body && JSON.stringify(body),
    }),
  )
}

function sessionCookie(response: Response) {
  const cookie = response.headers.getSetCookie().at(-1)?.split(';')[0]
  if (!cookie?.startsWith('bmz-session=') || cookie === 'bmz-session=') {
    throw new Error('expected a web session')
  }
  return cookie
}

const login = { email: 'alice@example.invalid', password: 'alice-password' }
async function signIn() {
  const response = await request('/api/v1/auth/login', 'POST', { origin }, login)
  expect(response.status).toBe(200)
  return sessionCookie(response)
}

afterAll(() => client.close())
beforeEach(async () => {
  await db.delete(schema.authRateLimits)
  await db.delete(schema.sessions)
  await db.delete(schema.profiles)
  await db.delete(schema.users)
  for (const id of ['alice', 'bob']) {
    await db
      .insert(schema.users)
      .values({ id, email: id + '@example.invalid', passwordHash: 'hash:' + id + '-password' })
    await db.insert(schema.profiles).values({ id, displayName: id })
  }
})

for (const [path, changes, expected] of [
  ['/api/v1/profile', { display_name: 'Alice' }, { display_name: 'Alice' }],
  [
    '/api/v1/account/email',
    { current_password: login.password, email: 'new@example.invalid' },
    { email: 'new@example.invalid' },
  ],
] as const) {
  test(`${path} preserves web authentication after changing the session user`, async () => {
    const cookie = await signIn()
    const updated = await request(path, 'PUT', { origin, cookie }, changes)
    expect(updated.status).toBe(200)
    const headers = { cookie: sessionCookie(updated) }
    const me = await request('/api/v1/me', 'GET', headers)
    expect(me.status).toBe(200)
    expect(await me.json()).toMatchObject({ player: { id: 'alice', ...expected } })
    const session = await request('/api/_auth/session', 'GET', headers)
    expect(await session.json()).toMatchObject({
      user: {
        id: 'alice',
        ...('display_name' in expected ? { displayName: expected.display_name } : expected),
      },
    })
  })
}

for (const [path, method, changes] of [
  ['/api/v1/profile', 'PUT', { display_name: 'Bob' }],
  [
    '/api/v1/account/email',
    'PUT',
    { current_password: 'bob-password', email: 'new@example.invalid' },
  ],
  [
    '/api/v1/account/password',
    'PUT',
    { current_password: 'bob-password', password: 'new-password' },
  ],
  ['/api/v1/account', 'DELETE', { current_password: 'bob-password' }],
] as const) {
  test(`Bearer ${method} ${path} leaves another account's cookie untouched`, async () => {
    const cookie = await signIn()
    const { accessToken } = await createAuthTokens('bob', { clientType: 'desktop' })
    const response = await request(
      path,
      method,
      { cookie, authorization: 'Bearer ' + accessToken },
      changes,
    )
    expect(response.status).toBe(200)
    expect(response.headers.getSetCookie()).toEqual([])
    const me = await request('/api/v1/me', 'GET', { cookie })
    expect(await me.json()).toMatchObject({ player: { id: 'alice' } })
    if (path === '/api/v1/account/password' || method === 'DELETE') {
      expect(await findUserByAccessToken(accessToken)).toBeNull()
    } else {
      const updated = await request('/api/v1/me', 'GET', { authorization: 'Bearer ' + accessToken })
      expect(await updated.json()).toMatchObject({
        player: {
          id: 'bob',
          ...('email' in changes ? { email: changes.email } : { display_name: 'Bob' }),
        },
      })
    }
  })
}

for (const [path, method] of [
  ['/api/v1/account/password', 'PUT'],
  ['/api/v1/account', 'DELETE'],
] as const) {
  test(`web ${method} ${path} clears the cookie and invalidates the old session`, async () => {
    const cookie = await signIn()
    const response = await request(
      path,
      method,
      { cookie, origin },
      {
        current_password: login.password,
        password: 'new-password',
      },
    )
    expect(response.status).toBe(200)
    expect(response.headers.get('set-cookie')).toContain('bmz-session=;')
    expect((await request('/api/v1/me', 'GET', { cookie })).status).toBe(401)
  })
}

const logout = '/api/v1/auth/logout'
test('a rejected web logout leaves all credentials intact, even with other tokens', async () => {
  const cookie = await signIn()
  const access = await createAuthTokens('bob', { clientType: 'desktop' })
  const refresh = await createAuthTokens('bob', { clientType: 'desktop' })
  const headers = { cookie, authorization: 'Bearer ' + access.accessToken }
  const body = { refresh_token: refresh.refreshToken }
  for (const response of [
    await request(logout, 'POST', { cookie }),
    await request(logout, 'POST', { cookie: 'bmz-session=stale' }),
    await request(logout, 'POST', { ...headers, origin: 'https://other.invalid' }, body),
    await request(logout, 'POST', { ...headers, origin, 'sec-fetch-site': 'cross-site' }, body),
  ]) {
    expect(response.status).toBe(403)
    expect(response.headers.getSetCookie()).toEqual([])
  }
  expect((await request('/api/v1/me', 'GET', { cookie })).status).toBe(200)
  expect(await findUserByAccessToken(access.accessToken)).toMatchObject({ id: 'bob' })
  expect(await findUserByAccessToken(refresh.accessToken)).toMatchObject({ id: 'bob' })

  const other = await signIn()
  const accepted = await request(logout, 'POST', { ...headers, origin }, body)
  expect(accepted.status).toBe(200)
  expect(accepted.headers.get('set-cookie')).toContain('bmz-session=;')
  expect((await request('/api/v1/me', 'GET', { cookie })).status).toBe(401)
  expect((await request('/api/v1/me', 'GET', { cookie: other })).status).toBe(200)
  expect(await findUserByAccessToken(access.accessToken)).toBeNull()
  expect(await findUserByAccessToken(refresh.accessToken)).toBeNull()
})

test('H3 session headers follow the same logout policy as the web cookie', async () => {
  const cookie = await signIn()
  const headers = { 'x-bmz-session-session': cookie.slice('bmz-session='.length) }
  expect((await request(logout, 'POST', headers)).status).toBe(403)
  expect((await request('/api/v1/me', 'GET', { cookie })).status).toBe(200)
  expect((await request(logout, 'POST', { ...headers, origin })).status).toBe(200)
  expect((await request('/api/v1/me', 'GET', { cookie })).status).toBe(401)
})

test('token-only and anonymous logouts are idempotent and never clear or create a web cookie', async () => {
  const access = await createAuthTokens('bob', { clientType: 'desktop' })
  const refresh = await createAuthTokens('alice', { clientType: 'desktop' })
  for (const response of [
    await request(logout, 'POST', { authorization: 'Bearer ' + access.accessToken }),
    await request(
      logout,
      'POST',
      { cookie: 'ir-time-zone=UTC' },
      { refresh_token: refresh.refreshToken },
    ),
    await request(logout, 'POST', { authorization: 'Bearer ' + access.accessToken }),
    await request(logout, 'POST', {}),
  ]) {
    expect(response.status).toBe(200)
    expect(await response.json()).toEqual({ logged_out: true })
    expect(response.headers.getSetCookie()).toEqual([])
  }
  expect(await findUserByAccessToken(access.accessToken)).toBeNull()
  expect(await findUserByAccessToken(refresh.accessToken)).toBeNull()
})

test('the Nuxt session DELETE checks origin before touching cookies, while GET stays readable', async () => {
  const cookie = await signIn()
  const path = '/api/_auth/session'
  for (const response of [
    await request(path, 'DELETE', { cookie }),
    await request('/api/%5Fauth/session', 'DELETE', { cookie }),
    await request(path + '/?test=1', 'DELETE', {
      cookie,
      authorization: 'Bearer ignored',
      origin: 'null',
    }),
    await request(path, 'DELETE', { origin: 'https://other.invalid' }),
  ]) {
    expect(response.status).toBe(403)
    expect(response.headers.getSetCookie()).toEqual([])
  }
  const current = await request(path, 'GET', { cookie })
  expect(await current.json()).toMatchObject({ user: { id: 'alice' } })
  const accepted = await request(path, 'DELETE', { origin, cookie })
  expect(accepted.status).toBe(200)
  expect(accepted.headers.get('set-cookie')).toContain('bmz-session=;')
})

for (const [action, credentials] of [
  ['login', { email: 'bob@example.invalid', password: 'bob-password' }],
  ['register', { email: 'eve@example.invalid', password: 'eve-password', display_name: 'Eve' }],
] as const) {
  const path = '/api/v1/auth/' + action
  test(`web ${action} checks origin before issuing credentials or writing account data`, async () => {
    for (const response of [
      await request(path, 'POST', {}, credentials),
      await request(path, 'POST', { origin: 'null' }, credentials),
      await request(
        path,
        'POST',
        { origin: 'https://other.invalid', authorization: 'Bearer ignored' },
        { ...credentials, client_type: 'web' },
      ),
      await request(path, 'POST', { origin, 'sec-fetch-site': 'cross-site' }, credentials),
    ]) {
      expect(response.status).toBe(403)
      expect(response.headers.getSetCookie()).toEqual([])
    }
    expect(await db.select().from(schema.authRateLimits)).toHaveLength(0)
    expect(await db.select().from(schema.users)).toHaveLength(2)
    expect(await db.select().from(schema.sessions)).toHaveLength(0)
  })

  test(`${action} rejects an unknown client type before issuing any credentials`, async () => {
    for (const client_type of ['mobile', null, ['desktop']]) {
      const response = await request(path, 'POST', { origin }, { ...credentials, client_type })
      expect(response.status).toBe(400)
      expect(response.headers.getSetCookie()).toEqual([])
    }
    expect(await db.select().from(schema.users)).toHaveLength(2)
    expect(await db.select().from(schema.sessions)).toHaveLength(0)
  })

  for (const client of [{}, { client_type: 'web' }]) {
    test(`same-origin ${action} creates a working web session for ${JSON.stringify(client)}`, async () => {
      const response = await request(path, 'POST', { origin }, { ...credentials, ...client })
      expect(response.status).toBe(200)
      const cookie = sessionCookie(response)
      const me = await request('/api/v1/me', 'GET', { cookie })
      expect(await me.json()).toMatchObject({ player: { email: credentials.email } })
    })
  }

  for (const withCookie of [false, true]) {
    test(`desktop ${action} and refresh use only tokens (cookie present: ${withCookie})`, async () => {
      const headers: Record<string, string> = withCookie ? { cookie: await signIn() } : {}
      const response = await request(path, 'POST', headers, {
        ...credentials,
        client_type: 'desktop',
      })
      expect(response.status).toBe(200)
      expect(response.headers.getSetCookie()).toEqual([])
      const tokens = await response.json()
      const issued = await db
        .select({ clientType: schema.sessions.clientType })
        .from(schema.sessions)
      expect(issued.filter((row) => row.clientType === 'desktop')).toHaveLength(2)
      expect(await findUserByAccessToken(tokens.access_token)).toMatchObject({
        email: credentials.email,
      })
      const refreshed = await request('/api/v1/auth/refresh', 'POST', headers, {
        refresh_token: tokens.refresh_token,
      })
      expect(refreshed.status).toBe(200)
      expect(refreshed.headers.getSetCookie()).toEqual([])
      expect(await findUserByAccessToken((await refreshed.json()).access_token)).toMatchObject({
        email: credentials.email,
      })
      if (withCookie) {
        const me = await request('/api/v1/me', 'GET', headers)
        expect(await me.json()).toMatchObject({ player: { id: 'alice' } })
      }
    })
  }
}
