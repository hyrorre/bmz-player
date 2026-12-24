import { describe, expect, test } from 'bun:test'
import { isUniqueConstraintError } from '../utils/db_errors'
import { computeCourseHash, validateCourseScoreSubmission } from './course_ir'
import {
  MAX_LOCAL_BACKFILL_DELETE_BATCH_SIZE,
  __test,
  stableStringify,
  validateScoreAttestation,
} from './ir'

describe('stableStringify', () => {
  test('matches JCS number formatting used by Rust IR evidence', () => {
    const value = {
      numbers: [333333333.33333329, 1e30, 4.5, 2e-3, 1e-27, 1e-6, 1e-7, -0],
      chart: {
        total: 160.0,
        bpm: {
          min: 120.0,
          max: 120.5,
        },
      },
    }

    expect(stableStringify(value)).toBe(
      '{"chart":{"bpm":{"max":120.5,"min":120},"total":160},"numbers":[333333333.3333333,1e+30,4.5,0.002,1e-27,0.000001,1e-7,0]}',
    )
  })

  test('sorts keys by UTF-16 code units', () => {
    expect(
      stableStringify({
        '\u{e000}': 2,
        '\u{10000}': 1,
      }),
    ).toBe('{"𐀀":1,"":2}')
  })

  test('rejects values outside canonical JSON', () => {
    expect(() => stableStringify(undefined)).toThrow()
    expect(() => stableStringify(Number.NaN)).toThrow()
    expect(() => stableStringify(Number.POSITIVE_INFINITY)).toThrow()
  })
})

describe('ranking best row aggregation', () => {
  test('keeps cleanup batches inside D1 bind parameter limits', () => {
    expect(MAX_LOCAL_BACKFILL_DELETE_BATCH_SIZE).toBe(19)
    expect(2 + MAX_LOCAL_BACKFILL_DELETE_BATCH_SIZE * 5).toBeLessThanOrEqual(100)
  })

  test('retains normal scores when cleanup candidates are mixed', () => {
    expect(
      __test.partitionLocalBackfillRows([
        { id: 'backfill', play_options: { submission_source: 'local_backfill' } },
        { id: 'normal', play_options: { device_type: 'keyboard' } },
      ]),
    ).toEqual({
      localBackfillRows: [
        { id: 'backfill', play_options: { submission_source: 'local_backfill' } },
      ],
      retainedScoreIds: ['normal'],
    })
  })

  test('reads arrange options from new and legacy play options', () => {
    expect(
      __test.arrangeOptionsFromPlayOptions({
        option: 'random',
        arrange_1p: 'f-random',
        arrange_2p: 'mf-random',
      }),
    ).toEqual({ arrange_1p: 'f-random', arrange_2p: 'mf-random' })

    expect(__test.arrangeOptionsFromPlayOptions({ option: 'random' })).toEqual({
      arrange_1p: 'random',
      arrange_2p: undefined,
    })
  })

  test('keeps complete ranking judge breakdowns and rejects legacy invalid values', () => {
    expect(
      __test.rankingJudges({
        fast: { pgreat: 10, great: 3, good: 2, bad: 1, poor: 4, empty_poor: 5 },
        slow: { pgreat: 20, great: 6, good: 1, bad: 2, poor: 3, empty_poor: 0 },
      }),
    ).toEqual({
      fast: { pgreat: 10, great: 3, good: 2, bad: 1, poor: 4, empty_poor: 5 },
      slow: { pgreat: 20, great: 6, good: 1, bad: 2, poor: 3, empty_poor: 0 },
    })
    expect(__test.rankingJudges({ fast: {}, slow: {} })).toBeUndefined()
    expect(
      __test.rankingJudges({
        fast: { pgreat: -1, great: 0, good: 0, bad: 0, poor: 0, empty_poor: 0 },
        slow: { pgreat: 0, great: 0, good: 0, bad: 0, poor: 0, empty_poor: 0 },
      }),
    ).toBeUndefined()
  })

  test('rebuilds aggregate best rows from score history', () => {
    const rebuilt = __test.bestRowsFromHistory([
      {
        ...rankingRow({ score_id: 'hard-score', ex_score: 2000, clear_type: 'Hard' }),
        id: 'hard-score',
      },
      {
        ...rankingRow({
          score_id: 'fc-score',
          ex_score: 1900,
          clear_type: 'FullCombo',
          clear_rank: 7,
          max_combo: 1000,
          min_bp: 0,
        }),
        id: 'fc-score',
      },
    ])

    expect(rebuilt).toHaveLength(1)
    expect(rebuilt[0]?.score_id).toBe('hard-score')
    expect(rebuilt[0]?.clear_type).toBe('FullCombo')
    expect(rebuilt[0]?.best_clear_score_id).toBe('fc-score')
  })

  test('groups cleanup rebuilds by the complete ranking bucket', () => {
    expect(
      __test.uniqueBestScoreKeys([
        {
          chart_sha256: 'chart-a',
          ln_policy: 'AutoLn',
          double_option: 'off',
          rule_mode: 'Beatoraja',
          scoring: 'bms_ex_score_v1',
        },
        {
          chart_sha256: 'chart-a',
          ln_policy: 'AutoLn',
          double_option: 'off',
          rule_mode: 'Beatoraja',
          scoring: 'bms_ex_score_v1',
        },
        {
          chart_sha256: 'chart-a',
          ln_policy: 'ForceLn',
          double_option: 'off',
          rule_mode: 'Beatoraja',
          scoring: 'bms_ex_score_v1',
        },
      ]),
    ).toEqual([
      {
        chartSha256: 'chart-a',
        lnPolicy: 'AutoLn',
        doubleOption: 'off',
        ruleMode: 'Beatoraja',
        scoring: 'bms_ex_score_v1',
      },
      {
        chartSha256: 'chart-a',
        lnPolicy: 'ForceLn',
        doubleOption: 'off',
        ruleMode: 'Beatoraja',
        scoring: 'bms_ex_score_v1',
      },
    ])
  })
})

