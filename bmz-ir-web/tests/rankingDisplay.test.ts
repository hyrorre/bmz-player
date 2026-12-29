import { expect, test } from 'bun:test'
import { ref } from 'vue'
import { useChartDeleteBucket } from '../app/composables/useChartDeleteBucket'
import type { IrRuleMode, LnScorePolicy, SelfChartScoreDeleteSummary } from '../shared/types/ir'
import {
  formatCourseArrange,
  formatRankingArrange,
  formatScoreClientVersion,
  lnFilterItems,
  rankingScoreDisplay,
  selectedScoreAttempt,
} from '../app/utils/rankingDisplay'
import { listReturnQuery } from '../app/composables/useRoutePagination'
import type { ScoreDetailResponse } from '../app/types/scoreDetails'

const noLn = {
  has_undefined_ln: false,
  has_defined_ln: false,
  has_defined_cn: false,
  has_defined_hcn: false,
  has_defined_hln: false,
}

test('shows AUTO(LN) for mixed defined types and all AUTO policies when undefined notes coexist', () => {
  expect(lnFilterItems(noLn)).toEqual([])
  const forceLabels = ['ALL', 'LN', 'CN', 'HCN', 'HLN']
  expect(lnFilterItems({ ...noLn, cn_notes: 3 }).map(({ label }) => label)).toEqual(forceLabels)
  expect(
    lnFilterItems({ ...noLn, has_defined_cn: true, has_defined_hcn: true }).map(
      ({ label }) => label,
    ),
  ).toEqual([...forceLabels, 'AUTO(LN)'])
  expect(lnFilterItems({ ...noLn, has_defined_cn: true }).map(({ label }) => label)).toEqual(
    forceLabels,
  )
  expect(lnFilterItems({ ...noLn, has_undefined_ln: true }).map(({ label }) => label)).toEqual(
    forceLabels,
  )
  expect(
    lnFilterItems({ ...noLn, has_undefined_ln: true, has_defined_hln: true }).map(
      ({ label }) => label,
    ),
  ).toEqual([...forceLabels, 'AUTO(LN)', 'AUTO(CN)', 'AUTO(HCN)'])
})

test('includes the recorded course policies when chart metadata is incomplete', () => {
  expect(lnFilterItems(noLn, ['ForceCn']).map(({ value }) => value)).toEqual(['ALL', 'ForceCn'])
  expect(
    lnFilterItems({ ...noLn, has_defined_cn: true }, ['AutoHcn', 'ForceCn']).map(
      ({ value }) => value,
    ),
  ).toEqual(['ALL', 'ForceLn', 'ForceCn', 'ForceHcn', 'ForceHln', 'AutoHcn'])
})

test('history with several LN policies needs a fresh choice for each deletion bucket', () => {
  const common = {
    scoring: 'bms_ex_score_v1',
    rule_mode: 'Beatoraja',
    double_option: 'battle',
  } as const
  const summary = ref<SelfChartScoreDeleteSummary | null>(null)
  const filters = ref<{ rule_mode?: IrRuleMode; ln_policy?: LnScorePolicy }>({})
  const hasLn = ref(false)
  const dialog = useChartDeleteBucket(summary, filters, () => hasLn.value)
  expect(dialog.available.value).toBe(false)
  filters.value.rule_mode = 'Beatoraja'
  expect(dialog.available.value).toBe(true)
  expect(dialog.count.value).toBeNull()
  summary.value = {
    player_id: 'player',
    chart_sha256: 'a'.repeat(64),
    revision: 1,
    total_count: 10,
    buckets: [
      { ...common, ln_policy: 'ForceLn', count: 1 },
      { ...common, ln_policy: 'AutoLn', count: 2 },
      { ...common, ln_policy: 'ForceLn', double_option: 'off', count: 3 },
      { ...common, ln_policy: 'ForceLn', rule_mode: 'Dx', count: 4 },
    ],
  }
  expect(dialog.count.value).toBe(3)
  dialog.doubleOption.value = 'battle'
  expect(dialog.candidates.value.map((b) => b.count)).toEqual([1, 2])
  expect(dialog.target.value).toBeNull()
  expect(dialog.count.value).toBeNull()
  dialog.selectedLn.value = 'AutoLn'
  expect(dialog.target.value?.ln_policy).toBe('AutoLn')
  expect(dialog.count.value).toBe(2)
  dialog.doubleOption.value = 'off'
  dialog.doubleOption.value = 'battle'
  expect(dialog.target.value).toBeNull()
  dialog.selectedLn.value = 'ForceLn'
  expect(dialog.count.value).toBe(1)
  summary.value = { ...summary.value, revision: 2 }
  expect(dialog.target.value).toBeNull()
  hasLn.value = true
  expect(dialog.available.value).toBe(false)
  filters.value.ln_policy = 'ForceLn'
  expect(dialog.count.value).toBe(1)
  filters.value.ln_policy = 'AutoCn'
  expect(dialog.target.value).toBeNull()
  expect(dialog.count.value).toBe(0)
})

