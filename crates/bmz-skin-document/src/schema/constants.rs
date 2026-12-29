use super::*;

/// StringPropertyFactory scoring properties in beatoraja's development version.
pub const STRING_PRIMARY_SCORING_RULE: i32 = 1011;
pub const STRING_DISPLAY_SCORING_RULE: i32 = 1012;
pub const STRING_CONFIGURED_PRIMARY_SCORING_RULE: i32 = 1013;
pub const STRING_SCORING_RULE: i32 = 1014;
pub const STRING_PRIMARY_SCORING_DETAILS: i32 = 1015;

/// 譜面を選択した後に選曲画面へ供給するスキン素材の ID。
pub const SKIN_SOURCE_STAGEFILE: &str = "100";
pub const SKIN_SOURCE_BACKBMP: &str = "101";
pub const SKIN_SOURCE_BANNER: &str = "102";

/// Skin value / slider 用の BMZ 組み込み式キー。
pub const SKIN_EXPR_ADJUSTED_COVER: &str = "bmz:adjusted_cover";
pub const SKIN_EXPR_ADJUSTED_RATE: &str = "bmz:adjusted_rate";
pub const SKIN_EXPR_ADJUSTED_RATE_ADOT: &str = "bmz:adjusted_rate_adot";
pub const SKIN_EXPR_FS_THRESHOLD: &str = "bmz:fs_threshold";
pub const SKIN_EXPR_COURSE_TABLE_TEXT: &str = "bmz:course_table_text";
pub const SKIN_EXPR_RESULT_TABLE_TITLE: &str = "bmz:result_table_title";
pub const SKIN_EXPR_DIFFICULTY_NAME: &str = "bmz:difficulty_name";
pub const SKIN_EXPR_FAST_SLOW_BREAKDOWN_HEIGHT: &str = "bmz:fast_slow_breakdown_height";
pub const SKIN_EXPR_DEFAULT_CHART_TOTAL_COUNT: &str = "bmz:default_chart_total_count";
pub const SKIN_EXPR_DEFAULT_CHART_GAUGE: &str = "bmz:default_chart_gauge";
pub const SKIN_EXPR_SELECT_TOTAL_NOTES_RATIO_INTEGER: &str = "bmz:select_total_notes_ratio_integer";
pub const SKIN_EXPR_SELECT_TOTAL_NOTES_RATIO_FRACTION: &str =
    "bmz:select_total_notes_ratio_fraction";
pub const SKIN_EXPR_COURSE_CLEAR_RATE: &str = "bmz:course_clear_rate";
pub const SKIN_EXPR_GAUGE_PERCENT_INTEGER: &str = "bmz:gauge_percent_integer";
pub const SKIN_EXPR_GAUGE_PERCENT_FRACTION: &str = "bmz:gauge_percent_fraction";
pub const SKIN_EXPR_GAUGE_AMOUNT_INTEGER: &str = "bmz:gauge_amount_integer";
pub const SKIN_EXPR_GAUGE_AMOUNT_FRACTION: &str = "bmz:gauge_amount_fraction";

