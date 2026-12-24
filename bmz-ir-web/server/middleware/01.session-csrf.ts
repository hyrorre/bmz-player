import { defineEventHandler } from 'h3'
import { assertSameOriginForCookieMutation } from '../utils/csrf'

// nuxt-auth-utils registers this handler outside the IR authentication helpers.
// Check before its session initialization can emit a Set-Cookie header.
export default defineEventHandler((event) => {
  // Match the decoded path used by H3's router, including its optional trailing slash.
  if (event.method === 'DELETE' && /^\/api\/_auth\/session\/?(?:\?|$)/.test(event.path)) {
    assertSameOriginForCookieMutation(event)
  }
})
