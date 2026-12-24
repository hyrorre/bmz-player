import { createError, type H3Event } from 'h3'
import { assertSameOriginForCookieMutation } from './csrf'

export const MAX_DISPLAY_NAME_CHARS = 64

// Login and registration can establish a web session even without an incoming cookie.
export function requireSignInClientType(event: H3Event, value: unknown = 'web'): 'web' | 'desktop' {
  if (value === 'desktop') return value
  if (value !== 'web') {
    throw createError({ statusCode: 400, statusMessage: 'client_type must be web or desktop' })
  }
  assertSameOriginForCookieMutation(event)
  return value
}

export function normalizeEmail(value: unknown): string {
  return typeof value === 'string' ? value.trim().toLowerCase() : ''
}

export function normalizeDisplayName(value: unknown): string {
  return typeof value === 'string' ? value.trim() : ''
}

export function requireDisplayName(value: unknown): string {
  const name = normalizeDisplayName(value)
  if (!name) throw createError({ statusCode: 400, statusMessage: 'display_name is required' })
  if (name.length > MAX_DISPLAY_NAME_CHARS) {
    throw createError({ statusCode: 400, statusMessage: 'display_name is too long' })
  }
  if (/\p{Cc}/u.test(name)) {
    throw createError({
      statusCode: 400,
      statusMessage: 'display_name contains control characters',
    })
  }
  return name
}

export function readPassword(value: unknown): string {
  return typeof value === 'string' ? value : ''
}

export function requirePassword(value: unknown, fieldName = 'password'): string {
  const password = readPassword(value)
  if (!password) {
    throw createError({ statusCode: 400, statusMessage: `${fieldName} is required` })
  }
  if (password.length < 8) {
    throw createError({
      statusCode: 400,
      statusMessage: `${fieldName} must be at least 8 characters`,
    })
  }
  return password
}