/// beatoraja 予約 ID と衝突しない動的タイマー ID 範囲の先頭。
pub const SKIN_DYNAMIC_TIMER_BASE: i32 = 9000;
/// Play 中 imageset が `main_state.gauge_type()` で選ぶ ref (beatoraja 非予約)。
pub const SKIN_REF_PLAY_GAUGE_TYPE: i32 = 44;
/// beatoraja `BUTTON_HSFIX` (`event_index(55)`)。
pub const SKIN_EVENT_HSFIX: i32 = 55;
/// BMZ extension: exact key mode number (`4`, `5`, `6`, `7`, `8`, `9`, `10`, `14`).
pub const SKIN_REF_BMZ_KEY_MODE: i32 = 1903;
/// BMZ extension: active physical lane count including scratch lanes.
pub const SKIN_REF_BMZ_ACTIVE_LANE_COUNT: i32 = 1904;
pub const SKIN_REF_BMZ_BASE_HISPEED: i32 = 1916;
pub const SKIN_REF_BMZ_NORMAL_HISPEED_LEVEL: i32 = 1917;
pub const SKIN_REF_BMZ_HISPEED_CONFIG: i32 = 1918;
/// BMZ extension: exact key mode options in K4/K5/K6/K7/K8/K9/K10/K14 order.
pub const SKIN_OPTION_BMZ_KEY_MODE_BASE: i32 = 1905;
pub const SKIN_OPTION_BMZ_KEY_MODE_COUNT: usize = 8;
pub const SKIN_OPTION_BMZ_KEY_MODE_LAST: i32 = 1912;
/// BMZ extension: scratch layout options.
pub const SKIN_OPTION_BMZ_NO_SCRATCH: i32 = 1913;
pub const SKIN_OPTION_BMZ_SINGLE_PLAY: i32 = 1914;
pub const SKIN_OPTION_BMZ_DOUBLE_PLAY: i32 = 1915;
/// BMZ extension: E1/E2/E3/E4/UI Left/Right/Up/Down held options.
pub const SKIN_OPTION_BMZ_INPUT_BASE: i32 = 1920;
pub const SKIN_OPTION_BMZ_INPUT_LAST: i32 = 1927;
pub const SKIN_BMZ_INPUT_COUNT: usize = 8;
/// BMZ extension: E1/E2 aggregate held option for shared control panels.
pub const SKIN_OPTION_BMZ_E1_E2_HELD: i32 = 1928;
/// BMZ extension: matching press-edge timers.
pub const SKIN_TIMER_BMZ_INPUT_BASE: i32 = 19_000;
pub const SKIN_TIMER_BMZ_INPUT_LAST: i32 = 19_007;
/// BMZ extension: mutually exclusive E1/E2 aggregate press/hold and release timers.
pub const SKIN_TIMER_BMZ_E1_E2_PRESS: i32 = 19_008;
pub const SKIN_TIMER_BMZ_E1_E2_RELEASE: i32 = 19_009;
/// BMZ extension: latest judgement timers split by judge region and lane kind.
/// Slots are region 0 Scratch/Keys, region 1 Scratch/Keys, region 2 Scratch/Keys.
pub const SKIN_TIMER_BMZ_JUDGE_LANE_BASE: i32 = 19_010;
pub const SKIN_TIMER_BMZ_JUDGE_LANE_LAST: i32 = 19_015;
pub const SKIN_BMZ_JUDGE_LANE_COUNT: usize = 6;
/// BMZ extension: PGREAT options for the split judgement slots.
pub const SKIN_OPTION_BMZ_JUDGE_LANE_PGREAT_BASE: i32 = 19_020;
pub const SKIN_OPTION_BMZ_JUDGE_LANE_PGREAT_LAST: i32 = 19_025;
/// BMZ extension: FAST/EARLY options for the split judgement slots.
pub const SKIN_OPTION_BMZ_JUDGE_LANE_FAST_BASE: i32 = 19_030;
pub const SKIN_OPTION_BMZ_JUDGE_LANE_FAST_LAST: i32 = 19_035;
/// BMZ extension: SLOW/LATE options for the split judgement slots.
pub const SKIN_OPTION_BMZ_JUDGE_LANE_SLOW_BASE: i32 = 19_040;
pub const SKIN_OPTION_BMZ_JUDGE_LANE_SLOW_LAST: i32 = 19_045;
/// BMZ extension: timing difference refs for the split judgement slots.
pub const SKIN_REF_BMZ_JUDGE_LANE_DURATION_BASE: i32 = 19_050;
pub const SKIN_REF_BMZ_JUDGE_LANE_DURATION_LAST: i32 = 19_055;
/// BMZ extension: real-time milliseconds until the next BPM change.
pub const SKIN_REF_BMZ_BPM_CHANGE_REMAINING_MS: i32 = 19_060;
/// BMZ extension: BPM after the next change, rounded like `NUMBER_NOWBPM`.
pub const SKIN_REF_BMZ_BPM_CHANGE_NEXT_BPM: i32 = 19_061;
/// BMZ extension: BPM immediately before the next change.
pub const SKIN_REF_BMZ_BPM_CHANGE_PREVIOUS_BPM: i32 = 19_062;
/// BMZ extension: next BPM / previous BPM as a rounded percentage.
pub const SKIN_REF_BMZ_BPM_CHANGE_RATIO_PERCENT: i32 = 19_063;
/// BMZ extension: the next change is within the skin-declared preview lead time.
pub const SKIN_OPTION_BMZ_BPM_CHANGE_PREVIEW_ACTIVE: i32 = 19_064;
pub const SKIN_OPTION_BMZ_BPM_CHANGE_INCREASE: i32 = 19_065;
pub const SKIN_OPTION_BMZ_BPM_CHANGE_DECREASE: i32 = 19_066;
/// BMZ extension: a later BPM change exists, regardless of distance.
pub const SKIN_OPTION_BMZ_BPM_CHANGE_AVAILABLE: i32 = 19_067;
/// BMZ extension: starts at `change time - leadMs` and ends at the change.
pub const SKIN_TIMER_BMZ_BPM_CHANGE_PREVIEW: i32 = 19_068;
/// BMZ extension: real-time elapsed milliseconds since the latest BPM change.
pub const SKIN_TIMER_BMZ_BPM_CHANGED: i32 = 19_069;
/// Upper bound for `bmzBpmChangePreview.leadMs`.
pub const SKIN_BMZ_BPM_CHANGE_PREVIEW_MAX_LEAD_MS: i32 = 10_000;
/// BMZ extension: select ESC hold-to-exit progress (`0..=100`); graph type uses `0.0..=1.0`.
pub const SKIN_REF_BMZ_EXIT_HOLD_PERCENT: i32 = 19_070;
/// BMZ extension: milliseconds left until the ESC hold exits (`0` while not held).
pub const SKIN_REF_BMZ_EXIT_HOLD_REMAINING_MS: i32 = 19_071;
/// BMZ extension: total ESC hold duration required to exit.
pub const SKIN_REF_BMZ_EXIT_HOLD_DURATION_MS: i32 = 19_072;
/// BMZ extension: ESC is being held toward exit.
pub const SKIN_OPTION_BMZ_EXIT_HOLD_ACTIVE: i32 = 19_073;
/// BMZ extension: elapsed milliseconds since the ESC hold started. OFF while not held.
pub const SKIN_TIMER_BMZ_EXIT_HOLD: i32 = 19_074;
/// BMZ extension: elapsed real milliseconds since natural result settlement; OFF on abort/failure.
pub const SKIN_TIMER_BMZ_RESULT_SETTLED: i32 = 19_075;
/// BMZ extension: generic daily statistics number refs.
pub const SKIN_REF_BMZ_DAILY_BASE: i32 = 1930;
pub const SKIN_REF_BMZ_DAILY_LAST: i32 = 1946;
/// BMZ extension: daily rank label and recent title text refs.
pub const SKIN_TEXT_BMZ_DAILY_RANK: i32 = 1943;
pub const SKIN_TEXT_BMZ_DAILY_RECENT_BASE: i32 = 1950;
pub const SKIN_TEXT_BMZ_DAILY_RECENT_LAST: i32 = 1959;
/// BMZ extension: select settings row kind (`0=other`, `1=folder`, `2=back`, `3=close`).
pub const SKIN_REF_BMZ_SELECT_SETTINGS_ROW_KIND: i32 = 1960;
/// BMZ extension: select settings folder/back/close row options.
pub const SKIN_OPTION_BMZ_SETTINGS_FOLDER: i32 = 1961;
pub const SKIN_OPTION_BMZ_SETTINGS_BACK: i32 = 1962;
pub const SKIN_OPTION_BMZ_SETTINGS_CLOSE: i32 = 1963;
/// BMZ extension: IR scope index and label (`0=Ranking`, `1=Rival`).
pub const SKIN_REF_BMZ_IR_SCOPE: i32 = 1964;
/// BMZ extension: IR scope selected options.
pub const SKIN_OPTION_BMZ_IR_SCOPE_GLOBAL: i32 = 1965;
pub const SKIN_OPTION_BMZ_IR_SCOPE_RIVAL: i32 = 1966;
/// BMZ extension: IR scope availability options.
pub const SKIN_OPTION_BMZ_IR_SCOPE_GLOBAL_SUPPORTED: i32 = 1967;
pub const SKIN_OPTION_BMZ_IR_SCOPE_RIVAL_SUPPORTED: i32 = 1968;
/// BMZ extension: number of players in the displayed IR scope.
pub const SKIN_REF_BMZ_IR_SCOPE_TOTAL: i32 = 1969;
/// BMZ extension: session mode (`0=NORMAL`, `1=PRACTICE`, `2=AUTOPLAY`,
/// `3=AUTO BATTLE`, `4=G-BATTLE`).
pub const SKIN_REF_BMZ_SELECT_SESSION_MODE: i32 = 1970;
/// Local two-player battle. The original ref 1970 stays in its five-cell range.
pub const SKIN_OPTION_BMZ_LOCAL_BATTLE: i32 = 20_700;
pub const SKIN_TEXT_BMZ_PLAYER2_NAME: i32 = 20_701;
pub const SKIN_REF_BMZ_SESSION_MODE: i32 = 20_702;
pub const SKIN_OPTION_BMZ_PLAYER2_GUEST: i32 = 20_703;
pub const SKIN_OPTION_BMZ_PLAYER2_CHANGING: i32 = 20_704;
pub const SKIN_OPTION_BMZ_LOCAL_BATTLE_FAILED_1P: i32 = 20_705;
pub const SKIN_OPTION_BMZ_LOCAL_BATTLE_FAILED_2P: i32 = 20_706;
pub const SKIN_OPTION_BMZ_LOCAL_BATTLE_WIN: i32 = 20_707;
pub const SKIN_OPTION_BMZ_LOCAL_BATTLE_LOSE: i32 = 20_708;
pub const SKIN_OPTION_BMZ_LOCAL_BATTLE_DRAW: i32 = 20_709;
pub const SKIN_REF_BMZ_PLAYER2_BASE: i32 = 20_710;
pub const SKIN_REF_BMZ_PLAYER2_LAST: i32 = 20_728;
pub const SKIN_OPTION_BMZ_LOCAL_BATTLE_ABORTED: i32 = 20_729;
pub const SKIN_OPTION_BMZ_LOCAL_BATTLE_AUTO_SCRATCH_1P: i32 = 20_730;
pub const SKIN_OPTION_BMZ_LOCAL_BATTLE_AUTO_SCRATCH_2P: i32 = 20_731;
/// BMZ extension: the G-BATTLE opponent list is open (independent of session mode).
pub const SKIN_OPTION_BMZ_SELECT_BATTLE_ACTIVE: i32 = 20_200;
pub const SKIN_OPTION_BMZ_SELECT_BATTLE_OPTIONS: i32 = 20_201;
pub const SKIN_OPTION_BMZ_SELECT_BATTLE_PATTERN: i32 = 20_202;
pub const SKIN_OPTION_BMZ_SELECT_BATTLE_LOADING: i32 = 20_203;
pub const SKIN_TEXT_BMZ_SELECT_BATTLE_NAME: i32 = 20_204;
pub const SKIN_TEXT_BMZ_SELECT_BATTLE_ARRANGE: i32 = 20_205;
pub const SKIN_TEXT_BMZ_SELECT_BATTLE_ARRANGE_2P: i32 = 20_206;
pub const SKIN_TEXT_BMZ_SELECT_BATTLE_DOUBLE: i32 = 20_207;
pub const SKIN_REF_BMZ_SELECT_BATTLE_KEY_MODE: i32 = 20_208;
/// Destination key -> source key, matching refs 450..469; zero means unknown.
pub const SKIN_REF_BMZ_SELECT_BATTLE_LANE_BASE: i32 = 20_210;
pub const SKIN_REF_BMZ_SELECT_BATTLE_LANE_LAST: i32 = 20_229;
/// Deprecated BMZ extension: the removed grade difference display setting.
///
/// These IDs remain reserved for old BMZ skins. The renderer exposes a fixed
/// NEXT mode (`1971=1`, `1972=false`, `1973=true`).
pub const SKIN_REF_BMZ_GRADE_DIFF_DISPLAY: i32 = 1971;
pub const SKIN_OPTION_BMZ_GRADE_DIFF_NEAREST: i32 = 1972;
pub const SKIN_OPTION_BMZ_GRADE_DIFF_NEXT: i32 = 1973;
/// BMZ extension: exact DJ LEVEL border facts.
///
/// Grade indices use `0=F`, `1=E`, `2=D`, `3=C`, `4=B`, `5=A`, `6=AA`,
/// `7=AAA`, `8=MAX`.
pub const SKIN_REF_BMZ_SCORE_GRADE_CURRENT: i32 = 1974;
pub const SKIN_REF_BMZ_SCORE_GRADE_NEXT: i32 = 1975;
pub const SKIN_REF_BMZ_SCORE_GRADE_NEAREST: i32 = 1976;
/// EX SCORE gained since the current lower grade border.
pub const SKIN_REF_BMZ_SCORE_GRADE_CURRENT_DIFF: i32 = 1977;
/// Signed difference from the next higher grade border (`score - border`).
/// This remains independent from beatoraja's positive `ref=154` value.
pub const SKIN_REF_BMZ_SCORE_GRADE_NEXT_DIFF: i32 = 1978;
/// Signed distance from the nearest border (`score - border`).
pub const SKIN_REF_BMZ_SCORE_GRADE_NEAREST_DIFF: i32 = 1979;
/// Absolute distance from the nearest border.
pub const SKIN_REF_BMZ_SCORE_GRADE_NEAREST_ABS: i32 = 1980;
/// BMZ extension: nearest-border selection and score availability options.
pub const SKIN_OPTION_BMZ_SCORE_GRADE_NEAREST_CURRENT: i32 = 1981;
pub const SKIN_OPTION_BMZ_SCORE_GRADE_NEAREST_NEXT: i32 = 1982;
pub const SKIN_OPTION_BMZ_SCORE_GRADE_NEAREST_EXACT: i32 = 1983;
pub const SKIN_OPTION_BMZ_SCORE_GRADE_NEAREST_TIE: i32 = 1984;
pub const SKIN_OPTION_BMZ_SCORE_GRADE_AVAILABLE: i32 = 1985;
/// BMZ extension: no persisted best existed for the current score key when
/// the play attempt started. Result keeps the value captured by that attempt.
pub const SKIN_OPTION_BMZ_FIRST_PLAY: i32 = 1986;
/// BMZ extension: scoring rule mode (`0=beatoraja`, `1=LR2oraja`, `2=DX`, `3=LR2`).
pub const SKIN_REF_BMZ_RULE_MODE: i32 = 1987;
/// BMZ extension: exact scoring rule mode options in beatoraja/LR2oraja/DX/LR2 order.
pub const SKIN_OPTION_BMZ_RULE_MODE_BASE: i32 = 1988;
pub const SKIN_OPTION_BMZ_RULE_MODE_COUNT: usize = 4;
pub const SKIN_OPTION_BMZ_RULE_MODE_LAST: i32 = 1991;
/// BMZ LR2 conversion bridge: built-in Judge Detail selection.
/// Keep 1997..=1999 reserved so public BMZ extensions cannot shadow generated LR2 ops.
pub const SKIN_OPTION_BMZ_LR2_JUDGE_DETAIL_OFF: i32 = 1997;
pub const SKIN_OPTION_BMZ_LR2_JUDGE_DETAIL_EARLY_LATE: i32 = 1998;
pub const SKIN_OPTION_BMZ_LR2_JUDGE_DETAIL_MS: i32 = 1999;
/// Backward-compatible Rust aliases for the initial Result-only names.
pub const SKIN_REF_BMZ_RESULT_IR_SCOPE: i32 = SKIN_REF_BMZ_IR_SCOPE;
pub const SKIN_OPTION_BMZ_RESULT_IR_SCOPE_GLOBAL: i32 = SKIN_OPTION_BMZ_IR_SCOPE_GLOBAL;
pub const SKIN_OPTION_BMZ_RESULT_IR_SCOPE_RIVAL: i32 = SKIN_OPTION_BMZ_IR_SCOPE_RIVAL;
pub const SKIN_OPTION_BMZ_RESULT_IR_SCOPE_GLOBAL_SUPPORTED: i32 =
    SKIN_OPTION_BMZ_IR_SCOPE_GLOBAL_SUPPORTED;
