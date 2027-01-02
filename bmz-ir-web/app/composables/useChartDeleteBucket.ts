import { computed, ref, watch, type Ref } from 'vue'
import type {
  IrDoubleOption,
  IrRuleMode,
  LnScorePolicy,
  SelfChartScoreDeleteSummary,
} from '../../shared/types/ir'

export function useChartDeleteBucket(
  summary: Ref<SelfChartScoreDeleteSummary | null>,
  filters: Readonly<Ref<{ rule_mode?: IrRuleMode; ln_policy?: LnScorePolicy }>>,
  hasLnFilter: () => boolean,
) {
  const doubleOption = ref<IrDoubleOption>('off')
  const selectedLn = ref<LnScorePolicy>()
  // Keep DOUBLE selectable even when the initial OFF bucket has no scores.
  const available = computed(
    () => Boolean(filters.value.rule_mode) && (!hasLnFilter() || Boolean(filters.value.ln_policy)),
  )
  const candidates = computed(() => {
    if (!available.value || !summary.value) return []
    const { rule_mode, ln_policy } = filters.value
    return summary.value.buckets.filter(
      (bucket) =>
        bucket.scoring === 'bms_ex_score_v1' &&
        bucket.rule_mode === rule_mode &&
        bucket.double_option === doubleOption.value &&
        (!ln_policy || bucket.ln_policy === ln_policy),
    )
  })
  watch(candidates, () => (selectedLn.value = undefined), { flush: 'sync' })
  // Charts without an LN filter can still have distinct historical LN policies.
  const selected = computed(() =>
    candidates.value.length === 1
      ? candidates.value[0]
      : candidates.value.find((bucket) => bucket.ln_policy === selectedLn.value),
  )
  const target = computed(() => {
    if (!selected.value) return null
    const { ln_policy, double_option, rule_mode, scoring } = selected.value
    return { ln_policy, double_option, rule_mode, scoring }
  })
  const count = computed(() => {
    if (!summary.value || !available.value) return null
    return candidates.value.length ? (selected.value?.count ?? null) : 0
  })
  return { doubleOption, selectedLn, available, candidates, target, count }
}
