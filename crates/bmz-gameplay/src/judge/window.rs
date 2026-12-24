use bmz_chart::model::{JudgeRankEvent, JudgeRankKind, JudgeRankSpec};
use bmz_core::key_mode::RuleKeyMode;

use crate::rule::RuleMode;

use super::model::{JudgeWindow, JudgeWindows};

const BEATORAJA_NORMAL_JUDGE_RANK: [i32; 5] = [25, 50, 75, 100, 125];
const BEATORAJA_PMS_JUDGE_RANK: [i32; 5] = [33, 50, 70, 100, 133];
const BEATORAJA_NORMAL_FIX_JUDGE: [bool; 5] = [false, false, false, false, true];
const BEATORAJA_PMS_FIX_JUDGE: [bool; 5] = [true, false, false, true, true];

/// BMS `#RANK` 値を beatoraja 準拠の判定窓倍率 (%) に変換する。
pub fn judge_rank_to_percent(rank: i32) -> i32 {
    beatoraja_rank_to_percent_for_table(rank, BEATORAJA_NORMAL_JUDGE_RANK)
}

pub fn beatoraja_judge_rank_to_percent_for_keymode(rank: i32, key_mode: RuleKeyMode) -> i32 {
    let table = beatoraja_rank_table_for_keymode(key_mode);
    beatoraja_rank_to_percent_for_table(rank, table)
}

fn beatoraja_rank_to_percent_for_table(rank: i32, table: [i32; 5]) -> i32 {
    match rank {
        0..=4 => table[rank as usize],
        // beatoraja `BMSPlayerRule.validate`: 範囲外は NORMAL (#RANK 2) へフォールバック
        _ => table[2],
    }
}

/// BMSModel defaults an omitted BMS #RANK to NORMAL (2).
pub fn judge_rank_to_percent_optional(rank: Option<i32>) -> i32 {
    judge_rank_to_percent(rank.unwrap_or(2))
}

pub fn judge_rank_to_percent_for_rule_mode(rank: i32, rule_mode: RuleMode) -> i32 {
    match rule_mode {
        RuleMode::Lr2Oraja | RuleMode::Lr2 => lr2oraja_judge_rank_to_percent(rank),
        RuleMode::Beatoraja | RuleMode::Dx => judge_rank_to_percent(rank),
    }
}

pub fn judge_rank_to_percent_optional_for_rule_mode(rank: Option<i32>, rule_mode: RuleMode) -> i32 {
    match rule_mode {
        RuleMode::Lr2Oraja | RuleMode::Lr2 => {
            rank.map(lr2oraja_judge_rank_to_percent).unwrap_or(75)
        }
        RuleMode::Beatoraja | RuleMode::Dx => judge_rank_to_percent_optional(rank),
    }
}

pub fn judge_rank_spec_to_percent_optional_for_rule_mode(
    spec: Option<JudgeRankSpec>,
    rule_mode: RuleMode,
) -> i32 {
    judge_rank_spec_to_percent_optional_for_keymode_and_rule_mode(spec, RuleKeyMode::K7, rule_mode)
}

pub fn judge_rank_spec_to_percent_optional_for_keymode_and_rule_mode(
    spec: Option<JudgeRankSpec>,
    key_mode: RuleKeyMode,
    rule_mode: RuleMode,
) -> i32 {
    match rule_mode {
        RuleMode::Lr2Oraja | RuleMode::Lr2 => lr2oraja_judge_rank_spec_to_percent(spec),
        RuleMode::Beatoraja | RuleMode::Dx => beatoraja_judge_rank_spec_to_percent(spec, key_mode),
    }
}

/// SongData validates the percentage from the decoder again when loading the
/// chart. A tiny DEFEXRANK can round to zero, and a Java int can overflow.
pub fn loaded_judge_percent(percent: i32, rule: RuleMode) -> i32 {
    if percent <= 0 && matches!(rule, RuleMode::Beatoraja | RuleMode::Lr2Oraja) {
        100
    } else {
        percent
    }
}

fn beatoraja_judge_rank_spec_to_percent(spec: Option<JudgeRankSpec>, key_mode: RuleKeyMode) -> i32 {
    match spec {
        None => beatoraja_judge_rank_to_percent_for_keymode(2, key_mode),
        Some(JudgeRankSpec { value, kind: JudgeRankKind::BmsRank }) => {
            beatoraja_judge_rank_to_percent_for_keymode(value, key_mode)
        }
        Some(JudgeRankSpec { value, kind: JudgeRankKind::DefExRank }) => {
            let normal = beatoraja_judge_rank_to_percent_for_keymode(2, key_mode);
            if value > 0 { value.wrapping_mul(normal) / 100 } else { normal }
        }
        Some(JudgeRankSpec { value, kind: JudgeRankKind::BmsonJudgeRank }) if value > 0 => value,
        Some(JudgeRankSpec { kind: JudgeRankKind::BmsonJudgeRank, .. }) => 100,
    }
}

