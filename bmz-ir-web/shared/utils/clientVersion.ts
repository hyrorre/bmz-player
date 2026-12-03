export interface ClientVersionPolicy {
  minimum_version: string | null
  revision: number
  updated_by: string | null
  updated_by_display_name: string | null
  updated_at: string | null
}

export const MAX_CLIENT_VERSION_LENGTH = 128

const numericIdentifier = '(0|[1-9][0-9]*)'
const prereleaseIdentifier = '(?:0|[1-9][0-9]*|[0-9]*[A-Za-z-][0-9A-Za-z-]*)'
const versionPattern = new RegExp(
  `^v?${numericIdentifier}\\.${numericIdentifier}\\.${numericIdentifier}` +
    `(-${prereleaseIdentifier}(?:\\.${prereleaseIdentifier})*)?` +
    '(?:\\+[0-9A-Za-z-]+(?:\\.[0-9A-Za-z-]+)*)?$',
  'u',
)

function parseVersion(value: unknown) {
  if (typeof value !== 'string' || value.length > MAX_CLIENT_VERSION_LENGTH) return
  const match = versionPattern.exec(value.trim())
  if (!match) return
  const major = Number(match[1])
  const minor = Number(match[2])
  const patch = Number(match[3])
  if (![major, minor, patch].every(Number.isSafeInteger)) return
  return { major, minor, patch, prerelease: Boolean(match[4]) }
}

export function normalizeMinimumClientVersion(value: unknown): string | undefined {
  const version = parseVersion(value)
  if (!version || version.prerelease) return
  return `${version.major}.${version.minor}.${version.patch}`
}

export function meetsMinimumClientVersion(value: unknown, minimum: string): boolean {
  const version = parseVersion(value)
  const floor = parseVersion(minimum)
  if (!version || !floor) return false
  const difference =
    version.major - floor.major || version.minor - floor.minor || version.patch - floor.patch
  // The configured minimum is always a stable release.
  return difference > 0 || (difference === 0 && !version.prerelease)
}
