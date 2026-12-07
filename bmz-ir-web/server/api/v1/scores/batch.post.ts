import { createError, readBody } from 'h3'
import { MAX_BATCH_SCORES } from '../../../../shared/constants/ir'
import { IrBatchRequestError, batchScoreItems, submitScoreBatch } from '../../../services/ir'
import { IrModerationError, moderationHttpError } from '../../../services/moderation/enforcement'
import { requireIrUser } from '../../../utils/auth'
import { consumeScoreSubmitRateLimit } from '../../../utils/rate_limit'

/**
 * 複数スコアの一括登録。各要素は `POST /api/v1/scores` と同じ形式で、同じ規則で登録する。
 * 結果は要素ごとに返し、ランキングは返さない。
 */
export default defineEventHandler(async (event) => {
  const user = await requireIrUser(event)

  let items: unknown[] | undefined
  let requestError: IrBatchRequestError | undefined
  try {
    items = batchScoreItems(await readBody(event))
  } catch (error) {
    requestError =
      error instanceof IrBatchRequestError
        ? error
        : new IrBatchRequestError('INVALID_BATCH', 'invalid score batch')
  }
  // 要求数ではなくスコア件数で、単発 API と同じ予算を消費する。不正・重複の要素も数える。
  await consumeScoreSubmitRateLimit(event, user.id, items?.length ?? 1, { burst: true })
  if (!items) {
    throw createError({
      statusCode: 400,
      statusMessage: requestError?.message ?? 'invalid score batch',
      data: { code: requestError?.code ?? 'INVALID_BATCH', max_scores: MAX_BATCH_SCORES },
    })
  }

  try {
    return await submitScoreBatch(user, items)
  } catch (error) {
    if (error instanceof IrModerationError) {
      throw moderationHttpError(error.code)
    }
    throw error
  }
})
