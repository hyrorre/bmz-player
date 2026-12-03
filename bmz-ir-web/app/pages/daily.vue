<script setup lang="ts">
import { currentDailyDate, watchDailyDate } from '../utils/timeZone'
import type {
  IrDailyBestSnapshot,
  IrDailyChartResult,
  IrDailyReport,
  IrDailyRuleResult,
} from '../../shared/types/ir'

interface DailyRow {
  chart: IrDailyChartResult['chart']
  difficultyLabels: IrDailyChartResult['difficulty_labels']
  ruleCount: number
  result: IrDailyRuleResult
}

const route = useRoute()
const localePath = useLocalePath()
const { t } = useI18n()
const {
  formatNumber: formatLocaleNumber,
  formatDate,
  formatTimeWithZone,
  timeZone,
  compareText,
} = useLocaleFormat()
const dailyBoundaryLabel = useDailyBoundaryLabel()
const { translateApiError } = useApiError()
const initialDate = ref(currentDailyDate(0))
const dateInput = ref(queryString(route.query.date) ?? initialDate.value)

const apiQuery = computed(() => {
  const query: Record<string, string> = {
    date: queryString(route.query.date) ?? initialDate.value,
    mode: 'all',
  }
  const player = queryString(route.query.player)
  if (player) query.player = player
  return query
})

const { data, status, error } = await useFetch<IrDailyReport>('/api/v1/daily', {
  query: apiQuery,
})
const reportCapture = useTemplateRef<HTMLElement>('reportCapture')
const sharePath = computed(() => {
  const report = data.value
  if (!report) return
  return localePath({
    path: '/daily',
    query: { player: report.player.id, date: report.date, mode: report.mode },
  })
})

watch(
  () => data.value?.date,
  (date) => {
    if (date) dateInput.value = date
  },
  { immediate: true },
)

watch(
  data,
  async (report) => {
    if (!report || queryString(route.query.date)) return
    const today = currentDailyDate(report.boundary_minutes)
    await navigateDate(today, true)
  },
  { immediate: true },
)

const rows = computed<DailyRow[]>(() =>
  (data.value?.charts ?? [])
    .flatMap((chart) =>
      chart.rules.map((result) => ({
        chart: chart.chart,
        difficultyLabels: chart.difficulty_labels,
        ruleCount: chart.rules.length,
        result,
      })),
    )
    .sort((left, right) => {
      const leftLevel = left.difficultyLabels.map(difficultyLabel).join(',')
      const rightLevel = right.difficultyLabels.map(difficultyLabel).join(',')
      return compareText(leftLevel, rightLevel) || compareText(left.chart.title, right.chart.title)
    }),
)

const boundaryMinutes = computed(() => data.value?.boundary_minutes ?? 0)
const todayDate = ref(currentDailyDate(boundaryMinutes.value))
onMounted(() => {
  watch(
    boundaryMinutes,
    (minutes, _, onCleanup) => {
      onCleanup(
        watchDailyDate(minutes, (date) => {
          todayDate.value = date
        }),
      )
    },
    { immediate: true },
  )
})
const boundaryLabel = computed(() => {
  const report = data.value
  if (!report) return ''
  // The day starts at a fixed instant; show it in the viewer's time zone.
  const start = dailyBoundaryStart(report.date, report.boundary_minutes)
  const { dayOffset } = localDailyBoundary(
    report.boundary_minutes,
    timeZoneOffsetMinutes(timeZone.value, start),
  )
  return dailyBoundaryLabel(formatTimeWithZone(start), dayOffset)
})

function queryString(value: unknown): string | null {
  return typeof value === 'string' && value.trim() ? value.trim() : null
}

function shiftDate(date: string, days: number): string {
  const shifted = new Date(`${date}T00:00:00.000Z`)
  shifted.setUTCDate(shifted.getUTCDate() + days)
  return shifted.toISOString().slice(0, 10)
}

async function navigateDate(date: string, replace = false) {
  const query: Record<string, string> = { date, mode: 'all' }
  const player = queryString(route.query.player)
  if (player) query.player = player
  await navigateTo({ path: localePath('/daily'), query }, { replace })
}

function onDateChange() {
  if (dateInput.value) void navigateDate(dateInput.value)
}

function difficultyLabel(label: IrDailyChartResult['difficulty_labels'][number]): string {
  return `${label.symbol}${label.level}`
}

function formatNumber(value: number): string {
  return formatLocaleNumber(value)
}

function formatAccuracy(value: number | null): string {
  return value === null ? '-' : `${value.toFixed(2)}%`
}

function formatPlayTime(value: number): string {
  const totalSeconds = Math.floor(value / 1000)
  const hours = Math.floor(totalSeconds / 3600)
  const minutes = Math.floor((totalSeconds % 3600) / 60)
  const seconds = totalSeconds % 60
  return `${hours}:${minutes.toString().padStart(2, '0')}:${seconds.toString().padStart(2, '0')}`
}

// The date names a result day, not an instant, so it must not move with the viewer's time zone.
function displayDate(value: string): string {
  return formatDate(`${value}T00:00:00Z`, {
    year: 'numeric',
    month: 'long',
    day: 'numeric',
    timeZone: 'UTC',
  })
}