pub const SKIN_OPTION_BMZ_RESULT_IR_SCOPE_RIVAL_SUPPORTED: i32 =
    SKIN_OPTION_BMZ_IR_SCOPE_RIVAL_SUPPORTED;
pub const SKIN_REF_BMZ_RESULT_IR_SCOPE_TOTAL: i32 = SKIN_REF_BMZ_IR_SCOPE_TOTAL;
/// BMZ extension: course result stage count and ten stage slots.
pub const SKIN_REF_BMZ_COURSE_STAGE_COUNT: i32 = 19_100;
pub const SKIN_REF_BMZ_COURSE_STAGE_EX_BASE: i32 = 19_110;
pub const SKIN_REF_BMZ_COURSE_STAGE_GAUGE_BASE: i32 = 19_120;
pub const SKIN_REF_BMZ_COURSE_STAGE_BP_BASE: i32 = 19_130;
pub const SKIN_REF_BMZ_COURSE_STAGE_RATE_BASE: i32 = 19_140;
pub const SKIN_BMZ_COURSE_STAGE_COUNT: usize = 10;
/// BMZ extension: normalized LN policy stored in the score key.
/// The index order is AUTO(LN/CN/HCN), FORCE(LN/CN/HCN).
pub const SKIN_REF_BMZ_LN_SCORE_POLICY: i32 = 19_150;
pub const SKIN_OPTION_BMZ_LN_SCORE_POLICY_BASE: i32 = 19_151;
pub const SKIN_OPTION_BMZ_LN_SCORE_POLICY_COUNT: usize = 6;
pub const SKIN_OPTION_BMZ_LN_SCORE_POLICY_LAST: i32 = 19_156;
pub const SKIN_OPTION_BMZ_LN_SCORE_POLICY_AUTO: i32 = 19_157;
pub const SKIN_OPTION_BMZ_LN_SCORE_POLICY_FORCE: i32 = 19_158;
pub const SKIN_OPTION_BMZ_LN_SCORE_POLICY_AVAILABLE: i32 = 19_159;
/// BMZ extension: profile LN policy setting before chart-dependent normalization.
/// The index order is AUTO(LN/CN/HCN), FORCE(LN/CN/HCN).
pub const SKIN_REF_BMZ_LN_POLICY_SETTING: i32 = 19_160;
pub const SKIN_OPTION_BMZ_LN_POLICY_SETTING_BASE: i32 = 19_161;
pub const SKIN_OPTION_BMZ_LN_POLICY_SETTING_COUNT: usize = 6;
pub const SKIN_OPTION_BMZ_LN_POLICY_SETTING_LAST: i32 = 19_166;
pub const SKIN_OPTION_BMZ_LN_POLICY_SETTING_AUTO: i32 = 19_167;
pub const SKIN_OPTION_BMZ_LN_POLICY_SETTING_FORCE: i32 = 19_168;
/// Public Play number ref for the filtered 1P timing direction (0=hidden, 1=FAST, 2=SLOW).
/// Modified-LR2 play ref 210 maps to the same value.
pub const SKIN_REF_BMZ_FAST_SLOW_1P: i32 = 19_170;
/// LR2 play conversion bridges; kept separate from beatoraja image/value IDs.
pub const SKIN_REF_BMZ_LR2_HISPEED: i32 = 19_171;
pub const SKIN_REF_BMZ_LR2_GAUGE_TYPE_1P: i32 = 19_172;
pub const SKIN_REF_BMZ_LR2_GAUGE_TYPE_2P: i32 = 19_173;
pub const SKIN_REF_BMZ_LR2_GAUGE_2P: i32 = 19_174;
pub const SKIN_REF_BMZ_LR2_HISPEED_2P: i32 = 19_175;
/// LR2 play refs 120..=136; separate from beatoraja's target-score refs.
pub const SKIN_REF_BMZ_LR2_2P_BASE: i32 = 19_220;
pub const SKIN_REF_BMZ_LR2_2P_LAST: i32 = 19_236;
/// BMZ extension: source chart key mode before BATTLE / 7K-to-6K conversion.
pub const SKIN_REF_BMZ_SOURCE_KEY_MODE: i32 = 19_180;
/// BMZ extension: exact source key mode options in K4/K5/K6/K7/K8/K9/K10/K14 order.
pub const SKIN_OPTION_BMZ_SOURCE_KEY_MODE_BASE: i32 = 19_181;
pub const SKIN_OPTION_BMZ_SOURCE_KEY_MODE_COUNT: usize = 8;
pub const SKIN_OPTION_BMZ_SOURCE_KEY_MODE_LAST: i32 = 19_188;
/// BMZ extension: the active chart was converted from source 7K to effective 6K.
pub const SKIN_OPTION_BMZ_SEVEN_TO_SIX: i32 = 19_189;
/// BMZ extension: the active chart was converted from source 7K to effective 8K.
pub const SKIN_OPTION_BMZ_SEVEN_TO_EIGHT: i32 = 19_197;
/// BMZ extension: source-chart LN profile bit mask.
/// bit0=undefined LN, bit1=defined LN, bit2=defined CN, bit3=defined HCN, bit4=defined HLN.
pub const SKIN_REF_BMZ_SOURCE_LN_PROFILE: i32 = 19_190;
pub const SKIN_OPTION_BMZ_SOURCE_LN_UNDEFINED: i32 = 19_191;
pub const SKIN_OPTION_BMZ_SOURCE_LN_DEFINED_LN: i32 = 19_192;
pub const SKIN_OPTION_BMZ_SOURCE_LN_DEFINED_CN: i32 = 19_193;
pub const SKIN_OPTION_BMZ_SOURCE_LN_DEFINED_HCN: i32 = 19_194;
pub const SKIN_OPTION_BMZ_SOURCE_LN_MIXED: i32 = 19_195;
pub const SKIN_OPTION_BMZ_SOURCE_LN_PROFILE_AVAILABLE: i32 = 19_196;
/// BMZ extension: the referenced EX-score best has recorded play options.
pub const SKIN_OPTION_BMZ_BEST_SCORE_OPTIONS_AVAILABLE: i32 = 19_200;
/// Best-score arrangement indices, including F-RANDOM / MF-RANDOM (10 / 11).
pub const SKIN_REF_BMZ_BEST_SCORE_ARRANGE_1P: i32 = 19_201;
pub const SKIN_REF_BMZ_BEST_SCORE_ARRANGE_2P: i32 = 19_202;
/// Actual DP option (OFF / FLIP / BATTLE / BATTLE AS), not the score bucket.
pub const SKIN_REF_BMZ_BEST_SCORE_DOUBLE_OPTION: i32 = 19_203;
/// BMZ extension: Select key filter image/number index. `0..=9` follow beatoraja
/// `ModeFilter.getSkinNumber()` (8/9 stay reserved for SINGLE / DOUBLE), and BMZ adds
/// `10=4K`, `11=6K`, `12=8K`. The legacy `ref=11` keeps mapping 4K/6K/8K to ALL (0).
pub const SKIN_REF_BMZ_SELECT_MODE_INDEX: i32 = 19_250;
/// PGREAT / (all other judgements, including empty POOR), truncated to two
/// decimals. Integer is -1 for infinity and both parts are zero before a judge.
pub const SKIN_REF_BMZ_JUDGMENT_RATIO_INTEGER: i32 = 19_260;
pub const SKIN_REF_BMZ_JUDGMENT_RATIO_FRACTION: i32 = 19_261;
/// Full chart duration in minutes, without beatoraja 1163's modulo 60.
pub const SKIN_REF_BMZ_CHART_TOTAL_MINUTES: i32 = 19_262;
/// Current BMZ FREQ playback multiplier, integer and hundredths.
pub const SKIN_REF_BMZ_PLAYBACK_INTEGER: i32 = 19_263;
pub const SKIN_REF_BMZ_PLAYBACK_FRACTION: i32 = 19_264;
/// Result-style integer and signed hundredths for up to 100 recent hits (FAST positive).
pub const SKIN_REF_BMZ_RECENT_TIMING: i32 = 19_265;
pub const SKIN_REF_BMZ_RECENT_TIMING_FRACTION: i32 = 19_266;
pub const SKIN_REF_BMZ_RECENT_STDDEV: i32 = 19_267;
pub const SKIN_REF_BMZ_RECENT_STDDEV_FRACTION: i32 = 19_268;

