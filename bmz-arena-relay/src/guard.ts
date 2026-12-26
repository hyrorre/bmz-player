// Keeps the relay without authentication from being used in public: closed unless the mode says
// otherwise, `open-local` answers only to loopback host names, and nothing is answered to a web
// page (`Origin`; the player sends none).

export type AuthMode = 'open-local' | 'closed'

export function authMode(value: string | undefined): AuthMode {
  return value === 'open-local' ? 'open-local' : 'closed'
}

export function isLocalHost(host: string | null): boolean {
  return host !== null && /^(localhost|127\.0\.0\.1|\[::1\])(:\d{1,5})?$/i.test(host)
}

/** The status a request is refused with, or `null` when it may go on. */
export function refusal(mode: AuthMode, headers: Headers, path: string): 403 | 503 | null {
  if (headers.has('Origin')) return 403
  if (mode === 'open-local') return isLocalHost(headers.get('Host')) ? null : 403
  return path === '/health' ? null : 503
}

/**
 * The one place that checks the ticket of a guest's `join`. There are no tickets before the
 * relay is connected to BMZ IR, so every guest of an `open-local` relay passes. (The host's
 * one-time ticket of a new room is checked by the room itself.)
 */
export function checkTicket(_ticket: string | null): boolean {
  return true
}