fn lr2oraja_judge_rank_to_percent(rank: i32) -> i32 {
    match rank {
        0 => 25,
        1 => 50,
        2 => 75,
        3 => 100,
        // 元祖 LR2 は #RANK 4 非対応で、NORMAL (#RANK 2) 相当にフォールバックする。
        4 => 75,
        _ => 75,
    }
}

fn lr2oraja_judge_rank_spec_to_percent(spec: Option<JudgeRankSpec>) -> i32 {
    match spec {
        None => 75,
        Some(JudgeRankSpec { value, kind: JudgeRankKind::BmsRank }) => {
            lr2oraja_judge_rank_to_percent(value)
        }
        Some(JudgeRankSpec { value, kind: JudgeRankKind::DefExRank }) if value > 0 => {
            value.wrapping_mul(75) / 100
        }
        Some(JudgeRankSpec { kind: JudgeRankKind::DefExRank, .. }) => 75,
        Some(JudgeRankSpec { value, kind: JudgeRankKind::BmsonJudgeRank }) => {
            if value > 0 {
                value
            } else {
                100
            }
        }
    }
}

/// beatoraja `JudgeWindowRule.NORMAL` に合わせ、PG/GR/GD/BD のみ倍率適用する。
pub fn judge_window_for_rank(base: JudgeWindow, percent: i32) -> JudgeWindow {
    beatoraja_judge_window_for_rank_and_keymode(base, percent, RuleKeyMode::K7)
}

pub fn judge_windows_for_rank(base: JudgeWindows, percent: i32) -> JudgeWindows {
    JudgeWindows {
        note: judge_window_for_rank(base.note, percent),
        scratch: judge_window_for_rank(base.scratch, percent),
        long_note_end: judge_window_for_rank(base.long_note_end, percent),
        long_scratch_end: judge_window_for_rank(base.long_scratch_end, percent),
        long_note_end_fast: base
            .long_note_end_fast
            .map(|window| judge_window_for_rank(window, percent)),
        long_scratch_end_fast: base
            .long_scratch_end_fast
            .map(|window| judge_window_for_rank(window, percent)),
        long_note_release_margin_us: base.long_note_release_margin_us,
        long_scratch_release_margin_us: base.long_scratch_release_margin_us,
    }
}

/// 再生速度倍で進む譜面時刻へ、実時間基準の判定窓を写す。
///
/// beatoraja Practice はノーツ時刻を `1 / rate` に変換する一方、判定窓自体は
/// 実時間のまま固定する。BMZ は元のノーツ時刻を保って譜面時計を `rate` 倍で
/// 進めるため、同じ実時間幅にするには比較用の窓を `rate` 倍する必要がある。
pub fn scale_judge_windows_for_playback_rate(
    windows: JudgeWindows,
    playback_rate_percent: u16,
) -> JudgeWindows {
    let rate = bmz_audio_contract::clock::clamp_playback_rate_percent(playback_rate_percent);
    JudgeWindows {
        note: scale_judge_window_for_playback_rate(windows.note, rate),
        scratch: scale_judge_window_for_playback_rate(windows.scratch, rate),
        long_note_end: scale_judge_window_for_playback_rate(windows.long_note_end, rate),
        long_scratch_end: scale_judge_window_for_playback_rate(windows.long_scratch_end, rate),
        long_note_end_fast: windows
            .long_note_end_fast
            .map(|window| scale_judge_window_for_playback_rate(window, rate)),
        long_scratch_end_fast: windows
            .long_scratch_end_fast
            .map(|window| scale_judge_window_for_playback_rate(window, rate)),
        long_note_release_margin_us: scale_judge_time(windows.long_note_release_margin_us, rate),
        long_scratch_release_margin_us: scale_judge_time(
            windows.long_scratch_release_margin_us,
            rate,
        ),
    }
}

fn scale_judge_window_for_playback_rate(window: JudgeWindow, rate: u16) -> JudgeWindow {
    JudgeWindow {
        pgreat_us: scale_judge_time(window.pgreat_us, rate),
        great_us: scale_judge_time(window.great_us, rate),
        good_us: scale_judge_time(window.good_us, rate),
        bad_fast_us: scale_judge_time(window.bad_fast_us, rate),
        bad_slow_us: scale_judge_time(window.bad_slow_us, rate),
        empty_poor_fast_us: scale_judge_time(window.empty_poor_fast_us, rate),
        empty_poor_slow_us: scale_judge_time(window.empty_poor_slow_us, rate),
        fast_bands: window.fast_bands.map(|bands| bands.map(|width| scale_judge_time(width, rate))),
    }
}

fn scale_judge_time(value: i64, rate: u16) -> i64 {
    ((i128::from(value) * i128::from(rate)) / 100).clamp(i128::from(i64::MIN), i128::from(i64::MAX))
        as i64
}

pub fn judge_window_for_rule_mode(
    base: JudgeWindow,
    percent: i32,
    rule_mode: RuleMode,
) -> JudgeWindow {
    judge_window_for_rule_mode_and_keymode(base, percent, rule_mode, RuleKeyMode::K7)
}