/// Selected or played chart's note count, indexed by BMZ lane.
pub const SKIN_REF_BMZ_LANE_NOTES_BASE: i32 = 19_270;
pub const SKIN_REF_BMZ_LANE_NOTES_LAST: i32 =
    SKIN_REF_BMZ_LANE_NOTES_BASE + bmz_core::lane::LEGACY_LANE_COUNT as i32 - 1;

/// Single-song Result lane ranks (number, text and image index).
pub const SKIN_REF_BMZ_LANE_RANK_BASE: i32 = 20_230;
pub const SKIN_REF_BMZ_LANE_RANK_LAST: i32 =
    SKIN_REF_BMZ_LANE_RANK_BASE + bmz_core::lane::LEGACY_LANE_COUNT as i32 - 1;
/// Single-song Result lane EX rates, formatted as percent text.
pub const SKIN_TEXT_BMZ_LANE_EX_RATE_BASE: i32 = 20_246;
pub const SKIN_TEXT_BMZ_LANE_EX_RATE_LAST: i32 =
    SKIN_TEXT_BMZ_LANE_EX_RATE_BASE + bmz_core::lane::LEGACY_LANE_COUNT as i32 - 1;
/// Single-song Result lane BP (number).
pub const SKIN_REF_BMZ_LANE_BP_BASE: i32 = 20_262;
pub const SKIN_REF_BMZ_LANE_BP_LAST: i32 =
    SKIN_REF_BMZ_LANE_BP_BASE + bmz_core::lane::LEGACY_LANE_COUNT as i32 - 1;

