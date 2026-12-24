import { createError, getHeader, getRequestURL } from 'h3'
import type { H3Event } from 'h3'
import { getBearerToken } from './auth'

/**
 * Cookie-authenticated mutating requests from browsers must originate from the same site/origin.
 * Bearer-token desktop/API requests are not subject to browser CSRF and bypass this check.
 */
export function assertSameOriginForCookieMutation(event: H3Event): void {
  if (getBearerToken(event)) {
    return
  }

  const fetchSite = getHeader(event, 'sec-fetch-site')?.trim().toLowerCase()
  if (fetchSite && fetchSite !== 'same-origin' && fetchSite !== 'none') {
    throw createError({ statusCode: 403, statusMessage: 'Cross-site request blocked' })
  }

  const requestOrigin = getRequestURL(event).origin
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