pub fn judge_window_for_rule_mode_and_keymode(
    base: JudgeWindow,
    percent: i32,
    rule_mode: RuleMode,
    key_mode: RuleKeyMode,
) -> JudgeWindow {
    match rule_mode {
        RuleMode::Beatoraja => beatoraja_judge_window_for_rank_and_keymode(base, percent, key_mode),
        RuleMode::Lr2Oraja => lr2oraja_judge_window_for_rank(base, percent),
        RuleMode::Lr2 => legacy_window(percent),
        RuleMode::Dx => base,
    }
}

pub fn judge_windows_for_rule_mode(
    base: JudgeWindows,
    percent: i32,
    rule_mode: RuleMode,
) -> JudgeWindows {
    judge_windows_for_rule_mode_and_keymode(base, percent, rule_mode, RuleKeyMode::K7)
}

pub fn judge_windows_for_rule_mode_and_keymode(
    base: JudgeWindows,
    percent: i32,
    rule_mode: RuleMode,
    key_mode: RuleKeyMode,
) -> JudgeWindows {
    JudgeWindowRates::default().for_rank(base, percent, rule_mode, key_mode)
}

impl JudgeWindowRates {
    pub fn for_rank(
        self,
        base: JudgeWindows,
        percent: i32,
        rule_mode: RuleMode,
        key_mode: RuleKeyMode,
    ) -> JudgeWindows {
        if rule_mode == RuleMode::Lr2 {
            return self.apply(legacy_judge_windows(percent));
        }
        let ranked = |window| match rule_mode {
            RuleMode::Beatoraja => beatoraja_ranked_window(window, percent, key_mode),
            RuleMode::Lr2Oraja => lr2oraja_judge_window_for_rank(window, percent),
            // LR2 は上で `legacy_judge_windows` に分けている。
            RuleMode::Lr2 => window,
            RuleMode::Dx => window,
        };
        // The 5K BSS table has a raw GOOD narrower than GREAT. Nest the bands only after both rates.
        self.apply(JudgeWindows {
            note: ranked(base.note),
            scratch: ranked(base.scratch),
            long_note_end: ranked(base.long_note_end),
            long_scratch_end: ranked(base.long_scratch_end),
            long_note_end_fast: base.long_note_end_fast.map(ranked),
            long_scratch_end_fast: base.long_scratch_end_fast.map(ranked),
            ..base
        })
    }
}

pub fn judge_window_from_chart_rank(judge_rank: Option<i32>, base: JudgeWindow) -> JudgeWindow {
    judge_window_for_rank(base, judge_rank_to_percent_optional(judge_rank))
}

pub fn judge_window_from_chart_rank_for_rule_mode(
    judge_rank: Option<i32>,
    base: JudgeWindow,
    rule_mode: RuleMode,
) -> JudgeWindow {
    judge_window_for_rule_mode(
        base,
        judge_rank_to_percent_optional_for_rule_mode(judge_rank, rule_mode),
        rule_mode,
    )
}

pub const fn note_judge_window_for_rule_mode(
    key_mode: RuleKeyMode,
    rule_mode: RuleMode,
) -> JudgeWindow {
    match rule_mode {
        RuleMode::Beatoraja => beatoraja_note_judge_window_for_keymode(key_mode),
        RuleMode::Lr2Oraja => lr2oraja_note_judge_window(),
        RuleMode::Lr2 => legacy_window(75),
        // PMS 5K/9K はどちらも K9 として取り込まれる。beatoraja 5K (K5) は IIDX 判定。
        RuleMode::Dx => match key_mode {
            RuleKeyMode::K9 => dx_pop_note_judge_window(),
            _ => dx_note_judge_window(),
        },
    }
}

pub const fn judge_windows_for_keymode_and_rule_mode(
    key_mode: RuleKeyMode,
    rule_mode: RuleMode,
) -> JudgeWindows {
    match rule_mode {
        RuleMode::Beatoraja => beatoraja_judge_windows_for_keymode(key_mode),
        RuleMode::Lr2Oraja => lr2oraja_judge_windows(),
        RuleMode::Lr2 => legacy_judge_windows(75),
        RuleMode::Dx => match key_mode {
            RuleKeyMode::K9 => dx_pop_judge_windows(),
            _ => dx_judge_windows(),
        },
    }
}