describe('verification status', () => {
  test('classifies signed local history separately from signed gameplay', () => {
    expect(
      __test.verificationStatusForSignedSubmission({ play_options: { device_type: 'keyboard' } }),
    ).toBe('verified_play')
    expect(
      __test.verificationStatusForSignedSubmission({
        play_options: { device_type: 'keyboard', submission_source: 'local_backfill' },
      }),
    ).toBe('signed_backfill')
  })
})

describe('score submission metadata', () => {
  test('keeps FLIP separately while retaining its off ranking bucket', () => {
    expect(
      __test.scoreSubmissionMetadata({
        device_type: 'keyboard',
        double_option: 'off',
        applied_double_option: 'flip',
        source_kind: 'beatoraja',
      }),
    ).toEqual({
      doubleOption: 'off',
      appliedDoubleOption: 'flip',
      sourceKind: 'beatoraja',
    })
  })

  test('uses compatible defaults for older score submissions', () => {
    expect(
      __test.scoreSubmissionMetadata({ device_type: 'keyboard', double_option: 'battle' }),
    ).toEqual({
      doubleOption: 'battle',
      appliedDoubleOption: 'battle',
      sourceKind: 'local',
    })
  })

  test('rejects an applied option outside the ranking bucket', () => {
    expect(() =>
      __test.scoreSubmissionMetadata({
        device_type: 'keyboard',
        double_option: 'battle',
        applied_double_option: 'flip',
      }),
    ).toThrow('does not match')
  })
})

describe('course score bounds', () => {
  test('rejects scores and combos above the course maximum', () => {
    const payload = baseCourseSubmission()
    payload.result.ex_score = payload.result.max_ex_score + 1
    expect(() => validateCourseScoreSubmission(payload)).toThrow('exceeds')
    payload.result.ex_score = 320
    payload.result.max_combo = payload.result.max_ex_score / 2 + 1
    expect(() => validateCourseScoreSubmission(payload)).toThrow('exceeds')
  })
})

describe('score seed validation', () => {
  test('accepts signed 64-bit decimal strings and legacy safe integers', () => {
    expect(() =>
      __test.validateSeedOptions({ seed: '1783820891178268800', random_seed: 42 }),
    ).not.toThrow()
  })

  test('rejects unsafe JSON numbers and invalid decimal strings', () => {
    expect(() => __test.validateSeedOptions({ seed: 1_783_820_891_178_268_800 })).toThrow(
      'play_options.seed is invalid',
    )
    expect(() => __test.validateSeedOptions({ random_seed: '12.5' })).toThrow(
      'play_options.random_seed is invalid',
    )
  })
})

describe('idempotent score response', () => {
  test('returns the stored score without reporting a best-score update', () => {
    expect(
      __test.idempotentScoreResponse({
        id: 'existing-score',
        serverReceivedAt: new Date('2026-07-11T03:00:00.000Z'),
      }),
    ).toEqual({
      accepted: true,
      score_id: 'existing-score',
      best_updated: false,
      updated_fields: {
        ex_score: false,
        clear: false,
        max_combo: false,
        min_bp: false,
        min_cb: false,
      },
      server_received_at: '2026-07-11T03:00:00.000Z',
    })
  })
})

