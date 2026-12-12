// ForceHln is a canonical native-HLN score bucket, not an additional player setting.
export type LnScorePolicy =
  'AutoLn' | 'AutoCn' | 'AutoHcn' | 'ForceLn' | 'ForceCn' | 'ForceHcn' | 'ForceHln'

export type EffectiveLnMode = 'ln' | 'cn' | 'hcn' | 'hln'

export type IrRankingScope = 'global' | 'self_and_rivals' | 'rivals' | 'self' | 'around_self'

export type IrVerificationStatus = 'unverified' | 'signed_backfill' | 'verified_play'

export type IrDeviceType = (typeof import('../constants/ir').IR_DEVICE_TYPES)[number]

export type IrDoubleOption = 'off' | 'battle' | 'battle_auto_scratch'

export type IrAppliedDoubleOption = 'off' | 'flip' | 'battle' | 'battle_auto_scratch'

export type IrScoreSourceKind = 'local' | 'beatoraja' | 'lr2' | 'lr2oraja' | 'lr2oraja_dx'

export type IrRuleMode = 'Beatoraja' | 'Lr2Oraja' | 'Dx'

export interface IrChartLnProfile {
  has_undefined_ln: boolean
  has_defined_ln: boolean
  has_defined_cn: boolean
  has_defined_hcn: boolean
  has_defined_hln: boolean
}

export interface IrArrangeOptions {
  arrange_1p?: string
  arrange_2p?: string
}

export interface KaleidProvenance {
  version: number
  declared: Record<string, boolean>
  source: Record<string, boolean>
  effective: Record<string, boolean>
  diagnostics: string[]
}

export interface IrScoreSubmission {
  client: {
    name: string
    version: string
    platform: string
  }
  chart: {
    sha256: string
    md5?: string | null
    ln_profile?: Partial<IrChartLnProfile>
    kaleid?: KaleidProvenance
    title?: string
    subtitle?: string | null
    genre?: string | null
    artist?: string | null
    subartists?: string[]
    mode?: string
    level?: number | null
    difficulty?: string | null
    total?: number | null
    judge?: number | null
    bpm?: {
      min?: number | null
      max?: number | null
    }
    notes?: {
      total?: number
      ln?: number
      cn?: number
      hcn?: number
      hln?: number
      mine?: number
    }
    features?: Record<string, boolean>
    urls?: {
      source?: string | null
      append?: string | null
    }
    headers?: Record<string, string>
  }
  rule: {
    play_mode: string
    key_mode: string
    gauge: string
    ln_policy: LnScorePolicy
    effective_ln_mode: EffectiveLnMode
    rule_mode: IrRuleMode
    judge_algorithm: string
    scoring: 'bms_ex_score_v1'
  }
  result: {
    clear: string
    /** ISO 文字列、または BMZ client からの unix 秒。 */
    played_at?: string | number | null
    duration_ms?: number | null
    judges: {
      fast: IrJudgeCounts
      slow: IrJudgeCounts
    }
    ex_score: number
    avg_judge_ms?: number | null
    max_combo: number
    notes: number
    pass_notes?: number
    min_bp: number
    min_cb: number
  }
  play_options: {
    device_type: IrDeviceType
    double_option?: IrDoubleOption
    applied_double_option?: IrAppliedDoubleOption
    source_kind?: IrScoreSourceKind
    option?: string
    arrange_1p?: string
    arrange_2p?: string
    /** Current clients use decimal strings; numbers are accepted for legacy payloads. */
    seed?: string | number
    /** Current clients use decimal strings; numbers are accepted for legacy payloads. */
    random_seed?: string | number
  } & Record<string, unknown>
  replay?: {
    hash?: string | null
    format?: string | null
    upload_intent?: string | null
  }
  evidence?: Record<string, unknown>
  idempotency_key: string
}

export interface IrJudgeCounts {
  pgreat: number
  great: number
  good: number
  bad: number
  poor: number
  empty_poor: number
}

export interface IrJudges {
  fast: IrJudgeCounts
  slow: IrJudgeCounts
}

export interface IrPreviousBest {
  clear_type: string
  ex_score: number
  max_combo: number
  min_bp: number
  min_cb: number
}

