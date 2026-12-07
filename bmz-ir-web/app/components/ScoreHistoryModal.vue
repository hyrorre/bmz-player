<script setup lang="ts" generic="T extends HistoryScore">
import type { HistoryScore } from '../types/scoreHistory'

defineProps<{
  history?: { scores: T[]; pagination: { total: number } } | null
  pending: boolean
  errorDescription: string
  limit: number
  scoreKey: (score: T) => string
  scoreBp: (score: T) => number
  scoreCb: (score: T) => number | null
  scoreDetailId?: (score: T) => string
  showLn: boolean
  scoreOption: (score: T) => string
  allowDelete?: boolean
  deletingScoreId?: string | null
}>()
const emit = defineEmits<{
  deleteScore: [score: T]
}>()
const open = defineModel<boolean>('open', { required: true })
const page = defineModel<number>('page', { required: true })
const { t } = useI18n()
const { expandedScoreRow, scoreDetailsId, toggleScoreDetails } = useScoreDisclosure()
const wideScoreTable = useWideScoreTable()
watch([open, page], () => {
  expandedScoreRow.value = null
})
</script>

<template>
  <UModal v-model:open="open" :title="t('ranking.selfHistory')" :ui="{ content: 'sm:max-w-5xl' }">
    <template #body>
      <UAlert v-if="errorDescription" color="error" :description="errorDescription" class="mb-4" />
      <p v-else-if="pending" class="text-sm text-muted">{{ t('common.loading') }}</p>
      <p v-else-if="!history?.scores.length" class="text-sm text-muted">
        {{ t('ranking.noHistory') }}
      </p>
      <div v-else class="overflow-x-auto rounded-lg border border-default">
        <table class="w-full text-sm">
          <thead class="bg-elevated text-left text-toned">
            <tr>
              <th class="hidden w-px px-3 py-2 whitespace-nowrap xl:table-cell">
                {{ t('table.date') }}
              </th>
              <th class="px-3 py-2 text-right whitespace-nowrap">EX SCORE</th>
              <th class="px-3 py-2 text-center">RANK</th>
              <th class="px-3 py-2">{{ t('table.clear') }}</th>
              <th v-if="showLn" class="px-3 py-2">LN</th>
              <th class="px-3 py-2">RULE</th>
              <th class="px-3 py-2">OPTION</th>
              <th class="px-3 py-2 text-right whitespace-nowrap">MAX COMBO</th>
              <th class="px-2 py-2 text-right">BP</th>
              <th class="px-2 py-2 text-right">CB</th>
              <th scope="col" class="sticky right-0 z-10 w-px bg-elevated px-1">
                <span class="sr-only">{{ t('score.title') }}</span>
              </th>
            </tr>
          </thead>
          <tbody>
            <template v-for="score in history.scores" :key="scoreKey(score)">
              <tr class="border-t border-default">
                <td class="hidden px-3 py-2 text-muted xl:table-cell">
                  <ScoreTableDateTime :value="score.played_at ?? score.server_received_at" />
                </td>
                <td class="px-3 py-2 text-right">
                  <RankingExScore :score="score.ex_score" :max="score.max_ex_score" />
                </td>
                <td class="px-3 py-2 text-center">
                  <RankingScoreRank :score="score.ex_score" :max="score.max_ex_score" />
                </td>
                <td class="px-3 py-2"><IrClearBadge :clear="score.clear" compact /></td>
                <td v-if="showLn" class="px-3 py-2 text-muted">
                  {{ lnPolicyLabel(score.ln_policy) }}
                </td>
                <td class="px-3 py-2 text-muted">{{ ruleModeLabel(score.rule_mode) }}</td>
                <td class="px-3 py-2 text-xs text-muted">{{ scoreOption(score) }}</td>
                <td class="px-3 py-2 text-right">
                  <RankingMaxCombo
                    :combo="score.max_combo"
                    :total-notes="totalNotesFromMaxExScore(score.max_ex_score)"
                  />
                </td>
                <td class="px-2 py-2 text-right tabular-nums">{{ scoreBp(score) }}</td>
                <td class="px-2 py-2 text-right tabular-nums">{{ scoreCb(score) ?? '-' }}</td>
                <td class="sticky right-0 z-10 bg-default px-1 py-1">
                  <div class="flex items-center justify-end gap-1">
                    <UButton
                      v-if="allowDelete"
                      icon="i-lucide-trash-2"
                      color="error"
                      variant="ghost"
                      size="xs"
                      :loading="deletingScoreId === scoreKey(score)"
                      :aria-label="t('scoreDelete.deleteSingleAction')"
                      @click="emit('deleteScore', score)"
                    />
                    <ScoreDetailToggle
                      :expanded="expandedScoreRow === scoreKey(score)"
                      :controls="scoreDetailsId"
                      @toggle="toggleScoreDetails(scoreKey(score))"
                    />
                  </div>
                </td>
              </tr>
              <tr
                v-if="expandedScoreRow === scoreKey(score)"
                class="border-t border-default bg-elevated"
              >
                <td :colspan="9 + (showLn ? 1 : 0) + (wideScoreTable ? 1 : 0)">
                  <ScoreInlineDetails
                    v-if="scoreDetailId"
                    :id="scoreDetailsId"
                    :score-id="scoreDetailId(score)"
                  />
                  <ScoreRowMetadata
                    v-else
                    :id="scoreDetailsId"
                    :device="score.device_type"
                    :date="score.played_at ?? score.server_received_at"
                    :client="score"
                    class="sticky left-0 w-fit max-w-[calc(100vw-5rem)] px-3 py-3"
                  />
                </td>
              </tr>
            </template>
          </tbody>
        </table>
      </div>
      <div v-if="history && history.pagination.total > limit" class="mt-4 flex justify-end">
        <UPagination
          v-model:page="page"
          :items-per-page="limit"
          :total="history.pagination.total"
        />
      </div>
    </template>
  </UModal>
</template>
