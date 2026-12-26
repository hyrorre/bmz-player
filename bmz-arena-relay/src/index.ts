// The Worker: refuses what may not come in, and hands a request to the room's Durable Object.

import { authMode, refusal } from './guard'
import { MAX_CAPACITY, MIN_CAPACITY, ROOM_ID_ALPHABET, ROOM_ID_LENGTH } from './limits'

export { ArenaRoom } from './room'

const SOCKET_PATH = new RegExp(`^/rooms/([${ROOM_ID_ALPHABET}]{${ROOM_ID_LENGTH}})/ws$`)

function newRoomId(): string {
  let id = ''
  while (id.length < ROOM_ID_LENGTH) {
    const [byte] = crypto.getRandomValues(new Uint8Array(1))
    // Bytes past the last whole multiple are thrown away so that no letter is more likely.
    if (byte < 256 - (256 % ROOM_ID_ALPHABET.length)) {
      id += ROOM_ID_ALPHABET[byte % ROOM_ID_ALPHABET.length]
    }
  }
  return id
}

async function createRoom(request: Request, env: Env): Promise<Response> {
  const body = await request.json<{ capacity?: unknown }>().catch(() => null)
  const capacity = body?.capacity
  if (
    typeof capacity !== 'number' ||
    !Number.isInteger(capacity) ||
    capacity < MIN_CAPACITY ||
    capacity > MAX_CAPACITY
  ) {
    return new Response('bad capacity', { status: 400 })
  }
  for (let attempt = 0; attempt < 3; attempt++) {
    const room_id = newRoomId()
    const room = env.ROOM.get(env.ROOM.idFromName(room_id))
    const response = await room.fetch('https://room/', {
      method: 'POST',
      body: JSON.stringify({ room_id, capacity }),
    })
    if (response.status === 409) continue
    const { host_ticket } = await response.json<{ host_ticket: string }>()
    return Response.json({ room_id, host_ticket })
  }
  return new Response('no free room id', { status: 500 })
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const { pathname } = new URL(request.url)
    const mode = authMode(env.ARENA_AUTH_MODE)
    const status = refusal(mode, request.headers, pathname)
    if (status !== null) return new Response('refused', { status })

    if (request.method === 'GET' && pathname === '/health') {
      return Response.json({ ok: true, mode })
    }
    if (request.method === 'POST' && pathname === '/rooms') return createRoom(request, env)
    const match = SOCKET_PATH.exec(pathname)
    if (
      match &&
      request.method === 'GET' &&
      request.headers.get('Upgrade')?.toLowerCase() === 'websocket'
    ) {
      return env.ROOM.get(env.ROOM.idFromName(match[1])).fetch(request)
    }
    return new Response('not found', { status: 404 })
  },
}