export interface IrSubmitResponse {
  accepted: boolean
  score_id: string
  best_updated: boolean
  updated_fields: {
    ex_score: boolean
    clear: boolean
    max_combo: boolean
    min_bp: boolean
    min_cb: boolean
  }
  server_received_at: string
  previous_best?: IrPreviousBest | null
  rankings?: Partial<Record<IrRankingScope, IrScopedRankingResponse>>
}

/** `POST /api/v1/scores/batch` の要求。各要素は `POST /api/v1/scores` と同じ payload。 */
export interface IrBatchScoreSubmission {
  scores: IrScoreSubmission[]
}

/**
 * バッチ内の1スコアの処理結果。
 *
 * - `created`: 履歴へ新しく保存した。ランキングへの受理は `accepted` で表す。
 * - `existing`: 同じ `idempotency_key` のスコアが保存済みだった。履歴とベストは変えていない。
 * - `rejected`: 同じ内容では受理しない（検証・署名・譜面の制限・key の衝突・バージョン）。
 * - `failed`: サーバー側の一時的な失敗。保存していないため、同じ key と payload で再送する。
 */
export type IrBatchScoreStatus = 'created' | 'existing' | 'rejected' | 'failed'

export interface IrBatchScoreError {
  /** 単曲APIが同じスコアに返す HTTP status。 */
  status: number
  message: string
  /** `CHART_BLOCKED` 等のモデレーションのコード、または `INVALID_PAYLOAD` 等の分類。 */
  code?: string
  /** `CLIENT_VERSION_UNSUPPORTED` のときの最低バージョン。 */
  minimum_version?: string
}

export interface IrBatchScoreResult {
  /** 要求の `scores` での位置（0始まり）。 */
  index: number
  /** 要求の `idempotency_key`。文字列でなかった場合は null。 */
  idempotency_key: string | null
  status: IrBatchScoreStatus
  /** `created` / `existing` のときの、単曲APIと同じ登録結果。 */
  accepted?: boolean
  score_id?: string
  best_updated?: boolean
  updated_fields?: IrSubmitResponse['updated_fields']
  server_received_at?: string
  /** `rejected` / `failed` の理由。 */
  error?: IrBatchScoreError
}

/** 要求と同じ順序・同じ件数の結果。ランキングと `previous_best` は返さない。 */
export interface IrBatchSubmitResponse {
  results: IrBatchScoreResult[]
}

export interface IrScopedRankingResponse {
  succeeded: boolean
  /** 最新ランキング上で、送信スコアを除いた自己ベストを仮に置いた全体順位。 */
  previous_rank?: number
  data?: IrRanking
  error?: string
}

export interface IrRanking {
  chart: {
    sha256: string
  }
  rule: {
    scoring: string
    gauge?: string
    ln_policy?: LnScorePolicy
    effective_ln_mode?: EffectiveLnMode
    double_option?: IrDoubleOption
    rule_mode?: IrRuleMode
  }
  ranking: {
    scope: IrRankingScope
    sort: 'ex_score_desc'
    /** 全プレイヤー中のクリア率 (%)。スコアが無い場合は null。 */
    clear_rate: number | null
    entries: IrRankingEntry[]
    self?: {
      rank: number
      score_id: string
      included_in_entries: boolean
      entry?: IrRankingEntry
    }
    pagination: {
      limit: number
      offset: number
      /** scope 内の総エントリ数。 */
      total: number
      has_more: boolean
    }
  }
}

export interface IrRankingEntry {
  rank: number
  scope_rank: number
  player: {
    id: string
    display_name: string
  }
  score: {
    score_id: string
    clear: string
    ex_score: number
    /** Maximum EX score of the attempt that supplied ex_score. */
    max_ex_score?: number | null
    max_combo: number
    /** Scoring note count of the attempt that supplied max_combo. */
    max_combo_notes?: number | null
    min_bp: number
    min_cb: number
    gauge: string
    ln_policy: LnScorePolicy
    double_option: IrDoubleOption
    rule_mode: IrRuleMode
    device_type: IrDeviceType
    arrange_1p?: string
    arrange_2p?: string
    played_at: string | null
    verification: IrVerificationStatus
    /** Highest EX-score attempt's judgement breakdown. Absent on legacy rows. */
    judges?: IrJudges
    source_score_ids?: {
      ex_score: string
      clear: string
      max_combo: string
      min_bp: string
      min_cb: string
    }
  }
  stats?: {
    play_count: number
    clear_count: number
  }
  relation: {
    is_self: boolean
    is_rival: boolean
  }
}