test('switching score tabs uses the selected attempt for time, device and signature', () => {
  const ex: ScoreDetailResponse = {
    score: {
      id: 'ex',
      client_name: 'BMZ',
      client_version: '1',
      judges: null,
      device_type: 'keyboard',
      played_at: '2026-11-01T12:00:00Z',
      server_received_at: '2026-11-01T12:01:00Z',
      verification: 'verified_play',
    },
    replay: null,
  }
  const clear: ScoreDetailResponse = {
    ...ex,
    score: {
      ...ex.score,
      id: 'clear',
      device_type: 'controller',
      played_at: null,
      server_received_at: '2026-11-03T15:00:00Z',
      verification: 'signed_backfill',
    },
  }
  expect(selectedScoreAttempt('ex', ex)).toMatchObject({
    metadata: { device: 'keyboard', date: ex.score.played_at },
    verification: { label: 'score.verifiedPlay' },
  })
  expect(selectedScoreAttempt('clear', ex)).toBeNull()
  expect(selectedScoreAttempt('clear', clear)).toMatchObject({
    metadata: { device: 'controller', date: clear.score.server_received_at },
    verification: { label: 'score.signedBackfill' },
  })
  const unsigned: ScoreDetailResponse = {
    ...ex,
    score: { ...ex.score, verification: 'unverified' },
  }
  expect(selectedScoreAttempt('ex', unsigned)?.verification.label).toBe('score.unsigned')
})

test('formats the nearest grade border separately from the achieved grade', () => {
  expect(rankingScoreDisplay(6078, 6828)).toMatchObject({ grade: 'AAA', difference: 'AAA+8' })
  expect(rankingScoreDisplay(6078, 6828)?.rate.toFixed(1)).toBe('89.0')
  expect(rankingScoreDisplay(6762, 6828)).toMatchObject({ grade: 'AAA', difference: 'MAX-66' })
  expect(rankingScoreDisplay(6069, 6828)).toMatchObject({ grade: 'AA', difference: 'AAA-1' })
  expect(rankingScoreDisplay(6828, 6828)).toMatchObject({ grade: 'MAX', difference: 'MAX+0' })
  expect(rankingScoreDisplay(99, null)).toBeNull()
})

test('shows BMZ score versions with the bmz-player name', () => {
  expect(formatScoreClientVersion({ client_name: 'BMZ', client_version: '0.5.4' })).toBe(
    'bmz-player 0.5.4',
  )
  expect(formatScoreClientVersion({ client_name: 'bmz', client_version: '0.5.3' })).toBe(
    'bmz-player 0.5.3',
  )
  expect(formatScoreClientVersion({ client_name: 'Other Player', client_version: '1.0' })).toBe(
    'Other Player 1.0',
  )
  expect(formatScoreClientVersion({ client_name: 'BMZ', client_version: null })).toBe('')
})

test('displays two sides for DP and keeps known course options in chart order', () => {
  const randomMirror = { arrange_1p: 'random', arrange_2p: 'mirror' }
  expect(formatRankingArrange(randomMirror, '7K')).toBe('RANDOM')
  expect(formatRankingArrange({ ...randomMirror, double_option: 'off' }, '5K')).toBe('RANDOM')
  expect(formatRankingArrange({ ...randomMirror, double_option: 'battle' }, '7K')).toBe(
    'RANDOM / MIRROR',
  )
  expect(
    formatRankingArrange({ ...randomMirror, double_option: 'battle_auto_scratch' }, '5K'),
  ).toBe('RANDOM / MIRROR')
  expect(formatRankingArrange(randomMirror, '10k')).toBe('RANDOM / MIRROR')
  expect(formatRankingArrange(randomMirror, '14K')).toBe('RANDOM / MIRROR')
  expect(formatRankingArrange(randomMirror, '24K')).toBe('RANDOM')
  expect(formatRankingArrange(randomMirror, '48k')).toBe('RANDOM / MIRROR')
  expect(formatCourseArrange([], [{ mode: '14K' }])).toBe('-')
  expect(
    formatCourseArrange(
      [{ arrange_1p: 'random', arrange_2p: 'mirror' }],
      [{ mode: '7K' }],
      'battle',
    ),
  ).toBe('RANDOM / MIRROR')
  expect(
    formatCourseArrange(
      [null, randomMirror, randomMirror, randomMirror],
      [{ mode: '7K' }, { mode: '14K' }, { mode: '7K' }, { mode: '14K' }],
    ),
  ).toBe('RANDOM / MIRROR · RANDOM')
})

test('shows both sides only for DP and battle-capable stages in a mixed course', () => {
  for (const option of ['battle', 'battle_auto_scratch'] as const) {
    const normal = { arrange_1p: 'normal', arrange_2p: 'normal' }
    expect(formatCourseArrange([normal], [{ mode: null }], option)).toBe('NORMAL / NORMAL')
    expect(formatCourseArrange([null], [{ mode: '7K' }], option)).toBe('-')
    for (const mode of ['5K', '7k', '24K']) {
      expect(
        formatCourseArrange(
          [normal, normal, { arrange_1p: 'mirror', arrange_2p: 'random' }],
          [{ mode }, { mode: '9K' }, { mode: '14K' }],
          option,
        ),
      ).toBe('NORMAL / NORMAL · NORMAL · MIRROR / RANDOM')
    }
  }
})

test('carries only valid list page and search parameters back from detail', () => {
  expect(listReturnQuery({ page: '2', q: ' ★20 ', rule: 'Dx' })).toEqual({ page: '2', q: '★20' })
  for (const page of [null, '0', '-1', '1.5', '9007199254740991', ['2', '3']]) {
    expect(listReturnQuery({ page }).page).toBeUndefined()
  }
})