/// beatoraja `JudgeProperty` NOTE table for the default player rule of a key mode.
pub const fn beatoraja_note_judge_window_for_keymode(key_mode: RuleKeyMode) -> JudgeWindow {
    match key_mode {
        RuleKeyMode::K24 | RuleKeyMode::K48 => JudgeWindow {
            pgreat_us: 30_000,
            great_us: 90_000,
            good_us: 200_000,
            bad_fast_us: 240_000,
            bad_slow_us: 320_000,
            empty_poor_fast_us: 650_000,
            empty_poor_slow_us: 200_000,
            fast_bands: None,
        },
        RuleKeyMode::K5 | RuleKeyMode::K10 => JudgeWindow {
            pgreat_us: 20_000,
            great_us: 50_000,
            good_us: 100_000,
            bad_fast_us: 150_000,
            bad_slow_us: 150_000,
            empty_poor_fast_us: 500_000,
            empty_poor_slow_us: 150_000,
            fast_bands: None,
        },
        RuleKeyMode::K9 => JudgeWindow {
            pgreat_us: 20_000,
            great_us: 50_000,
            good_us: 117_000,
            bad_fast_us: 183_000,
            bad_slow_us: 183_000,
            empty_poor_fast_us: 500_000,
            empty_poor_slow_us: 175_000,
            fast_bands: None,
        },
        RuleKeyMode::K7 | RuleKeyMode::K14 => JudgeWindow {
            pgreat_us: 20_000,
            great_us: 60_000,
            good_us: 150_000,
            bad_fast_us: 220_000,
            bad_slow_us: 280_000,
            empty_poor_fast_us: 500_000,
            empty_poor_slow_us: 150_000,
            fast_bands: None,
        },
        // beatoraja `Beatoraja_Other` uses SEVENKEYS rules.
        RuleKeyMode::K4 | RuleKeyMode::K6 | RuleKeyMode::K8 => JudgeWindow {
            pgreat_us: 20_000,
            great_us: 60_000,
            good_us: 150_000,
            bad_fast_us: 220_000,
            bad_slow_us: 280_000,
            empty_poor_fast_us: 500_000,
            empty_poor_slow_us: 150_000,
            fast_bands: None,
        },
    }
}

pub const fn beatoraja_scratch_judge_window_for_keymode(key_mode: RuleKeyMode) -> JudgeWindow {
    match key_mode {
        RuleKeyMode::K5 | RuleKeyMode::K10 => JudgeWindow {
            pgreat_us: 30_000,
            great_us: 60_000,
            good_us: 110_000,
            bad_fast_us: 160_000,
            bad_slow_us: 160_000,
            empty_poor_fast_us: 500_000,
            empty_poor_slow_us: 160_000,
            fast_bands: None,
        },
        RuleKeyMode::K9 | RuleKeyMode::K24 | RuleKeyMode::K48 => {
            beatoraja_note_judge_window_for_keymode(key_mode)
        }
        RuleKeyMode::K7
        | RuleKeyMode::K14
        | RuleKeyMode::K4
        | RuleKeyMode::K6
        | RuleKeyMode::K8 => JudgeWindow {
            pgreat_us: 30_000,
            great_us: 70_000,
            good_us: 160_000,
            bad_fast_us: 230_000,
            bad_slow_us: 290_000,
            empty_poor_fast_us: 500_000,
            empty_poor_slow_us: 160_000,
            fast_bands: None,
        },
    }
}

pub const fn beatoraja_long_note_end_judge_window_for_keymode(
    key_mode: RuleKeyMode,
) -> JudgeWindow {
    match key_mode {
        RuleKeyMode::K24 | RuleKeyMode::K48 => JudgeWindow {
            pgreat_us: 160_000,
            great_us: 200_000,
            good_us: 260_000,
            bad_fast_us: 240_000,
            bad_slow_us: 320_000,
            empty_poor_fast_us: 0,
            empty_poor_slow_us: 0,
            fast_bands: Some([25_000, 75_000, 140_000]),
        },
        RuleKeyMode::K5 | RuleKeyMode::K10 => JudgeWindow {
            pgreat_us: 120_000,
            great_us: 150_000,
            good_us: 200_000,
            bad_fast_us: 250_000,
            bad_slow_us: 250_000,
            empty_poor_fast_us: 0,
            empty_poor_slow_us: 0,
            fast_bands: None,
        },
        RuleKeyMode::K9 => JudgeWindow {
            pgreat_us: 120_000,
            great_us: 150_000,
            good_us: 217_000,
            bad_fast_us: 283_000,
            bad_slow_us: 283_000,
            empty_poor_fast_us: 0,
            empty_poor_slow_us: 0,
            fast_bands: None,
        },
        RuleKeyMode::K7
        | RuleKeyMode::K14
        | RuleKeyMode::K4
        | RuleKeyMode::K6
        | RuleKeyMode::K8 => JudgeWindow {
            pgreat_us: 120_000,
            great_us: 160_000,
            good_us: 200_000,
            bad_fast_us: 220_000,
            bad_slow_us: 280_000,
            empty_poor_fast_us: 0,
            empty_poor_slow_us: 0,
            fast_bands: None,
        },
    }
}

pub const fn beatoraja_long_scratch_end_judge_window_for_keymode(
    key_mode: RuleKeyMode,
) -> JudgeWindow {
    match key_mode {
        RuleKeyMode::K5 | RuleKeyMode::K10 => JudgeWindow {
            pgreat_us: 130_000,
            great_us: 160_000,
            good_us: 110_000,
            bad_fast_us: 260_000,
            bad_slow_us: 260_000,
            empty_poor_fast_us: 0,
            empty_poor_slow_us: 0,
            fast_bands: None,
        },
        RuleKeyMode::K9 | RuleKeyMode::K24 | RuleKeyMode::K48 => {
            beatoraja_long_note_end_judge_window_for_keymode(key_mode)
        }
        RuleKeyMode::K7
        | RuleKeyMode::K14
        | RuleKeyMode::K4
        | RuleKeyMode::K6
        | RuleKeyMode::K8 => JudgeWindow {
            pgreat_us: 130_000,
            great_us: 170_000,
            good_us: 210_000,
            bad_fast_us: 230_000,
            bad_slow_us: 290_000,
            empty_poor_fast_us: 0,
            empty_poor_slow_us: 0,
            fast_bands: None,
        },
    }
}