export interface SelfChartScoreDeleteBucketSummary {
  ln_policy: LnScorePolicy
  double_option: IrDoubleOption
  rule_mode: IrRuleMode
  scoring: 'bms_ex_score_v1'
  count: number
}

export interface SelfChartScoreDeleteSummary {
  player_id: string
  chart_sha256: string
  revision: number
  total_count: number
  buckets: SelfChartScoreDeleteBucketSummary[]
}

export interface IrScoreHistoryResult {
  chart: {
    sha256: string
  }
  rule: {
    scoring: string
    ln_policy?: LnScorePolicy
    double_option?: IrDoubleOption
    rule_mode?: IrRuleMode
  }
  scores: IrScoreHistoryEntry[]
  pagination: {
    limit: number
    offset: number
    total: number
    has_more: boolean
  }
}

export interface IrOwnScoreHistoryCursor {
  server_received_at_ms: number
  score_id: string
}

export interface IrScoreHistoryEntry {
  score_id: string
  clear: string
  ex_score: number
  max_ex_score?: number | null
  max_combo: number
  min_bp: number
  min_cb: number
  bp: number
  cb: number
  gauge: string
  ln_policy: LnScorePolicy
  double_option: IrDoubleOption
  applied_double_option: IrAppliedDoubleOption
  source_kind: IrScoreSourceKind
  rule_mode: IrRuleMode
  device_type: IrDeviceType
  arrange_1p?: string
  arrange_2p?: string
  played_at: string | null
  server_received_at: string
  verification: IrVerificationStatus
}

export interface IrOwnScoreHistoryResult {
  scores: IrOwnScoreHistoryEntry[]
  pagination: {
    limit: number
    offset: number
    total: number
    has_more: boolean
    next_cursor?: IrOwnScoreHistoryCursor
  }
}

export interface IrOwnScoreHistoryEntry {
  auto_scratch_scoring?: 'unscored'
  score_id: string
  /** 投稿時のidempotency key。クライアントが自分の投稿をローカル履歴へ紐付けるために返す。 */
  idempotency_key: string
  chart_sha256: string
  clear: string
  ex_score: number
  max_combo: number
  min_bp: number
  min_cb: number
  bp: number
  cb: number
  gauge: string
  ln_policy: LnScorePolicy
  double_option: IrDoubleOption
  applied_double_option: IrAppliedDoubleOption
  source_kind: IrScoreSourceKind
  rule_mode: IrRuleMode
  judges: {
    fast: {
      pgreat: number
      great: number
      good: number
      bad: number
      poor: number
      empty_poor: number
    }
    slow: {
      pgreat: number
      great: number
      good: number
      bad: number
      poor: number
      empty_poor: number
    }
  }
  notes: number
  pass_notes: number
  duration_ms: number | null
  device_type: IrDeviceType
  arrange_1p?: string
  arrange_2p?: string
  random_seed?: number | string
  seed_scheme?: string
  assist_mask?: number
  played_at: number | null
  server_received_at: number
  verification: IrVerificationStatus
  replay_hash?: string
}

export type IrDailyMode = 'all'

export interface IrDailyReport {
  player: {
    id: string
    display_name: string
  }
  date: string
  mode: IrDailyMode
  timezone: 'Asia/Tokyo'
  boundary_minutes: number
  range: {
    start: string
    end: string
  }
  summary: {
    play_notes: number
    clear_count: number
    play_count: number
    chart_count: number
    /** 全プレイの EX score / (全プレイの notes * 2) を百分率で返す。 */
    accuracy: number | null
    /** duration_ms があるプレイだけを合計する。 */
    play_time_ms: number
    play_time_unknown_count: number
  }
  charts: IrDailyChartResult[]
}

