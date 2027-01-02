import { desc, eq } from 'drizzle-orm'
import { db, schema } from 'hub:db'

export async function latestChartInfo(sha: string) {
  const { chartInfo } = schema
  const [row] = await db
    .select({ content: chartInfo.content })
    .from(chartInfo)
    .where(eq(chartInfo.chartSha256, sha))
    .orderBy(desc(chartInfo.revision))
    .limit(1)
  return row?.content ?? null
}