pub const fn beatoraja_judge_windows_for_keymode(key_mode: RuleKeyMode) -> JudgeWindows {
    JudgeWindows {
        note: beatoraja_note_judge_window_for_keymode(key_mode),
        scratch: beatoraja_scratch_judge_window_for_keymode(key_mode),
        long_note_end: beatoraja_long_note_end_judge_window_for_keymode(key_mode),
        long_scratch_end: beatoraja_long_scratch_end_judge_window_for_keymode(key_mode),
        long_note_end_fast: None,
        long_scratch_end_fast: None,
        long_note_release_margin_us: match key_mode {
            RuleKeyMode::K9 => 200_000,
            _ => 0,
        },
        long_scratch_release_margin_us: 0,
    }
}

pub fn beatoraja_judge_window_for_rank_and_keymode(
    base: JudgeWindow,
    percent: i32,
    key_mode: RuleKeyMode,
) -> JudgeWindow {
    apply_band_rates(beatoraja_ranked_window(base, percent, key_mode), [100; 3])
}

fn beatoraja_ranked_window(base: JudgeWindow, percent: i32, key_mode: RuleKeyMode) -> JudgeWindow {
    let fixjudge = beatoraja_fixjudge_for_keymode(key_mode);
    let fast = beatoraja_create_judge_bands(
        {
            let [pg, gr, gd] = base.bands(true);
            [pg, gr, gd, base.bad_fast_us]
        },
        percent,
        fixjudge,
    );
    let slow = beatoraja_create_judge_bands(
        [base.pgreat_us, base.great_us, base.good_us, base.bad_slow_us],
        percent,
        fixjudge,
    );

    JudgeWindow {
        pgreat_us: slow[0],
        great_us: slow[1],
        good_us: slow[2],
        bad_fast_us: fast[3],
        bad_slow_us: slow[3],
        empty_poor_fast_us: base.empty_poor_fast_us,
        empty_poor_slow_us: base.empty_poor_slow_us,
        fast_bands: (fast[..3] != slow[..3]).then_some([fast[0], fast[1], fast[2]]),
    }
}

fn beatoraja_create_judge_bands(base: [i64; 4], percent: i32, fixjudge: [bool; 5]) -> [i64; 4] {
    let mut judge = [0; 4];
    for i in 0..judge.len() {
        judge[i] = if fixjudge[i] { base[i] } else { scale_window_us(base[i], percent) };
    }

    let mut fixmin = None;
    for i in 0..judge.len() {
        if fixjudge[i] {
            fixmin = Some(i);
            continue;
        }
        let fixmax = ((i + 1)..judge.len()).find(|&index| fixjudge[index]);
        if let Some(min_index) = fixmin
            && judge[i].abs() < judge[min_index].abs()
        {
            judge[i] = judge[min_index];
        }
        if let Some(max_index) = fixmax
            && judge[i].abs() > judge[max_index].abs()
        {
            judge[i] = judge[max_index];
        }
    }

    judge
}

fn beatoraja_rank_table_for_keymode(key_mode: RuleKeyMode) -> [i32; 5] {
    if key_mode == RuleKeyMode::K9 { BEATORAJA_PMS_JUDGE_RANK } else { BEATORAJA_NORMAL_JUDGE_RANK }
}

fn beatoraja_fixjudge_for_keymode(key_mode: RuleKeyMode) -> [bool; 5] {
    if key_mode == RuleKeyMode::K9 { BEATORAJA_PMS_FIX_JUDGE } else { BEATORAJA_NORMAL_FIX_JUDGE }
}

/// LR2 本家の RANK 別判定表 (PGREAT / GREAT / GOOD)。BAD は 200ms 固定、
/// 早押し EMPTY POOR は 1000ms 未満。
const fn legacy_window(percent: i32) -> JudgeWindow {
    let (pgreat_ms, great_ms, good_ms) = match percent {
        25 => (8, 24, 40),
        50 => (15, 30, 60),
        100 => (21, 60, 120),
        _ => (18, 40, 100),
    };
    JudgeWindow::symmetric(
        pgreat_ms * 1_000,
        great_ms * 1_000,
        good_ms * 1_000,
        200_000,
        1_000_000,
        0,
    )
}

/// LR2 の RANK 別の窓一式。倍率 (EXPAND JUDGE) とコース制約は `apply()` が
/// 後段で乗せる。
///
/// CN / HCN の終点は、LR2oraja と同じ形の窓（PGREAT = GREAT = GOOD、BAD 200ms、
/// 空POORなし、早離しの猶予なし）に、RANK 別の GOOD 幅を使う。3つの幅を同じ値に
/// してから `apply()` へ渡す。通常LNの猶予は始点の窓（`note` / `scratch`）から
/// 求めるので、終点の窓は使わない。
const fn legacy_judge_windows(percent: i32) -> JudgeWindows {
    let start = legacy_window(percent);
    let end = JudgeWindow::symmetric(start.good_us, start.good_us, start.good_us, 200_000, 0, 0);
    JudgeWindows {
        note: start,
        scratch: start,
        long_note_end: end,
        long_scratch_end: end,
        long_note_end_fast: None,
        long_scratch_end_fast: None,
        long_note_release_margin_us: 0,
        long_scratch_release_margin_us: 0,
    }
}