/// The original 16-slot ranges are a public skin ABI. Keep them in place,
/// including Scratch2 at index 15, and append the other keys in separate blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinLaneValue {
    Notes,
    Rank,
    ExRate,
    Bp,
}

impl SkinLaneValue {
    const fn bases(self) -> (i32, i32) {
        match self {
            Self::Notes => (SKIN_REF_BMZ_LANE_NOTES_BASE, 20_510),
            Self::Rank => (SKIN_REF_BMZ_LANE_RANK_BASE, 20_550),
            Self::ExRate => (SKIN_TEXT_BMZ_LANE_EX_RATE_BASE, 20_590),
            Self::Bp => (SKIN_REF_BMZ_LANE_BP_BASE, 20_630),
        }
    }

    pub fn id(self, lane: bmz_core::lane::Lane) -> i32 {
        let (original, extended) = self.bases();
        let i = lane.index();
        if i < bmz_core::lane::LEGACY_LANE_COUNT {
            original + i as i32
        } else {
            extended + (i - bmz_core::lane::LEGACY_LANE_COUNT) as i32
        }
    }

    pub fn decode(id: i32) -> Option<(Self, usize)> {
        use bmz_core::lane::{LANE_COUNT, LEGACY_LANE_COUNT};
        if !(SKIN_REF_BMZ_LANE_NOTES_BASE..=20_667).contains(&id) {
            return None;
        }
        for property in [Self::Notes, Self::Rank, Self::ExRate, Self::Bp] {
            let (base, extra) = property.bases();
            if (base..base + LEGACY_LANE_COUNT as i32).contains(&id) {
                return Some((property, (id - base) as usize));
            }
            if (extra..extra + (LANE_COUNT - LEGACY_LANE_COUNT) as i32).contains(&id) {
                return Some((property, LEGACY_LANE_COUNT + (id - extra) as usize));
            }
        }
        None
    }
}

