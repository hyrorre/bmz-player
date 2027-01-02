<script setup lang="ts">
import { linkKinds, parseChartInfo, type ChartInfo } from '~~/bmz-ir-web/shared/chartInfo'

const props = defineProps<{ sha: string }>()
const info = defineModel<ChartInfo | null>({ required: true })
const { user } = useUserSession()
const { t } = useI18n()
const editing = ref(false)
const saving = ref(false)
const error = ref('')
const draft = ref({ revision: 0, description: '', body: '', diff: '', video: '' })

function edit() {
  draft.value.revision = info.value?.revision ?? 0
  draft.value.description = info.value?.description ?? ''
  for (const kind of linkKinds) draft.value[kind] = info.value?.[kind].join('\n') ?? ''
  error.value = ''
  editing.value = true
}

async function save() {
  if (saving.value) return
  const links = Object.fromEntries(
    linkKinds.map((kind) => [
      kind,
      draft.value[kind]
        .split('\n')
        .map((line) => line.trim())
        .filter(Boolean),
    ]),
  )
  const body = parseChartInfo({ ...draft.value, ...links })
  if (!body) {
    error.value = t('chart.info.invalid')
    return
  }
  saving.value = true
  try {
    const updated = await $fetch<ChartInfo>(`/api/v1/charts/${props.sha}/info`, {
      method: 'PUT',
      body,
    })
    info.value = updated
    editing.value = false
  } catch (err) {
    error.value =
      (err as { statusCode?: number }).statusCode === 409
        ? t('chart.info.conflict')
        : t('chart.info.failed')
  } finally {
    saving.value = false
  }
}
</script>

<template>
  <form v-if="editing && user" class="mt-4 space-y-3" @submit.prevent="save">
    <p class="text-sm text-muted">{{ t('chart.info.hint') }}</p>
    <UFormField :label="t('chart.info.body')">
      <UTextarea
        v-model="draft.body"
        :rows="2"
        class="w-full"
        placeholder="https://"
        :disabled="saving"
      />
    </UFormField>
    <UFormField :label="t('chart.info.diff')">
      <UTextarea
        v-model="draft.diff"
        :rows="2"
        class="w-full"
        placeholder="https://"
        :disabled="saving"
      />
    </UFormField>
    <UFormField :label="t('chart.info.video')">
      <UTextarea
        v-model="draft.video"
        :rows="2"
        class="w-full"
        placeholder="https://"
        :disabled="saving"
      />
    </UFormField>
    <UFormField :label="t('chart.info.description')">
      <UTextarea
        v-model="draft.description"
        :rows="3"
        :maxlength="2000"
        class="w-full"
        :disabled="saving"
      />
    </UFormField>
    <p v-if="error" role="alert" class="text-error">{{ error }}</p>
    <div class="flex gap-2">
      <UButton type="submit" :loading="saving">{{ t('chart.info.save') }}</UButton>
      <UButton
        type="button"
        variant="ghost"
        color="neutral"
        :disabled="saving"
        @click="editing = false"
        >{{ t('chart.info.cancel') }}</UButton
      >
    </div>
  </form>
  <div v-else class="mt-3 space-y-2 text-sm empty:hidden">
    <template v-for="kind in linkKinds" :key="kind">
      <div v-if="info?.[kind].length" class="flex flex-wrap gap-x-3 gap-y-1">
        <strong>{{ t('chart.info.' + kind) }}</strong>
        <a
          v-for="url in info[kind]"
          :key="url"
          :href="url"
          target="_blank"
          rel="ugc noopener noreferrer"
          class="break-all text-primary hover:underline"
          >{{ url }} ↗</a
        >
      </div>
    </template>
    <p v-if="info?.description" class="break-words whitespace-pre-wrap">{{ info.description }}</p>
    <UButton
      v-if="user"
      size="sm"
      variant="outline"
      color="neutral"
      icon="i-lucide-pencil"
      @click="edit"
      >{{ t('chart.info.edit') }}</UButton
    >
  </div>
</template>
