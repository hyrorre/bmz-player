import { describe, expect, test } from 'bun:test'
import type { IrScoreSubmission } from '../../../shared/types/ir'
import { validateScoreSubmission } from './common'

function submission(): IrScoreSubmission {
  const counts = { pgreat: 0, great: 0, good: 0, bad: 0, poor: 0, empty_poor: 0 }
  return {
    client: { name: 'BMZ', version: 'test', platform: 'linux' },
    chart: { sha256: 'a'.repeat(64) },
    rule: {
      play_mode: 'normal',
      key_mode: '7k',
      gauge: 'normal',
      ln_policy: 'ForceLn',
      effective_ln_mode: 'ln',
      rule_mode: 'Beatoraja',
      judge_algorithm: 'combo',
      scoring: 'bms_ex_score_v1',
    },
    result: {
      clear: 'Failed',
      played_at: 1234567890,
      notes: 100,
      ex_score: 70,
      max_combo: 30,
      min_bp: 1,
      min_cb: 1,
      pass_notes: 45,
      judges: { fast: { ...counts, pgreat: 30, great: 10, bad: 5, empty_poor: 200 }, slow: counts },
    },
    play_options: { device_type: 'keyboard' },
    idempotency_key: 'validation-test',
  }
}

describe('score submission consistency', () => {
  test('validates play times without rewriting the signed result', () => {
    for (const played_at of [undefined, null, 0, 1_700_000_000, '2023-11-14T22:13:20Z']) {
      const payload = submission()
      payload.result.played_at = played_at
      expect(validateScoreSubmission(payload).result.played_at).toBe(played_at)
    }
    for (const played_at of ['', 'not-a-date', 9e12, -9e12, Infinity, true, []]) {
      const payload = submission()
      Object.assign(payload.result, { played_at })
      expect(() => validateScoreSubmission(payload)).toThrow('result.played_at')
    }
  })

  test('accepts MIDI as an input device and rejects unknown values', () => {
    const payload = submission()
    payload.play_options.device_type = 'midi'
    expect(validateScoreSubmission(payload).play_options.device_type).toBe('midi')
    for (const device_type of ['mixed', ['midi']]) {
      const invalid = { ...payload, play_options: { device_type } }
      expect(() => validateScoreSubmission(invalid)).toThrow('device_type is invalid')
    }
  })

  test('replay declarations require a file hash and supported format', () => {
    const payload = submission()
    for (const format of ['bmz-replay-v1', 'bmz-replay-gzip-v1']) {
      payload.replay = { format, hash: 'a'.repeat(64) }
      expect(validateScoreSubmission(payload)).toBe(payload)
      payload.replay.hash = 'bad'
      expect(() => validateScoreSubmission(payload)).toThrow('replay.hash')
    }
    payload.replay = { format: 'unknown', hash: 'a'.repeat(64) }
    expect(() => validateScoreSubmission(payload)).toThrow('replay.format')
  })

  test('accepts native HLN, mixed branches and partial interpretation without relaxing score arithmetic', () => {
    const payload = submission()
    payload.rule.ln_policy = 'ForceHln'
    payload.rule.effective_ln_mode = 'hln'
    payload.chart.ln_profile = { has_defined_hln: true }
    payload.chart.kaleid = {
      version: 1,
      declared: { conditional: true },
      source: { conditional: true, hln: true },
      effective: { conditional: true, hln: true },
      diagnostics: ['unmatched free-zone endpoint ignored'],
    }
    payload.play_options.kaleid = {
      reference_total: 10,
      actual_total: 100,
      branches: [{ block: 0, branch: 1, time: 1000000 }],
    }
    expect(validateScoreSubmission(payload)).toBe(payload)
    payload.result.ex_score += 1
    expect(() => validateScoreSubmission(payload)).toThrow('does not match')
  })

  test('accepts uniform AUTO normalized to FORCE and continues accepting old AUTO buckets', () => {
    for (const [auto, force, mode, flag] of [
      ['AutoLn', 'ForceLn', 'ln', 'has_defined_ln'],
      ['AutoCn', 'ForceCn', 'cn', 'has_defined_cn'],
      ['AutoHcn', 'ForceHcn', 'hcn', 'has_defined_hcn'],
    ] as const) {
      for (const policy of [auto, force]) {
        const payload = submission()
        payload.chart.ln_profile = {
          has_undefined_ln: true,
          has_defined_ln: false,
          has_defined_cn: false,
          has_defined_hcn: false,
          [flag]: true,
        }
        payload.rule.ln_policy = policy
        payload.rule.effective_ln_mode = mode
        expect(validateScoreSubmission(payload)).toBe(payload)
        expect(payload.chart.ln_profile.has_undefined_ln).toBe(true)
      }
    }
  })

  test('accepts LR2 backfill whose POOR includes empty POOR, keeping other bounds', () => {
    const payload = submission()
    Object.assign(payload.result, { notes: 128, pass_notes: 128, ex_score: 222, max_combo: 64 })
    payload.result.judges.fast = {
      pgreat: 100,
      great: 22,
      good: 3,
      bad: 2,
      poor: 10,
      empty_poor: 0,
    }
    payload.play_options.source_kind = 'lr2'
    payload.play_options.submission_source = 'local_backfill'
    expect(validateScoreSubmission(payload)).toBe(payload)
    payload.play_options.source_kind = 'beatoraja'
    expect(() => validateScoreSubmission(payload)).toThrow('judges exceeds')
    payload.play_options.source_kind = 'lr2'
    payload.result.judges.fast.good = 30
    expect(() => validateScoreSubmission(payload)).toThrow('judges exceeds')
    payload.result.judges.fast.good = 3
    payload.result.ex_score = 223
    expect(() => validateScoreSubmission(payload)).toThrow('does not match')
  })

  test('accepts partial failed plays, empty POOR and independent imported BP/CB minima', () => {
    for (const source of ['local', 'lr2', 'beatoraja']) {
      const payload = submission()
      payload.play_options.source_kind = source
      payload.play_options.submission_source = 'local_backfill'
      expect(validateScoreSubmission(payload)).toBe(payload)
    }
  })

  test.each([
    ['ex_score', 1_000_000_000],
    ['ex_score', 69],
    ['max_combo', 101],
    ['pass_notes', 101],
    ['notes', 40],
    ['min_bp', Number.MAX_SAFE_INTEGER + 1],
    ['min_cb', -1],
    ['ex_score', 0.5],
  ] as const)('rejects inconsistent %s=%s', (key, value) => {
    const payload = submission()
    payload.result[key] = value
    expect(() => validateScoreSubmission(payload)).toThrow()
  })

  test('rejects extra judged notes and forged EX scores even for backfill', () => {
    const payload = submission()
    payload.result.judges.slow.poor = 100
    expect(() => validateScoreSubmission(payload)).toThrow('result.judges exceeds')
    payload.result.judges.slow.poor = 0
    payload.play_options.submission_source = 'local_backfill'
    payload.play_options.source_kind = 'lr2'
    payload.result.ex_score = 200
    expect(() => validateScoreSubmission(payload)).toThrow('does not match')
  })
})