pub const SKIN_OPTION_BMZ_KEY_MODE_24K: i32 = 20_500;
pub const SKIN_OPTION_BMZ_KEY_MODE_48K: i32 = 20_501;
pub const SKIN_OPTION_BMZ_SOURCE_KEY_MODE_24K: i32 = 20_502;
pub const SKIN_OPTION_BMZ_SOURCE_KEY_MODE_48K: i32 = 20_503;

/// DETAIL OPTIONS v1. Number/text/option are independent namespaces.
pub const SKIN_REF_DETAIL_OPTIONS_BASE: i32 = 19_300;
pub const SKIN_REF_DETAIL_OPTIONS_LAST: i32 = 19_312;
pub const SKIN_TEXT_DETAIL_OPTIONS_BASE: i32 = 19_300;
pub const SKIN_TEXT_DETAIL_OPTIONS_LAST: i32 = 19_309;
pub const SKIN_OPTION_DETAIL_OPTIONS_BASE: i32 = 19_300;
pub const SKIN_OPTION_DETAIL_OPTIONS_LAST: i32 = 19_305;
/// Slots 0..6 are visible, 7/8 are the left/right offscreen animation buffers.
pub const SKIN_DETAIL_OPTIONS_ROW_BASE: i32 = 19_400;
pub const SKIN_DETAIL_OPTIONS_ROW_LAST: i32 = 19_489;
pub const SKIN_DETAIL_OPTIONS_ROW_STRIDE: i32 = 10;
pub const SKIN_EVENT_DETAIL_OPTIONS_PREVIOUS: i32 = 19_300;
pub const SKIN_EVENT_DETAIL_OPTIONS_NEXT: i32 = 19_301;
pub const SKIN_EVENT_DETAIL_OPTIONS_DECREASE: i32 = 19_302;
pub const SKIN_EVENT_DETAIL_OPTIONS_INCREASE: i32 = 19_303;
pub const SKIN_EVENT_DETAIL_OPTIONS_SELECT_ID: i32 = 19_304;
pub const SKIN_EVENT_DETAIL_OPTIONS_ROW_BASE: i32 = 19_310;
pub const SKIN_EVENT_DETAIL_OPTIONS_ROW_LAST: i32 = 19_318;
/// Per visible/draw slot: decrease, increase. Numeric rows only.
pub const SKIN_EVENT_DETAIL_OPTIONS_NUMERIC_BASE: i32 = 19_320;
pub const SKIN_EVENT_DETAIL_OPTIONS_NUMERIC_LAST: i32 = 19_337;
/// BMZ extension: BMS `#TEXTxx` / channel #99 text shown on the play screen.
/// `20100..=20199` is reserved for chart text and is outside beatoraja's
/// custom timer range (`10000..=19999`) and BMZ's `19000..` refs.
pub const SKIN_TEXT_BMZ_CHART_TEXT: i32 = 20_100;
/// True while the text of [`SKIN_TEXT_BMZ_CHART_TEXT`] is not empty.
pub const SKIN_OPTION_BMZ_CHART_TEXT_VISIBLE: i32 = 20_101;
/// Elapsed ms since the latest channel #99 event, including repeats of the same text
/// and switches to empty text. OFF before the first event.
pub const SKIN_TIMER_BMZ_CHART_TEXT_EVENT: i32 = 20_102;
/// BMS `#TEXT00` (nanasi miss message) definition. Empty when undefined.
pub const SKIN_TEXT_BMZ_CHART_MISS_TEXT: i32 = 20_103;
/// True while the `#TEXT00` miss message replaces [`SKIN_TEXT_BMZ_CHART_TEXT`].
pub const SKIN_OPTION_BMZ_CHART_MISS_TEXT_ACTIVE: i32 = 20_104;
/// Elapsed ms since the miss message display (re)started. OFF while inactive.
pub const SKIN_TIMER_BMZ_CHART_MISS_TEXT: i32 = 20_105;

