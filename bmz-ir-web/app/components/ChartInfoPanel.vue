<script setup lang="ts">
import {
  bundledDiff,
  linkKinds,
  parseChartInfo,
  youtubeEmbedUrl,
  type ChartInfo,
} from '~~/bmz-ir-web/shared/chartInfo'

const props = defineProps<{ sha: string }>()
const info = defineModel<ChartInfo | null>({ required: true })
const { user } = useUserSession()
const { t } = useI18n()
const editing = ref(false)
const saving = ref(false)
const bundled = ref(false)
const isBundled = computed(() => info.value?.diff[0] === bundledDiff)
const visibleKinds = computed(() => linkKinds.filter((kind) => info.value?.[kind].length))
const embeds = computed(() =>
  Array.from(new Set(info.value?.video.map(youtubeEmbedUrl).filter((url) => url !== null))),
)
const error = ref('')
const draft = ref({ revision: 0, description: '', body: '', diff: '', video: '' })

function edit() {
  draft.value.revision = info.value?.revision ?? 0
  draft.value.description = info.value?.description ?? ''
  for (const kind of linkKinds) draft.value[kind] = info.value?.[kind].join('\n') ?? ''
  bundled.value = isBundled.value
  if (bundled.value) draft.value.diff = ''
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
  if (bundled.value) links.diff = [bundledDiff]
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
      <UCheckbox
        v-model="bundled"
        class="mb-1"
        :label="t('chart.info.bundled')"
        :disabled="saving"
      />
      <UTextarea
        v-model="draft.diff"
        :rows="2"
        class="w-full"
        placeholder="https://"
        :disabled="saving || bundled"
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
    <div
      v-if="info && (visibleKinds.length || info.description)"
      class="overflow-hidden rounded-lg border border-default"
    >
      <table class="w-full text-left">
        <tbody class="divide-y divide-slate-300 align-top dark:divide-slate-500">
          <tr v-for="kind in visibleKinds" :key="kind">
            <th
              scope="row"
              class="w-px border-r border-slate-300 bg-muted px-3 py-2 font-medium whitespace-nowrap dark:border-slate-500"
            >
              {{ t('chart.info.' + kind) }}
            </th>
            <td class="space-y-1 px-3 py-2">
              <span v-if="kind === 'diff' && isBundled">{{ t('chart.info.bundled') }}</span>
              <a
                v-for="url in info[kind]"
                v-else
                :key="url"
                :href="url"
                target="_blank"
                rel="ugc noopener noreferrer"
                class="block break-all text-primary hover:underline"
                >{{ url }} ↗</a
              >
            </td>
          </tr>
          <tr v-if="info.description">
            <th
              scope="row"
              class="w-px border-r border-slate-300 bg-muted px-3 py-2 font-medium whitespace-nowrap dark:border-slate-500"
            >
              {{ t('chart.info.description') }}
            </th>
            <td class="px-3 py-2 whitespace-pre-wrap [overflow-wrap:anywhere]">
              {{ info.description }}
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <iframe
      v-for="(src, index) in embeds"
      :key="src"
      :src="src"
      :title="'YouTube ' + t('chart.info.video') + ' ' + (index + 1)"
      class="aspect-video w-full max-w-2xl rounded-lg"
      loading="lazy"
      referrerpolicy="strict-origin-when-cross-origin"
      allow="encrypted-media; picture-in-picture"
      allowfullscreen
    />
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