/// LR2oraja `JudgeProperty.LR2` NOTE window.
pub const fn lr2oraja_note_judge_window() -> JudgeWindow {
    JudgeWindow {
        pgreat_us: 21_000,
        great_us: 60_000,
        good_us: 120_000,
        bad_fast_us: 200_000,
        bad_slow_us: 200_000,
        empty_poor_fast_us: 1_000_000,
        empty_poor_slow_us: 0,
        fast_bands: None,
    }
}

pub const fn lr2oraja_long_note_end_judge_window() -> JudgeWindow {
    JudgeWindow {
        pgreat_us: 120_000,
        great_us: 120_000,
        good_us: 120_000,
        bad_fast_us: 200_000,
        bad_slow_us: 200_000,
        empty_poor_fast_us: 0,
        empty_poor_slow_us: 0,
        fast_bands: None,
    }
}

pub const fn lr2oraja_judge_windows() -> JudgeWindows {
    JudgeWindows {
        note: lr2oraja_note_judge_window(),
        scratch: lr2oraja_note_judge_window(),
        long_note_end: lr2oraja_long_note_end_judge_window(),
        long_scratch_end: lr2oraja_long_note_end_judge_window(),
        long_note_end_fast: None,
        long_scratch_end_fast: None,
        long_note_release_margin_us: 0,
        long_scratch_release_margin_us: 0,
    }
}

/// LR2oraja `JudgeProperty.IIDX` NOTE window used by DX mode.
///
/// LR2oraja Endless Dream (rian) 1.5.0 で MISS の EARLY 側上限を 1000ms から
/// 500ms に短縮したため、空POORの FAST 側もそれに合わせる。
pub const fn dx_note_judge_window() -> JudgeWindow {
    JudgeWindow {
        pgreat_us: 16_666,
        great_us: 33_333,
        good_us: 116_666,
        bad_fast_us: 200_000,
        bad_slow_us: 200_000,
        empty_poor_fast_us: 500_000,
        empty_poor_slow_us: 200_000,
        fast_bands: None,
    }
}

pub const fn dx_long_note_end_judge_window() -> JudgeWindow {
    JudgeWindow {
        pgreat_us: 116_666,
        great_us: 116_666,
        good_us: 116_666,
        bad_fast_us: 200_000,
        bad_slow_us: 200_000,
        empty_poor_fast_us: 0,
        empty_poor_slow_us: 0,
        fast_bands: None,
    }
}

pub const fn dx_judge_windows() -> JudgeWindows {
    JudgeWindows {
        note: dx_note_judge_window(),
        scratch: dx_note_judge_window(),
        long_note_end: dx_long_note_end_judge_window(),
        long_scratch_end: dx_long_note_end_judge_window(),
        long_note_end_fast: None,
        long_scratch_end_fast: None,
        long_note_release_margin_us: 0,
        long_scratch_release_margin_us: 0,
    }
}

/// LR2oraja Endless Dream (rian) `JudgeProperty.POP` の NOTE 窓。DX MODE の PMS 譜面で使う。
///
/// 参照側では POPN_5K / POPN_9K が対象で、BMZ は PMS 5K も `RuleKeyMode::K9` として
/// 取り込むため K9 で選ぶ。参照値 (PG, GR, GD, BD, MS の {LATE, EARLY}) は
/// {-25000,25000}, {-50000,50000}, {-116667,116667}, {-183333,183333}, {-183333,529167}。
/// MS の EARLY/LATE を空POORの FAST/SLOW 幅に対応付ける。
pub const fn dx_pop_note_judge_window() -> JudgeWindow {
    JudgeWindow {
        pgreat_us: 25_000,
        great_us: 50_000,
        good_us: 116_667,
        bad_fast_us: 183_333,
        bad_slow_us: 183_333,
        empty_poor_fast_us: 529_167,
        empty_poor_slow_us: 183_333,
        fast_bands: None,
    }
}

/// `JudgeProperty.POP` の LN 終端窓のうち、終端以降に離した (SLOW / LATE) 側。
///
/// PG/GR/GD は 116667、BD は 183333。`bad_fast_us` は EARLY 側の BD 幅 366667。
/// #RANK による拡縮はしない。
pub const fn dx_pop_long_note_end_judge_window() -> JudgeWindow {
    JudgeWindow {
        pgreat_us: 116_667,
        great_us: 116_667,
        good_us: 116_667,
        bad_fast_us: 366_667,
        bad_slow_us: 183_333,
        empty_poor_fast_us: 0,
        empty_poor_slow_us: 0,
        fast_bands: None,
    }
}

