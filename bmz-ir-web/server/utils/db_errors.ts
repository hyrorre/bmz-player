export function isUniqueConstraintError(error: unknown): boolean {
  return hasConstraintMessage(error, /unique constraint failed|SQLITE_CONSTRAINT_UNIQUE/i)
}

export function isScoreHistoryRevisionMismatch(error: unknown): boolean {
  return hasConstraintMessage(
    error,
    /NOT NULL constraint failed: profiles\.score_history_revision/i,
  )
}

export function isDeletedScoreTriggerError(error: unknown): boolean {
  return hasConstraintMessage(error, /SCORE_DELETED/)
}

function hasConstraintMessage(error: unknown, pattern: RegExp): boolean {
  const seen = new Set<object>()
  let current: unknown = error
  while (current !== null && current !== undefined) {
    if (typeof current === 'string') {
      return pattern.test(current)
    }
    if (typeof current !== 'object') {
      return false
    }
    if (seen.has(current)) {
      return false
    }
    seen.add(current)
    const message = 'message' in current ? current.message : undefined
    if (typeof message === 'string' && pattern.test(message)) {
      return true
    }
    current = 'cause' in current ? current.cause : undefined
  }
  return false
}
