import { and, asc, desc, sql, type SQL } from 'drizzle-orm'
import { getQuery } from 'h3'
import { db, schema } from 'hub:db'
import { readDifficultyFilter } from '../../../../shared/utils/difficulty_filter'
import { readListSort } from '../../../../shared/utils/list_sort'
import {
  chartDifficultyCondition,
  chartDifficultyLevelOrder,
  difficultyFilterLabel,
  lookupDifficultyLabels,
} from '../../../services/difficulty_tables'
import { publicChartCondition } from '../../../services/moderation/visibility'

export default defineEventHandler(async (event) => {
  const query = getQuery(event)
  const limit = Math.max(1, Math.min(100, Number(query.limit ?? 50) || 50))
  const offset = Math.max(0, Number(query.offset ?? 0) || 0)
  const search = typeof query.q === 'string' ? query.q.trim() : ''
  const difficulty = readDifficultyFilter(query)
  const { sort, order } = readListSort('charts', query)
  const direction = order === 'asc' ? asc : desc
  const chartsTable = schema.charts
  const sortColumns = {
    created_at: chartsTable.createdAt,
    title: sql`nullif(${chartsTable.title}, '') collate nocase`,
    artist: sql`nullif(${chartsTable.artist}, '') collate nocase`,
    level: chartsTable.level,
    notes: chartsTable.notes,
    table_level:
      sort === 'table_level' && difficulty ? chartDifficultyLevelOrder(difficulty) : null,
  }
  const sortColumn = sortColumns[sort] ?? chartsTable.createdAt

  const conditions: SQL[] = [publicChartCondition(schema.charts.sha256)]
  if (search) {
    const pattern = `%${escapeLikePattern(search)}%`
    conditions.push(sql`${schema.charts.title} like ${pattern} escape '\\'`)
  }
  if (difficulty) conditions.push(chartDifficultyCondition(difficulty))

  const listRequest = db
    .select({
      // Avoid running the table membership query twice for the same page.
      total: difficulty ? sql<number>`count(*) over ()` : sql<number>`0`,
      sha256: schema.charts.sha256,
      md5: schema.charts.md5,
      title: schema.charts.title,
      subtitle: schema.charts.subtitle,
      genre: schema.charts.genre,
      artist: schema.charts.artist,
      mode: schema.charts.mode,
      level: schema.charts.level,
      difficulty: schema.charts.difficulty,
      notes: schema.charts.notes,
      updated_at: schema.charts.updatedAt,
    })
    .from(schema.charts)
    .where(and(...conditions))
    .orderBy(sql`${direction(sortColumn)} nulls last`, schema.charts.sha256)
    .limit(limit)
    .offset(offset)
  const countRequest = db
    .select({ total: sql<number>`count(*)` })
    .from(schema.charts)
    .where(and(...conditions))

  const [charts, countRows, selectedDifficulty] = await Promise.all([
    listRequest,
    difficulty ? null : countRequest,
    difficulty ? difficultyFilterLabel(difficulty) : null,
  ])
  const labels = await lookupDifficultyLabels(charts)
  // An offset beyond the last row has no window value but still needs a total.
  const counts = countRows ?? (!charts.length && offset > 0 ? await countRequest : null)
  const total = Number(counts?.[0]?.total ?? charts[0]?.total ?? 0)

  return {
    difficulty_filter: selectedDifficulty,
    charts: charts.map(({ md5: _md5, total: _total, ...chart }) => ({
      ...chart,
      difficulty_labels: labels.get(chart.sha256) ?? [],
    })),
    pagination: {
      limit,
      offset,
      total,
      has_more: offset + limit < total,
    },
  }
})

function escapeLikePattern(value: string): string {
  return value.replace(/[\\%_]/g, (match) => `\\${match}`)
}