/// `JudgeProperty.POP` 一式。終端の早離し側は 281667、BAD 以下の押し直し猶予は 165000。
pub const fn dx_pop_judge_windows() -> JudgeWindows {
    dx_pop_judge_windows_with_release(281_667, 165_000)
}

const fn dx_pop_judge_windows_with_release(
    fast_good_us: i64,
    release_margin_us: i64,
) -> JudgeWindows {
    let note = dx_pop_note_judge_window();
    let long_end = dx_pop_long_note_end_judge_window();
    let long_end_fast = JudgeWindow {
        pgreat_us: fast_good_us,
        great_us: fast_good_us,
        good_us: fast_good_us,
        // Window scaling uses both BAD fields as a cap, even for a FAST-only window.
        bad_slow_us: long_end.bad_fast_us,
        ..long_end
    };
    JudgeWindows {
        note,
        // 9KEY has no scratch lanes. Keep a harmless note-window fallback.
        scratch: note,
        long_note_end: long_end,
        long_scratch_end: long_end,
        long_note_end_fast: Some(long_end_fast),
        long_scratch_end_fast: Some(long_end_fast),
        long_note_release_margin_us: release_margin_us,
        long_scratch_release_margin_us: 0,
    }
}

/// v0.5.2 以前の DX MODE POP 判定一式。この改訂より前に記録したリプレイの再生専用。
///
/// LN 終端は PMS 流用の対称幅で早離し専用の窓を持たず、`longnoteMargin` は 200000。
pub const fn dx_pop_legacy_judge_windows() -> JudgeWindows {
    const NOTE: JudgeWindow = JudgeWindow {
        pgreat_us: 25_000,
        great_us: 50_000,
        good_us: 87_500,
        bad_fast_us: 100_000,
        bad_slow_us: 100_000,
        empty_poor_fast_us: 500_000,
        empty_poor_slow_us: 112_500,
        fast_bands: None,
    };
    const LONG_END: JudgeWindow = JudgeWindow {
        pgreat_us: 120_000,
        great_us: 150_000,
        good_us: 217_000,
        bad_fast_us: 283_000,
        bad_slow_us: 283_000,
        empty_poor_fast_us: 0,
        empty_poor_slow_us: 0,
        fast_bands: None,
    };
    JudgeWindows {
        note: NOTE,
        scratch: NOTE,
        long_note_end: LONG_END,
        long_scratch_end: LONG_END,
        long_note_end_fast: None,
        long_scratch_end_fast: None,
        long_note_release_margin_us: 200_000,
        long_scratch_release_margin_us: 0,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DxPopJudgeRevision {
    Legacy,
    V1ToV4,
    #[default]
    Current,
}

/// リプレイ再生時の DX MODE POP は記録時の判定窓を使う。
pub const fn replay_judge_windows_for_keymode_and_rule_mode(
    key_mode: RuleKeyMode,
    rule_mode: RuleMode,
    dx_pop_revision: DxPopJudgeRevision,
) -> JudgeWindows {
    match (rule_mode, key_mode, dx_pop_revision) {
        (RuleMode::Dx, RuleKeyMode::K9, DxPopJudgeRevision::Legacy) => {
            dx_pop_legacy_judge_windows()
        }
        (RuleMode::Dx, RuleKeyMode::K9, DxPopJudgeRevision::V1ToV4) => {
            dx_pop_judge_windows_with_release(233_333, 116_667)
        }
        _ => judge_windows_for_keymode_and_rule_mode(key_mode, rule_mode),
    }
}

/// 譜面ヘッダ `#RANK` と `#EXRANK` イベントから、指定時刻の判定倍率 (%) を求める。
pub fn judge_percent_at_time(
    header_rank: Option<JudgeRankSpec>,
    events: &[JudgeRankEvent],
    now: bmz_core::time::TimeUs,
    rule_mode: RuleMode,
) -> i32 {
    judge_percent_at_time_for_keymode(header_rank, events, now, RuleKeyMode::K7, rule_mode)
}

pub fn judge_percent_at_time_for_keymode(
    header_rank: Option<JudgeRankSpec>,
    events: &[JudgeRankEvent],
    now: bmz_core::time::TimeUs,
    key_mode: RuleKeyMode,
    rule_mode: RuleMode,
) -> i32 {
    let mut percent = judge_rank_spec_to_percent_optional_for_keymode_and_rule_mode(
        header_rank,
        key_mode,
        rule_mode,
    );
    if rule_mode == RuleMode::Dx {
        // DX MODE uses JudgeProperty.IIDX with fixed windows; rank headers/events are ignored.
        return 100;
    }
    if matches!(rule_mode, RuleMode::Beatoraja | RuleMode::Lr2Oraja | RuleMode::Lr2) {
        // Compatibility: beatoraja/LR2oraja keep #EXRANK/A0 out of the runtime rank path.
        // BMZ still imports those events, but does not apply them to compatible modes.
        return percent;
    }
    for event in events {
        if event.time <= now {
            percent = event.rank_percent;
        } else {
            break;
        }
    }
    percent
}

fn scale_window_us(value: i64, percent: i32) -> i64 {
    ((value as i128) * percent as i128 / 100).try_into().unwrap_or(if value < 0 {
        i64::MIN
    } else {
        i64::MAX
    })
}

fn lr2oraja_judge_window_for_rank(base: JudgeWindow, percent: i32) -> JudgeWindow {
    let mut pgreat_us = lr2_scale_window_us(base.pgreat_us, percent);
    let mut great_us = lr2_scale_window_us(base.great_us, percent);
    let mut good_us = lr2_scale_window_us(base.good_us, percent);

    if good_us.abs() > base.bad_fast_us.max(base.bad_slow_us).abs() {
        good_us = base.bad_fast_us.max(base.bad_slow_us);
    }
    if great_us.abs() > good_us.abs() {
        great_us = good_us;
    }
    if pgreat_us.abs() > great_us.abs() {
        pgreat_us = great_us;
    }

    JudgeWindow {
        pgreat_us,
        great_us,
        good_us,
        bad_fast_us: base.bad_fast_us,
        bad_slow_us: base.bad_slow_us,
        empty_poor_fast_us: base.empty_poor_fast_us,
        empty_poor_slow_us: base.empty_poor_slow_us,
        fast_bands: None,
    }
}

const LR2_SCALING: [[i64; 5]; 4] = [
    [0, 0, 0, 0, 0],
    [0, 8_000, 15_000, 18_000, 21_000],
    [0, 24_000, 30_000, 40_000, 60_000],
    [0, 40_000, 60_000, 100_000, 120_000],
];

fn lr2_scale_window_us(base: i64, percent: i32) -> i64 {
    if percent >= 100 {
        return scale_window_us(base, percent);
    }

    let sign = base.signum();
    let base = base.abs();
    let rank = percent.max(0);
    let last = LR2_SCALING[0].len() - 1;
    let judge_index = (rank / 25).clamp(0, 3) as usize;
    let mut row = 0;
    while row < LR2_SCALING.len() && base >= LR2_SCALING[row][last] {
        row += 1;
    }

    let (d, x1, x2) = if row < LR2_SCALING.len() {
        let n = base - LR2_SCALING[row - 1][last];
        let d = LR2_SCALING[row][last] - LR2_SCALING[row - 1][last];
        let x1 = d * LR2_SCALING[row - 1][judge_index]
            + n * (LR2_SCALING[row][judge_index] - LR2_SCALING[row - 1][judge_index]);
        let x2 = d * LR2_SCALING[row - 1][judge_index + 1]
            + n * (LR2_SCALING[row][judge_index + 1] - LR2_SCALING[row - 1][judge_index + 1]);
        (d, x1, x2)
    } else {
        let n = base;
        let d = LR2_SCALING[row - 1][last];
        let x1 = n * LR2_SCALING[row - 1][judge_index];
        let x2 = n * LR2_SCALING[row - 1][judge_index + 1];
        (d, x1, x2)
    };

    let low_rank = (judge_index as i32) * 25;
    let scaled = (x1 + (rank - low_rank) as i64 * (x2 - x1) / 25) / d;
    sign * scaled
}

/// Window rates are applied after rank conversion, independently on each side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JudgeWindowRates {
    pub keys: [u16; 3],
    pub scratch: [u16; 3],
    pub long_note_margin: u16,
}

impl Default for JudgeWindowRates {
    fn default() -> Self {
        Self { keys: [100; 3], scratch: [100; 3], long_note_margin: 100 }
    }
}

impl JudgeWindowRates {
    pub fn apply(self, windows: JudgeWindows) -> JudgeWindows {
        JudgeWindows {
            note: apply_band_rates(windows.note, self.keys),
            scratch: apply_band_rates(windows.scratch, self.scratch),
            long_note_end: apply_band_rates(windows.long_note_end, self.keys),
            long_scratch_end: apply_band_rates(windows.long_scratch_end, self.scratch),
            long_note_end_fast: windows
                .long_note_end_fast
                .map(|window| apply_band_rates(window, self.keys)),
            long_scratch_end_fast: windows
                .long_scratch_end_fast
                .map(|window| apply_band_rates(window, self.scratch)),
            long_note_release_margin_us: scale_judge_time(
                windows.long_note_release_margin_us,
                self.long_note_margin,
            ),
            long_scratch_release_margin_us: windows.long_scratch_release_margin_us,
        }
    }
}

fn apply_band_rates(window: JudgeWindow, rates: [u16; 3]) -> JudgeWindow {
    let scale = |mut bands: [i64; 3], cap| {
        let mut previous = 0;
        for (width, rate) in bands.iter_mut().zip(rates) {
            *width = scale_judge_time(*width, rate).clamp(previous, cap);
            previous = *width;
        }
        bands
    };
    let fast = scale(window.bands(true), window.bad_fast_us);
    let slow = scale(window.bands(false), window.bad_slow_us);
    JudgeWindow {
        pgreat_us: slow[0],
        great_us: slow[1],
        good_us: slow[2],
        fast_bands: (fast != slow).then_some(fast),
        ..window
    }
}

#[cfg(test)]
#[path = "window/tests.rs"]
mod tests;