/// Currently displayed system notification or background task status.
pub const SKIN_TEXT_BMZ_SYSTEM_MESSAGE: i32 = 20_300;
pub const SKIN_OPTION_BMZ_SYSTEM_MESSAGE_VISIBLE: i32 = 20_301;

/// `20400..=20499` is reserved for difficulty tables.
pub const SKIN_TEXT_BMZ_DIFFICULTY_TABLES_TEXT: i32 = 20_400;
pub const SKIN_TEXT_BMZ_DIFFICULTY_TABLE_1: i32 = 20_401;
pub const SKIN_TEXT_BMZ_DIFFICULTY_TABLE_10: i32 = 20_410;
pub const SKIN_OPTION_BMZ_DIFFICULTY_TABLES_VISIBLE: i32 = 20_411;

pub fn detail_options_numeric_event(id: i32) -> Option<(usize, i32)> {
    (SKIN_EVENT_DETAIL_OPTIONS_NUMERIC_BASE..=SKIN_EVENT_DETAIL_OPTIONS_NUMERIC_LAST)
        .contains(&id)
        .then(|| {
            let index = id - SKIN_EVENT_DETAIL_OPTIONS_NUMERIC_BASE;
            ((index / 2) as usize, if index % 2 == 0 { -1 } else { 1 })
        })
}

/// Eight choice cells per visible item; number/text/option/event namespaces
/// remain independent. Half of each 64-ID item block is reserved.
pub const SKIN_DETAIL_OPTIONS_CHOICE_BASE: i32 = 19_500;
pub const SKIN_DETAIL_OPTIONS_CHOICE_LAST: i32 = 20_075;
pub const SKIN_DETAIL_OPTIONS_CHOICE_ITEM_STRIDE: i32 = 64;
pub const SKIN_DETAIL_OPTIONS_CHOICE_STRIDE: i32 = 4;
pub const SKIN_DETAIL_OPTIONS_CHOICES: usize = 8;

pub fn detail_options_choice_slot(id: i32) -> Option<(usize, usize, i32)> {
    (SKIN_DETAIL_OPTIONS_CHOICE_BASE..=SKIN_DETAIL_OPTIONS_CHOICE_LAST).contains(&id).then(|| {
        let index = id - SKIN_DETAIL_OPTIONS_CHOICE_BASE;
        let within = index % SKIN_DETAIL_OPTIONS_CHOICE_ITEM_STRIDE;
        (
            (index / SKIN_DETAIL_OPTIONS_CHOICE_ITEM_STRIDE) as usize,
            (within / SKIN_DETAIL_OPTIONS_CHOICE_STRIDE) as usize,
            within % SKIN_DETAIL_OPTIONS_CHOICE_STRIDE,
        )
    })
}