export interface IrDailyChartResult {
  chart: {
    sha256: string
    md5: string | null
    title: string
    subtitle: string | null
    artist: string
    mode: string
    level: number | null
    difficulty: string | null
    notes: number
  }
  /** 難易度表同期データとの突合結果。未同期時は空配列。 */
  difficulty_labels: IrDifficultyLabel[]
  rules: IrDailyRuleResult[]
}

export interface IrDifficultyLabel {
  table_id: string
  table_name: string
  symbol: string
  level: string
}

export interface IrDifficultyTable {
  id: string
  name: string
  symbol: string
}

export interface IrDifficultyTableOption extends IrDifficultyTable {
  /** Previous public ID accepted by links using difficulty_table. */
  legacy_id?: string
  levels: string[]
}

export type IrDistributionMode = 'lamp' | 'score'

export interface IrDifficultyDistribution {
  player: { id: string; display_name: string }
  tables: IrDifficultyTable[]
  table: IrDifficultyTable | null
  levels: {
    level: string
    total: number
    segments: {
      rank: number
      count: number
      first_page?: IrDistributionChart[]
    }[]
  }[]
}

export interface IrDistributionChart {
  id: string
  /** Null when the chart is only present in the synced difficulty table. */
  sha256: string | null
  title: string
  subtitle: string | null
  artist: string | null
}

export interface IrDistributionCharts {
  charts: IrDistributionChart[]
  pagination: IrRanking['ranking']['pagination']
}

export interface IrDailyRuleResult {
  rule: {
    ln_policy: string
    double_option: IrDoubleOption
    rule_mode: IrRuleMode
    scoring: string
  }
  plays: number
  before: IrDailyBestSnapshot
  after: IrDailyBestSnapshot
  updated_fields: {
    clear: boolean
    ex_score: boolean
    min_bp: boolean
  }
}

export interface IrDailyBestSnapshot {
  clear: {
    type: string
    rank: number
  } | null
  ex_score: number | null
  /** ex_score を記録した同じ score 行の notes。スコア率計算に使う。 */
  ex_score_notes: number | null
  min_bp: number | null
}

export interface IrRivalProfile {
  id: string
  display_name: string
  bio: string | null
}

export interface IrRivalEntry {
  player_id: string
  relation_type: 'rival'
  created_at: string
  profile: IrRivalProfile | null
}

export interface IrRivalsResponse {
  rivals: IrRivalEntry[]
  reverse_rivals: IrRivalEntry[]
}

export interface IrRivalBestScore {
  chart_sha256: string
  ln_policy: LnScorePolicy
  double_option: IrDoubleOption
  ex_score: number
  clear_type: string
  max_combo: number
  min_bp: number
  arrange_1p?: string
  arrange_2p?: string
  applied_double_option?: IrAppliedDoubleOption | null
  /** Packed beatoraja_24bit_v1 seed. */
  play_seed?: number
}

export interface IrRivalBestScoresPage {
  scores: IrRivalBestScore[]
  next_cursor: string | null
}

export type IrRivalComparisonOutcome = 'win' | 'loss' | 'draw'

export interface IrRivalComparison {
  players: {
    self: { id: string; display_name: string }
    rival: { id: string; display_name: string }
  }
  summary: {
    ex_score: { wins: number; losses: number; draws: number }
    min_bp: { wins: number; losses: number; draws: number }
  }
  comparisons: {
    chart: {
      sha256: string
      md5: string | null
      title: string
      subtitle: string | null
      artist: string | null
      mode: string
      level: number | null
      difficulty: string | null
    }
    difficulty_labels: IrDifficultyLabel[]
    rule: {
      ln_policy: LnScorePolicy
      double_option: IrDoubleOption
      rule_mode: IrRuleMode
      scoring: string
    }
    self: { score_id: string; ex_score: number; min_bp: number }
    rival: { score_id: string; ex_score: number; min_bp: number }
    difference: { ex_score: number; min_bp: number }
    outcome: {
      ex_score: IrRivalComparisonOutcome
      min_bp: IrRivalComparisonOutcome
    }
  }[]
  pagination: {
    limit: number
    offset: number
    total: number
    has_more: boolean
  }
}
