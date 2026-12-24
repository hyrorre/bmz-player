import { createError, getHeader, getRequestURL } from 'h3'
import type { H3Event } from 'h3'

/** Callers decide whether they use a web session. Never infer that from a header here. */
export function assertSameOriginForCookieMutation(event: H3Event): void {
  const fetchSite = getHeader(event, 'sec-fetch-site')?.trim().toLowerCase()
  if (fetchSite && fetchSite !== 'same-origin' && fetchSite !== 'none') {
    throw createError({ statusCode: 403, statusMessage: 'Cross-site request blocked' })
  }

  // Nitro's Node adapter can lose the HTTPS scheme or port. The Worker request
  // retains the public URL even when no forwarded headers are present.
  const platform = event.context.cloudflare ?? event.context._platform?.cloudflare
  const url = platform?.request?.url
  const requestOrigin = url ? new URL(url).origin : getRequestURL(event).origin
  const origin = getHeader(event, 'origin')?.trim()
  if (origin) {
    if (origin !== requestOrigin) {
      throw createError({ statusCode: 403, statusMessage: 'Cross-origin request blocked' })
    }
    return
  }

  const referer = getHeader(event, 'referer')?.trim()
  if (referer) {
    let refererOrigin: string
    try {
      refererOrigin = new URL(referer).origin
    } catch {
      throw createError({ statusCode: 403, statusMessage: 'Invalid referer header' })
    }
    if (refererOrigin !== requestOrigin) {
      throw createError({ statusCode: 403, statusMessage: 'Cross-origin request blocked' })
    }
    return
  }
  if (fetchSite !== 'same-origin') {
    throw createError({ statusCode: 403, statusMessage: 'Missing same-origin request headers' })
  }
}