describe('score attestation validation', () => {
  test('requires a score id, purpose, and evidence object', () => {
    expect(() => validateScoreAttestation({})).toThrow('score_id is required')
    expect(() =>
      validateScoreAttestation({ score_id: 'score-1', purpose: 'other', evidence: {} }),
    ).toThrow('purpose is invalid')
    expect(
      validateScoreAttestation({
        score_id: 'score-1',
        purpose: 'score_attestation',
        evidence: {},
      }),
    ).toMatchObject({ score_id: 'score-1' })
  })
})

describe('database error classification', () => {
  test('detects D1 unique constraint errors wrapped by drizzle', () => {
    const cause = new Error(
      'D1_ERROR: UNIQUE constraint failed: scores.player_id, scores.idempotency_key: SQLITE_CONSTRAINT',
    )
    const error = new Error('Failed query: insert into "scores" ...', { cause })

    expect(isUniqueConstraintError(error)).toBe(true)
  })

  test('ignores non-constraint query errors', () => {
    const cause = new Error('D1_ERROR: database is locked')
    const error = new Error('Failed query: select * from scores', { cause })

    expect(isUniqueConstraintError(error)).toBe(false)
  })

  test('ignores foreign key constraint errors', () => {
    const cause = new Error('D1_ERROR: FOREIGN KEY constraint failed: SQLITE_CONSTRAINT')
    const error = new Error('Failed query: insert into "best_course_scores" ...', { cause })

    expect(isUniqueConstraintError(error)).toBe(false)
  })
})

describe('course score validation', () => {
  test('retains MIDI device information in course submissions', () => {
    const payload = baseCourseSubmission()
    payload.play_options.device_type = 'midi'
    expect(validateCourseScoreSubmission(payload).play_options.device_type).toBe('midi')
    const invalid = { ...payload, play_options: { device_type: 'mixed' } }
    expect(() => validateCourseScoreSubmission(invalid)).toThrow('device_type is invalid')
  })

  test('accepts a decimal string random seed', () => {
    const payload = baseCourseSubmission()
    payload.play_options.random_seed = '1783820891178268800'

    expect(validateCourseScoreSubmission(payload).play_options.random_seed).toBe(
      '1783820891178268800',
    )
  })

  test('normalizes legacy snake_case ln policy settings', () => {
    const payload = baseCourseSubmission({ lnPolicy: 'auto_hcn' })

    const validated = validateCourseScoreSubmission(payload)

    expect(validated.rule.ln_policy).toBe('AutoHcn')
  })

  test('keeps canonical ln policy settings', () => {
    const payload = baseCourseSubmission({ lnPolicy: 'ForceCn' })

    const validated = validateCourseScoreSubmission(payload)

    expect(validated.rule.ln_policy).toBe('ForceCn')
  })

  test('rejects invalid course ln policy settings', () => {
    const payload = baseCourseSubmission({ lnPolicy: 'auto' })

    expect(() => validateCourseScoreSubmission(payload)).toThrow('rule.ln_policy is invalid')
  })

  test('rejects invalid course rule modes', () => {
    const payload = baseCourseSubmission()
    payload.rule.rule_mode = 'Unknown' as never

    expect(() => validateCourseScoreSubmission(payload)).toThrow('rule_mode is invalid')
  })

  test('accepts a completed course without an achieved trophy', () => {
    const payload = baseCourseSubmission()
    payload.result.course_clear = false

    expect(validateCourseScoreSubmission(payload).result.clear).toBe('Normal')
  })

  test('rejects NoPlay for a completed course', () => {
    const payload = baseCourseSubmission()
    payload.result.course_clear = false
    payload.result.clear = 'NoPlay'

    expect(() => validateCourseScoreSubmission(payload)).toThrow(
      'result.clear must be Normal for the final course state',
    )
  })

  test('rejects an invalid course play time before saving', () => {
    const payload = baseCourseSubmission()
    payload.result.played_at = 9e12
    expect(() => validateCourseScoreSubmission(payload)).toThrow('result.played_at')
  })

  test('accepts a failed course with a partial result', () => {
    const payload = baseCourseSubmission()
    payload.result.clear = 'Failed'
    payload.result.course_clear = false
    payload.result.course_failed = true
    payload.result.played_entries = 1
    payload.result.entries = payload.result.entries.slice(0, 1)

    expect(validateCourseScoreSubmission(payload).result.clear).toBe('Failed')
  })

  test('rejects a clear lamp for a failed course', () => {
    const payload = baseCourseSubmission()
    payload.result.course_clear = false
    payload.result.course_failed = true

    expect(() => validateCourseScoreSubmission(payload)).toThrow(
      'result.clear must be Failed for the final course state',
    )
  })

  test('rejects a partial non-failed course', () => {
    const payload = baseCourseSubmission()
    payload.result.played_entries = 1
    payload.result.entries = payload.result.entries.slice(0, 1)

    expect(() => validateCourseScoreSubmission(payload)).toThrow(
      'a non-failed course must include every chart',
    )
  })

  test('rejects a played entry count that differs from entries', () => {
    const payload = baseCourseSubmission()
    payload.result.played_entries = 1

    expect(() => validateCourseScoreSubmission(payload)).toThrow(
      'result.entries length must match result.played_entries',
    )
  })

  test('accepts neither assist lamp on a failed course or a different gauge', () => {
    for (const clear of ['LightAssistEasy', 'AssistEasy']) {
      const payload = baseCourseSubmission()
      payload.result.clear = clear
      payload.rule.gauge = 'Easy'
      expect(() => validateCourseScoreSubmission(payload)).toThrow('result.clear must be Easy')

      payload.rule.gauge = 'AssistEasy'
      payload.result.course_clear = false
      payload.result.course_failed = true
      expect(() => validateCourseScoreSubmission(payload)).toThrow('result.clear must be Failed')
    }
  })

  test('derives the completed course lamp from the final gauge', () => {
    const cases = [
      ['AssistEasy', 'LightAssistEasy'],
      ['AssistEasy', 'AssistEasy'],
      ['Easy', 'Easy'],
      ['Normal', 'Normal'],
      ['Class', 'Normal'],
      ['Hard', 'Hard'],
      ['ExClass', 'Hard'],
      ['ExHard', 'ExHard'],
      ['Hazard', 'ExHard'],
      ['ExHardClass', 'ExHard'],
    ] as const

    for (const [gauge, clear] of cases) {
      const payload = baseCourseSubmission()
      payload.rule.gauge = gauge
      payload.result.clear = clear

      expect(validateCourseScoreSubmission(payload).result.clear).toBe(clear)
    }
  })
})

