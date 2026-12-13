import { createError, readBody } from 'h3'
import type { IrDoubleOption, IrRuleMode, LnScorePolicy } from '../../../../../shared/types/ir'
import {
  IrScoreDeleteConflictError,
  LN_POLICIES,
  RULE_MODES,
  deleteSelfChartScores,
  requireHex,
} from '../../../../services/ir'
import type { SelfChartScoreDeleteScope } from '../../../../services/ir'
import { requireIrUser } from '../../../../utils/auth'
import { assertSameOriginForCookieMutation } from '../../../../utils/csrf'
import { SCORE_CLEANUP_RATE_LIMIT, checkUserRateLimit } from '../../../../utils/rate_limit'

const DOUBLE_OPTIONS = new Set<IrDoubleOption>(['off', 'battle', 'battle_auto_scratch'])

export default defineEventHandler(async (event) => {
  const user = await requireIrUser(event)
  assertSameOriginForCookieMutation(event)
  await checkUserRateLimit(event, 'score_cleanup', user.id, SCORE_CLEANUP_RATE_LIMIT)

  const sha256 = getRouterParam(event, 'sha256')?.trim()
  if (!sha256) {
    throw createError({ statusCode: 400, statusMessage: 'chart sha256 is required' })
  }
  try {
    requireHex(sha256, 64, 'sha256')
  } catch (error) {
    throw createError({
      statusCode: 400,
      statusMessage: error instanceof Error ? error.message : 'invalid sha256',
    })
  }

  const body = await readBody<Record<string, unknown> | null>(event)
  if (!body || typeof body !== 'object') {
    throw createError({ statusCode: 400, statusMessage: 'request body is required' })
  }

  const playerId = body.player_id
  if (typeof playerId !== 'string' || !playerId.trim()) {
    throw createError({ statusCode: 400, statusMessage: 'confirmed player id is required' })
  }
  const revision = body.revision
  if (typeof revision !== 'number' || !Number.isSafeInteger(revision) || revision < 0) {
    throw createError({ statusCode: 400, statusMessage: 'score history revision is required' })
  }
  let scope: SelfChartScoreDeleteScope
  if (body.scope === 'all_buckets') {
    scope = { scope: 'all_buckets' }
  } else if (body.scope === 'bucket') {
    const lnPolicy = typeof body.ln_policy === 'string' ? body.ln_policy.trim() : ''
    const doubleOption = typeof body.double_option === 'string' ? body.double_option.trim() : ''
    const ruleMode = typeof body.rule_mode === 'string' ? body.rule_mode.trim() : ''
    const scoring = typeof body.scoring === 'string' ? body.scoring.trim() : ''
    if (!LN_POLICIES.has(lnPolicy)) {
      throw createError({ statusCode: 400, statusMessage: 'explicit ln_policy is required' })
    }
    if (!DOUBLE_OPTIONS.has(doubleOption as IrDoubleOption)) {
      throw createError({ statusCode: 400, statusMessage: 'explicit double_option is required' })
    }
    if (!RULE_MODES.has(ruleMode)) {
      throw createError({ statusCode: 400, statusMessage: 'explicit rule_mode is required' })
    }
    if (scoring !== 'bms_ex_score_v1') {
      throw createError({ statusCode: 400, statusMessage: 'explicit scoring is required' })
    }
    scope = {
      scope: 'bucket',
      ln_policy: lnPolicy as LnScorePolicy,
      double_option: doubleOption as IrDoubleOption,
      rule_mode: ruleMode as IrRuleMode,
      scoring: 'bms_ex_score_v1',
    }
  } else {
    throw createError({
      statusCode: 400,
      statusMessage: 'scope must be "bucket" or "all_buckets"',
    })
  }

  try {
    return await deleteSelfChartScores(
      user,
      { player_id: playerId, chart_sha256: sha256, revision },
      scope,
    )
  } catch (error) {
    if (error instanceof IrScoreDeleteConflictError) {
      throw createError({ statusCode: 409, statusMessage: error.message })
    }
    throw error
  }
})
