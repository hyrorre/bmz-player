import { createError, getRouterParam, readBody } from 'h3'
import { and, eq } from 'drizzle-orm'
import { db, schema } from 'hub:db'
import { parseChartInfo } from '../../../../../shared/chartInfo'
import { requireIrUser } from '../../../../utils/auth'
import { publicChartCondition } from '../../../../services/moderation/visibility'
import { checkUserRateLimit } from '../../../../utils/rate_limit'
import { latestChartInfo } from '../../../../services/chartInfo'

export default defineEventHandler(async (event) => {
  const user = await requireIrUser(event)
  await checkUserRateLimit(event, 'chart_info', user.id, { user: 30, ip: 120 })
  const sha = getRouterParam(event, 'sha256')!
  const info = parseChartInfo(await readBody(event))
  if (!info) throw createError({ statusCode: 400 })
  const { charts, chartInfo } = schema
  const [chart] = await db
    .select({ sha: charts.sha256 })
    .from(charts)
    .where(and(eq(charts.sha256, sha), publicChartCondition(charts.sha256)))
  if (!chart) throw createError({ statusCode: 404 })
  const current = await latestChartInfo(sha)
  if (info.revision !== (current?.revision ?? 0)) throw createError({ statusCode: 409 })
  info.revision++
  const [saved] = await db
    .insert(chartInfo)
    .values({
      chartSha256: sha,
      revision: info.revision,
      editor: user.id,
      content: info,
    })
    .onConflictDoNothing()
    .returning({ revision: chartInfo.revision })
  if (!saved) throw createError({ statusCode: 409 })
  return info
})
