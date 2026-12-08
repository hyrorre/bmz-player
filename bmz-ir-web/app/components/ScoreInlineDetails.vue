<script setup lang="ts">
import type { ScoreDetailResponse } from '../types/scoreDetails'
import { selectedScoreAttempt } from '../utils/rankingDisplay'

const props = defineProps<{
  scoreId: string
  otherScoreId?: string | null
  scoreLabel?: string
  otherScoreLabel?: string
  allowDelete?: boolean
}>()
const emit = defineEmits<{
  deleted: [scoreId: string]
}>()
const { user } = useUserSession()
const { t } = useI18n()
const toast = useToast()
const { translateApiError } = useApiError()
const selectedScore = ref(props.scoreId)
watch([() => props.scoreId, () => props.otherScoreId], ([scoreId]) => {
  selectedScore.value = scoreId
})
const scoreChoices = computed(() =>
  props.otherScoreId && props.otherScoreId !== props.scoreId
    ? [
        { value: props.scoreId, label: props.scoreLabel ?? t('score.bestEx') },
        { value: props.otherScoreId, label: props.otherScoreLabel ?? t('score.bestClear') },
      ]
    : [],
)
const { data, status, error, refresh } = useFetch<ScoreDetailResponse>(
  () => `/api/v1/scores/${encodeURIComponent(selectedScore.value)}`,
  { lazy: true },
)
const detail = computed(() => selectedScoreAttempt(selectedScore.value, data.value))

const canDeleteCurrentScore = computed(() => {
  if (!props.allowDelete || !user.value || !detail.value) return false
  const ownerId = detail.value.score.player_id ?? data.value?.player?.id
  return Boolean(ownerId && ownerId === user.value.id)
})

const deleteModalOpen = ref(false)
const deletePending = ref(false)
const deleteError = ref('')

function openDeleteModal() {
  deleteError.value = ''
  deleteModalOpen.value = true
}

async function confirmDeleteScore() {
  const scoreId = detail.value?.score.id
  if (!scoreId || deletePending.value) return
  deletePending.value = true
  deleteError.value = ''
  try {
    await $fetch(`/api/v1/scores/${encodeURIComponent(scoreId)}`, { method: 'DELETE' })
    deleteModalOpen.value = false
    toast.add({
      title: t('scoreDelete.deletedSingleToast'),
      color: 'success',
    })
    emit('deleted', scoreId)
  } catch (requestError) {
    deleteError.value =
      (requestError as { data?: { message?: string }; statusMessage?: string })?.data?.message ||
      (requestError as { statusMessage?: string })?.statusMessage ||
      t('scoreDelete.deleteFailed')
  } finally {
    deletePending.value = false
  }
}
</script>

<template>
  <div class="sticky left-0 w-full max-w-[calc(100vw-3rem)] space-y-3 px-3 py-4 sm:px-4">
    <UTabs
      v-if="scoreChoices.length"
      v-model="selectedScore"
      :items="scoreChoices"
      :content="false"
      :aria-label="t('score.title')"
      size="sm"
      class="w-fit max-w-full"
    />
    <UAlert
      v-if="error"
      role="alert"
      color="error"
      :description="translateApiError(error, 'errors.scoreLoadFailed')"
    >
      <template #actions>
        <UButton color="neutral" variant="subtle" size="sm" @click="refresh()">{{
          t('score.retry')
        }}</UButton>
      </template>
    </UAlert>
    <template v-else-if="detail && status === 'success'">
      <div class="flex flex-wrap items-center justify-between gap-4">
        <div class="flex flex-wrap items-center gap-4">
          <ScoreRowMetadata v-bind="detail.metadata" />
          <UBadge :color="detail.verification.color" size="sm" variant="subtle">
            {{ t(detail.verification.label) }}
          </UBadge>
        </div>
        <UButton
          v-if="canDeleteCurrentScore"
          icon="i-lucide-trash-2"
          color="error"
          variant="soft"
          size="xs"
          @click="openDeleteModal"
        >
          {{ t('scoreDelete.deleteSingleAction') }}
        </UButton>
      </div>
      <ScoreAttemptDetails
        :key="detail.score.id"
        :score-id="detail.score.id"
        :judges="detail.score.judges"
        :replay="detail.replay"
        :client="detail.score"
      />
      <UModal
        v-model:open="deleteModalOpen"
        :title="t('scoreDelete.singleModalTitle')"
        :ui="{ content: 'sm:max-w-lg' }"
      >
        <template #body>
          <div class="space-y-3 text-sm">
            <p v-if="data?.chart?.title" class="font-medium">{{ data.chart.title }}</p>
            <div class="space-y-1 rounded-lg border border-default p-3 text-xs">
              <p v-if="detail.score.ex_score != null">
                EX SCORE: {{ detail.score.ex_score
                }}<template v-if="detail.score.notes != null">
                  / {{ detail.score.notes * 2 }}</template
                ><template v-if="detail.score.clear_type">
                  ({{ detail.score.clear_type }})</template
                >
              </p>
              <p v-if="detail.score.rule_mode || detail.score.double_option">
                <template v-if="detail.score.ln_policy"
                  >{{ lnPolicyLabel(detail.score.ln_policy) }} / </template
                ><template v-if="detail.score.rule_mode"
                  >{{ ruleModeLabel(detail.score.rule_mode) }} / </template
                >{{ detail.score.double_option ?? 'off' }}
              </p>
              <p class="text-muted">
                <ScoreTableDateTime
                  :value="detail.score.played_at ?? detail.score.server_received_at"
                />
              </p>
            </div>
            <div class="space-y-1 text-xs text-muted">
              <p>{{ t('scoreDelete.localUnchangedNote') }}</p>
              <p>{{ t('scoreDelete.irreversibleNote') }}</p>
            </div>
            <UAlert v-if="deleteError" color="error" :description="deleteError" />
          </div>
        </template>
        <template #footer>
          <div class="flex w-full justify-end gap-2">
            <UButton
              color="neutral"
              variant="outline"
              :disabled="deletePending"
              @click="deleteModalOpen = false"
            >
              {{ t('scoreDelete.cancel') }}
            </UButton>
            <UButton color="error" :loading="deletePending" @click="confirmDeleteScore">
              {{ t('scoreDelete.confirmDelete') }}
            </UButton>
          </div>
        </template>
      </UModal>
    </template>
    <p v-else role="status" class="text-sm text-muted">{{ t('common.loading') }}</p>
  </div>
</template>