function maxExScore(snapshot: IrDailyBestSnapshot): number | null {
  const notes = snapshot.ex_score_notes
  return notes === null ? null : notes * 2
}

function signedDelta(value: number): string {
  return value > 0 ? `+${value}` : String(value)
}

function ruleLabel(result: IrDailyRuleResult): string {
  return `${result.rule.ln_policy} / ${result.rule.double_option} / ${ruleModeLabel(result.rule.rule_mode)}`
}

const errorDescription = computed(() =>
  error.value ? translateApiError(error.value, 'errors.dailyLoadFailed') : '',
)
useSeoMeta({ title: () => t('daily.title') })
</script>

<template>
  <main>
    <section class="mx-auto w-full max-w-6xl px-4 py-8 sm:px-6 sm:py-10">
      <UAlert
        v-if="error"
        color="error"
        icon="i-lucide-circle-alert"
        :description="errorDescription"
      />
      <div v-else-if="status === 'pending'" class="py-16 text-center text-muted">
        <UIcon name="i-lucide-loader-circle" class="mx-auto mb-3 size-8 animate-spin" />
        {{ t('common.loading') }}
      </div>

      <article v-else-if="data" ref="reportCapture">
        <section
          class="rounded-t-2xl border border-muted bg-elevated px-5 py-8 text-center shadow-lg sm:px-8"
        >
          <p class="mb-3 text-sm font-medium text-primary">BMZ Internet Ranking</p>
          <h1 class="text-3xl font-semibold tracking-normal sm:text-4xl">
            {{ data.player.display_name }}
          </h1>
          <p class="mt-3 text-base text-muted">
            {{ t('daily.reportForDate', { date: displayDate(data.date) }) }}
          </p>
          <div class="mt-4">
            <UBadge color="neutral" variant="subtle">ALL</UBadge>
          </div>

          <div class="mx-auto mt-7 grid max-w-4xl grid-cols-2 gap-3 sm:grid-cols-4">
            <div class="rounded-xl border border-muted bg-default/50 p-4">
              <p class="text-xs font-medium tracking-wider text-muted">PLAY NOTES</p>
              <p class="mt-1 text-2xl font-semibold">{{ formatNumber(data.summary.play_notes) }}</p>
            </div>
            <div class="rounded-xl border border-muted bg-default/50 p-4">
              <p class="text-xs font-medium tracking-wider text-muted">CLEAR / PLAY</p>
              <p class="mt-1 text-2xl font-semibold">
                {{ data.summary.clear_count }} / {{ data.summary.play_count }}
              </p>
            </div>
            <div class="rounded-xl border border-muted bg-default/50 p-4">
              <p class="text-xs font-medium tracking-wider text-muted">ACCURACY</p>
              <p class="mt-1 text-2xl font-semibold">
                {{ formatAccuracy(data.summary.accuracy) }}
              </p>
            </div>
            <div class="rounded-xl border border-muted bg-default/50 p-4">
              <p class="text-xs font-medium tracking-wider text-muted">PLAY TIME</p>
              <p class="mt-1 text-2xl font-semibold">
                {{ formatPlayTime(data.summary.play_time_ms) }}
              </p>
              <p v-if="data.summary.play_time_unknown_count" class="mt-1 text-xs text-muted">
                {{ t('daily.unknownPlayTimes', { count: data.summary.play_time_unknown_count }) }}
              </p>
            </div>
          </div>
        </section>

        <section class="rounded-b-2xl border-x border-b border-muted bg-default p-4 sm:p-6">
          <div data-report-controls class="mb-4 flex flex-wrap items-center justify-center gap-2">
            <UButton
              color="neutral"
              icon="i-lucide-chevron-left"
              variant="subtle"
              @click="navigateDate(shiftDate(data.date, -1))"
            >
              {{ t('daily.previousDay') }}
            </UButton>
            <UInput
              v-model="dateInput"
              :aria-label="t('daily.resultDate')"
              :max="todayDate"
              type="date"
              @change="onDateChange"
            />
            <UButton color="neutral" variant="subtle" @click="navigateDate(todayDate)">
              {{ t('daily.today') }}
            </UButton>
            <UButton
              color="neutral"
              :disabled="data.date >= todayDate"
              trailing-icon="i-lucide-chevron-right"
              variant="subtle"
              @click="navigateDate(shiftDate(data.date, 1))"
            >
              {{ t('daily.nextDay') }}
            </UButton>
          </div>
          <ReportShareActions
            v-if="sharePath"
            :capture-target="reportCapture"
            :share-path="sharePath"
            :share-text="`${data.player.display_name || data.player.id} · ${t('daily.reportForDate', { date: displayDate(data.date) })}`"
            :filename="`bmz-ir-daily-${data.date}`"
            class="mb-6 justify-center"
          />

          <p class="mb-4 text-center text-xs text-muted">
            {{
              t('daily.boundarySummary', {
                boundary: boundaryLabel,
                count: data.summary.chart_count,
              })
            }}
          </p>

          <div
            v-if="rows.length"
            data-report-scroll
            class="overflow-x-auto rounded-xl border border-muted"
          >
            <table class="w-full min-w-[860px] text-sm">
              <thead class="bg-elevated text-left text-muted">
                <tr>
                  <th class="w-32 px-4 py-3">LV</th>
                  <th class="px-4 py-3">TITLE</th>
                  <th class="w-52 px-4 py-3">CLEAR</th>
                  <th class="w-52 px-4 py-3 text-right whitespace-nowrap">EX SCORE</th>
                  <th class="w-40 px-4 py-3 text-center">RANK</th>
                  <th class="w-32 px-4 py-3">MISS</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="row in rows"
                  :key="`${row.chart.sha256}-${ruleLabel(row.result)}`"
                  class="border-t border-muted"
                >
                  <td class="px-4 py-3 align-top">
                    <DifficultyTableBadges
                      v-if="row.difficultyLabels.length"
                      :labels="row.difficultyLabels"
                    />
                    <UBadge v-else color="neutral" size="sm" variant="subtle">
                      ☆{{ row.chart.level ?? '?' }}
                    </UBadge>
                  </td>
                  <td class="max-w-100 px-4 py-3 align-top">
                    <NuxtLink
                      :to="localePath(`/charts/${row.chart.sha256}`)"
                      class="font-semibold text-highlighted hover:underline"
                    >
                      {{ row.chart.title || row.chart.sha256.slice(0, 12) }}
                    </NuxtLink>
                    <p v-if="row.chart.subtitle" class="mt-0.5 text-xs text-muted">
                      {{ row.chart.subtitle }}
                    </p>
                    <p v-if="row.ruleCount > 1" class="mt-1 text-xs text-muted">
                      {{ ruleLabel(row.result) }} ・ {{ row.result.plays }} PLAY
                    </p>
                  </td>
                  <td class="px-4 py-3 align-top">
                    <div class="flex flex-wrap items-center gap-1.5">
                      <template v-if="row.result.updated_fields.clear && row.result.before.clear">
                        <IrClearBadge
                          :clear="row.result.before.clear.type"
                          :rank="row.result.before.clear.rank"
                          compact
                        />
                        <span class="text-muted">»</span>
                      </template>
                      <IrClearBadge
                        :clear="row.result.after.clear?.type"
                        :rank="row.result.after.clear?.rank"
                        compact
                      />
                    </div>
                  </td>
                  <td class="px-4 py-3 text-right align-top">
                    <div class="flex items-start justify-end gap-2">
                      <template
                        v-if="
                          row.result.updated_fields.ex_score && row.result.before.ex_score !== null
                        "
                      >
                        <RankingExScore
                          :score="row.result.before.ex_score"
                          :max="maxExScore(row.result.before)"
                          :rate-digits="2"
                          class="text-muted"
                        />
                        <span class="text-muted">»</span>
                      </template>
                      <RankingExScore
                        v-if="row.result.after.ex_score !== null"
                        :score="row.result.after.ex_score"
                        :max="maxExScore(row.result.after)"
                        :rate-digits="2"
                      />
                      <span v-else class="text-muted">-</span>
                    </div>
                    <p
                      v-if="
                        row.result.updated_fields.ex_score &&
                        row.result.before.ex_score !== null &&
                        row.result.after.ex_score !== null
                      "
                      class="mt-1 text-xs font-medium text-error"
                    >
                      {{ signedDelta(row.result.after.ex_score - row.result.before.ex_score) }}
                    </p>
                  </td>
                  <td class="px-4 py-3 text-center align-top">
                    <div class="flex items-start justify-center gap-2">
                      <template
                        v-if="
                          row.result.updated_fields.ex_score && row.result.before.ex_score !== null
                        "
                      >
                        <RankingScoreRank
                          :score="row.result.before.ex_score"
                          :max="maxExScore(row.result.before)"
                        />
                        <span class="text-muted">»</span>
                      </template>
                      <RankingScoreRank
                        :score="row.result.after.ex_score"
                        :max="maxExScore(row.result.after)"
                      />
                    </div>
                  </td>
                  <td class="px-4 py-3 align-top">
                    <template
                      v-if="row.result.updated_fields.min_bp && row.result.before.min_bp !== null"
                    >
                      <span class="text-muted">{{ row.result.before.min_bp }}</span>
                      <span class="mx-1.5 text-muted">»</span>
                    </template>
                    <span class="font-semibold">{{ row.result.after.min_bp ?? '-' }}</span>
                    <p
                      v-if="
                        row.result.updated_fields.min_bp &&
                        row.result.before.min_bp !== null &&
                        row.result.after.min_bp !== null
                      "
                      class="mt-1 text-xs font-medium text-success"
                    >
                      {{ signedDelta(row.result.after.min_bp - row.result.before.min_bp) }}
                    </p>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>

          <div v-else class="rounded-xl border border-dashed border-muted py-14 text-center">
            <UIcon name="i-lucide-calendar-x" class="mx-auto mb-3 size-8 text-muted" />
            <p class="font-medium">{{ t('daily.empty') }}</p>
          </div>
        </section>
      </article>
    </section>
  </main>
</template>