pub fn is_detail_options_event(id: i32) -> bool {
    if super::DetailMenuAction::from_event(id).is_some() {
        return true;
    }
    (SKIN_EVENT_DETAIL_OPTIONS_PREVIOUS..=SKIN_EVENT_DETAIL_OPTIONS_SELECT_ID).contains(&id)
        || (SKIN_EVENT_DETAIL_OPTIONS_ROW_BASE..=SKIN_EVENT_DETAIL_OPTIONS_ROW_LAST).contains(&id)
        || detail_options_numeric_event(id).is_some()
        || detail_options_choice_slot(id)
            .is_some_and(|(_, choice, field)| choice < SKIN_DETAIL_OPTIONS_CHOICES && field == 0)
}
/// beatoraja EventFactory.scoring_rule. The numeric property 345 is a separate namespace.
pub const SKIN_EVENT_SCORING_RULE: i32 = 345;
/// Lua result skin の定数 `Expand_op` 代入を宣言的クリックイベントへ変換する ID。
/// beatoraja の正数イベント ID と衝突しない BMZ 内部予約値を使う。
pub const SKIN_EVENT_RESULT_PANEL_IR: i32 = -10_001;
pub const SKIN_EVENT_RESULT_PANEL_GRAPH: i32 = -10_002;
pub const SKIN_EVENT_RESULT_PANEL_TOGGLE: i32 = -10_007;
pub const SKIN_TIMER_RESULT_PANEL_GRAPH_ON: i32 = 19076;
pub const SKIN_TIMER_RESULT_PANEL_GRAPH_OFF: i32 = 19077;
pub const SKIN_TIMER_RESULT_PANEL_RANKING_ON: i32 = 19078;
pub const SKIN_TIMER_RESULT_PANEL_RANKING_OFF: i32 = 19079;
pub const SKIN_TIMER_RESULT_PANEL_CHANGE: i32 = 19080;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ResultPanelConfig {
    pub default: ResultPanelDefault,
    pub toggle: ResultPanelToggle,
    pub arrows: ResultPanelArrows,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultPanelDefault {
    #[default]
    Graph,
    Ranking,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultPanelToggle {
    #[default]
    E2Press,
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultPanelArrows {
    #[default]
    Direct,
    Toggle,
    None,
}

/// BMZ IR scope selection events for compatible skins.
pub const SKIN_EVENT_IR_SCOPE_GLOBAL: i32 = -10_003;
pub const SKIN_EVENT_IR_SCOPE_RIVAL: i32 = -10_004;
pub const SKIN_EVENT_IR_SCOPE_TOGGLE: i32 = -10_005;
/// Cycle Select session mode by argument sign without starting playback (zero is a no-op).
pub const SKIN_EVENT_SELECT_SESSION_MODE: i32 = -10_006;
/// Backward-compatible Rust aliases for the initial Result-only names.
pub const SKIN_EVENT_RESULT_IR_SCOPE_GLOBAL: i32 = SKIN_EVENT_IR_SCOPE_GLOBAL;
pub const SKIN_EVENT_RESULT_IR_SCOPE_RIVAL: i32 = SKIN_EVENT_IR_SCOPE_RIVAL;
pub const SKIN_EVENT_RESULT_IR_SCOPE_TOGGLE: i32 = SKIN_EVENT_IR_SCOPE_TOGGLE;
/// Clear the visible daily statistics window without deleting score history.
pub const SKIN_EVENT_DAILY_STATISTICS_RESET: i32 = -10_100;
/// Lua callback から変換する runtime event の内部予約 ID 範囲。
/// beatoraja 正数イベント ID と衝突しないよう負数を使う。
pub const SKIN_EVENT_RUNTIME_BASE: i32 = -20_000;
/// Lua `act` function の runtime callback を表す予約 event ID 範囲。
/// `SKIN_EVENT_LUA_ACT_BASE - callback_id` で、callback 0..=999_999 を表す。
pub const SKIN_EVENT_LUA_ACT_BASE: i32 = -1_000_000;
pub const SKIN_EVENT_LUA_ACT_LAST: i32 = -1_999_999;

/// Event ID for the Lua `act` runtime callback `callback_id`.
pub fn lua_act_event_id(callback_id: usize) -> Option<i32> {
    let offset = i32::try_from(callback_id).ok()?;
    let id = SKIN_EVENT_LUA_ACT_BASE.checked_sub(offset)?;
    (id >= SKIN_EVENT_LUA_ACT_LAST).then_some(id)
}

/// Runtime callback ID of a Lua `act` event, or None for any other event.
pub fn lua_act_callback_id(event_id: i32) -> Option<usize> {
    (SKIN_EVENT_LUA_ACT_LAST..=SKIN_EVENT_LUA_ACT_BASE)
        .contains(&event_id)
        .then(|| (SKIN_EVENT_LUA_ACT_BASE - event_id) as usize)
}
/// beatoraja `NUMBER_RANDOM_1P_1KEY..NUMBER_RANDOM_2P_SCR` (450..469).
/// BMZではResult互換に加え、Play/Selectの確定済み固定配置にも使用する。
pub const SKIN_RANDOM_LANE_REF_BASE: i32 = 450;
pub const SKIN_RANDOM_LANE_REF_COUNT: usize = 20;
/// `SkinDrawState::dynamic_timer_ms` のスロット数。
pub const SKIN_DYNAMIC_TIMER_COUNT: usize = 64;

/// Which IR ranking supplies standard IR refs for this skin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IrScopeBinding {
    /// Preserve beatoraja-compatible global ranking behavior.
    #[default]
    Global,
    /// Bind standard IR refs to the scope currently selected by the player.
    Active,
}

/// Backward-compatible type alias for the initial Result-only name.
pub type ResultIrScopeBinding = IrScopeBinding;

/// Optional Result IR scope switch input declared by a BMZ-compatible skin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultIrScopeToggle {
    #[default]
    None,
    E1Press,
}

/// Optional Select IR scope switch input declared by a BMZ-compatible skin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectIrScopeToggle {
    #[default]
    None,
    E3Press,
}

pub fn string_array_refs(values: &[String; 10]) -> [&str; 10] {
    std::array::from_fn(|index| values[index].as_str())
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkinDynamicTimerDef {
    pub id: i32,
    pub observe: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkinFixedDelayTimerDef {
    pub id: i32,
    #[serde(rename = "sourceTimer")]
    pub source_timer: i32,
    #[serde(rename = "delayMs")]
    pub delay_ms: i32,
}

/// PeacefulPlay 互換のキーロガーで、表示列 (1 始まり) が読む key-on timer。
/// Lua の `keylogger-button-on-<lane>` の draw callback から推論する。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct SkinKeyloggerLaneDef {
    pub lane: usize,
    #[serde(rename = "keyonTimer")]
    pub keyon_timer: i32,
}

/// 描画ランタイムで保持する bool フラグの初期値。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkinRuntimeFlagDef {
    pub id: i32,
    #[serde(default)]
    pub initial: bool,
}

/// event ID を受けて複数の runtime flag を反転する宣言的イベント。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkinRuntimeEventDef {
    pub id: i32,
    #[serde(default, rename = "toggleFlags")]
    pub toggle_flags: Vec<i32>,
    /// BMZ extension: logical input press edge that dispatches this runtime event.
    #[serde(default, rename = "triggerAction")]
    pub trigger_action: Option<SkinRuntimeTriggerAction>,
}

/// Runtime event trigger that does not require Lua-side input or file access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinRuntimeTriggerAction {
    E1Press,
    E2Press,
    E3Press,
    E4Press,
    UiLeftPress,
    UiRightPress,
    UiUpPress,
    UiDownPress,
}

impl SkinRuntimeTriggerAction {
    pub const fn index(self) -> usize {
        match self {
            Self::E1Press => 0,
            Self::E2Press => 1,
            Self::E3Press => 2,
            Self::E4Press => 3,
            Self::UiLeftPress => 4,
            Self::UiRightPress => 5,
            Self::UiUpPress => 6,
            Self::UiDownPress => 7,
        }
    }
}

/// スキン音声に対する宣言的な再生・停止命令。
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SkinAudioActionDef {
    pub action: SkinAudioActionKind,
    pub path: String,
    #[serde(default = "default_skin_audio_volume")]
    pub volume: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkinAudioActionKind {
    Play,
    Loop,
    Stop,
}

/// 条件が単一 timer の ON へ落とせる Lua `customEvents` 定義。
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SkinCustomEventDef {
    pub id: i32,
    #[serde(default)]
    pub timer: i32,
    #[serde(default)]
    pub once: bool,
    #[serde(default, rename = "audioActions")]
    pub audio_actions: Vec<SkinAudioActionDef>,
}

fn default_skin_audio_volume() -> f32 {
    1.0
}