function rankingRow(overrides: Partial<ReturnType<typeof baseRankingRow>> = {}) {
  const scoreId = overrides.score_id ?? 'score-1'
  return {
    ...baseRankingRow(),
    best_ex_score_id: scoreId,
    best_clear_score_id: scoreId,
    best_max_combo_score_id: scoreId,
    best_min_bp_score_id: scoreId,
    best_min_cb_score_id: scoreId,
    ...overrides,
  }
}

function baseRankingRow() {
  return {
    player_id: 'player-1',
    chart_sha256: 'a'.repeat(64),
    score_id: 'score-1',
    best_ex_score_id: 'score-1',
    best_clear_score_id: 'score-1',
    best_max_combo_score_id: 'score-1',
    best_min_bp_score_id: 'score-1',
    best_min_cb_score_id: 'score-1',
    ex_score: 1000,
    clear_type: 'Normal',
    clear_rank: 4,
    max_combo: 500,
    min_bp: 30,
    min_cb: 25,
    server_received_at: new Date('2026-01-01T00:00:00Z'),
    gauge: 'Normal',
    ln_policy: 'AutoLn' as const,
    effective_ln_mode: 'ln' as const,
    double_option: 'off' as const,
    rule_mode: 'Beatoraja' as const,
    scoring: 'bms_ex_score_v1' as const,
    device_type: 'keyboard' as const,
    played_at: '2026-01-01T00:00:00.000Z',
    verification: 'unverified' as const,
  }
}

function baseCourseSubmission({ lnPolicy = 'AutoLn' }: { lnPolicy?: string } = {}) {
  const charts = ['a'.repeat(64), 'b'.repeat(64)]
  const constraints = { gauge: 'Class', ln: 'Off' }
  return {
    client: { name: 'BMZ', version: '0.1.0', platform: 'windows' },
    course: {
      course_hash: computeCourseHash(charts, constraints),
      title: 'Dan 1',
      kind: 'dan' as const,
      charts,
      constraints,
    },
    rule: {
      gauge: 'Class',
      ln_policy: lnPolicy,
      rule_mode: 'Beatoraja' as const,
      scoring: 'bms_ex_score_v1' as const,
    },
    result: {
      clear: 'Normal',
      course_clear: true,
      course_failed: false,
      played_entries: 2,
      ex_score: 320,
      max_ex_score: 400,
      max_combo: 200,
      bp: 4,
      judges: {
        pgreat: 150,
        great: 20,
        good: 0,
        bad: 2,
        poor: 2,
        empty_poor: 0,
      },
      gauge_value: 78,
      entries: [
        {
          sha256: charts[0],
          ex_score: 160,
          max_combo: 100,
          bp: 2,
          clear: 'Normal',
          gauge_end: 62,
        },
        {
          sha256: charts[1],
          ex_score: 160,
          max_combo: 100,
          bp: 2,
          clear: 'Normal',
          gauge_end: 78,
        },
      ],
      played_at: 1_767_225_600,
    },
    play_options: { device_type: 'keyboard' },
    idempotency_key: 'course-test',
  }
}
