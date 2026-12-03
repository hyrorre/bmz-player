<script setup lang="ts">
import {
  MAX_CLIENT_VERSION_LENGTH,
  normalizeMinimumClientVersion,
  type ClientVersionPolicy,
} from '#shared/utils/clientVersion'

const { t } = useI18n()
const { formatDateTime } = useLocaleFormat()
const { translateApiError } = useApiError()
const endpoint = '/api/v1/admin/client-version'
const {
  data: policy,
  pending,
  error,
  refresh,
} = useFetch<ClientVersionPolicy>(endpoint, {
  cache: 'no-store',
})
const draft = ref('')
const saving = ref(false)
const saveError = ref('')
const saved = ref(false)

watch(
  policy,
  (value) => {
    draft.value = value?.minimum_version ?? ''
  },
  { immediate: true },
)

const minimum = computed(() =>
  draft.value.trim() ? normalizeMinimumClientVersion(draft.value) : null,
)
const changed = computed(() => minimum.value !== policy.value?.minimum_version)

function policyLabel(version: string | null) {
  return version
    ? t('admin.clientVersion.accepts', { version })
    : t('admin.clientVersion.unrestricted')
}

async function save() {
  if (!policy.value || minimum.value === undefined || !changed.value || saving.value) return
  saving.value = true
  saved.value = false
  saveError.value = ''
  try {
    policy.value = await $fetch<ClientVersionPolicy>(endpoint, {
      method: 'PUT',
      body: { minimum_version: minimum.value, expected_revision: policy.value.revision },
    })
    saved.value = true
  } catch (cause) {
    if ((cause as { statusCode?: number })?.statusCode === 409) {
      await refresh()
      saveError.value = t('admin.clientVersion.conflict')
    } else {
      saveError.value = translateApiError(cause, 'admin.clientVersion.saveFailed')
    }
  } finally {
    saving.value = false
  }
}
</script>

<template>
  <section class="max-w-xl">
    <UAlert v-if="error" color="error" :description="translateApiError(error, 'admin.loadFailed')">
      <template #actions>
        <UButton size="sm" color="neutral" variant="outline" :loading="pending" @click="refresh()">
          {{ t('admin.clientVersion.reload') }}
        </UButton>
      </template>
    </UAlert>
    <p v-else-if="!policy" class="text-sm text-muted">{{ t('common.loading') }}</p>
    <UCard v-else>
      <h2 class="font-semibold">{{ policyLabel(policy.minimum_version) }}</h2>
      <p v-if="policy.updated_at" class="mt-1 text-sm text-muted">
        {{
          t('admin.clientVersion.lastUpdated', {
            actor: policy.updated_by_display_name || policy.updated_by,
            date: formatDateTime(policy.updated_at),
          })
        }}
      </p>
      <form class="mt-6 space-y-4" @submit.prevent="save">
        <UFormField
          :label="t('admin.clientVersion.minimum')"
          :description="t('admin.clientVersion.description')"
          :error="minimum === undefined ? t('admin.clientVersion.invalid') : undefined"
        >
          <UInput
            v-model="draft"
            placeholder="0.5.4"
            :maxlength="MAX_CLIENT_VERSION_LENGTH"
            :disabled="saving"
            autocomplete="off"
            @update:model-value="saved = false"
          />
        </UFormField>
        <p v-if="changed && minimum !== undefined" class="text-sm text-muted" aria-live="polite">
          {{ t('admin.clientVersion.preview', { policy: policyLabel(minimum) }) }}
        </p>
        <UAlert v-if="saveError" color="error" :description="saveError" />
        <p v-else-if="saved" class="text-sm text-success" role="status">
          {{ t('admin.clientVersion.saved') }}
        </p>
        <UButton type="submit" :loading="saving" :disabled="minimum === undefined || !changed">
          {{ t('admin.clientVersion.save') }}
        </UButton>
      </form>
    </UCard>
  </section>
</template>
