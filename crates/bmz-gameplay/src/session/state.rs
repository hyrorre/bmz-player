use bmz_audio::loudness::MAX_PLAY_GAIN;

use super::*;

/// Input phase for skins with independent idle and scratch speeds. Keep
/// sub-millisecond time and direction across frames, including READY.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScratchMotion {
    /// Same per-frame rounding as the default offset, excluding synthetic axis holds.
    pub digital_delta_ms: [i64; 2],
    pub analog_held_us: [i64; 2],
    pub analog_signed_us: [i64; 2],
    pub held_us: [i64; 2],
    pub signed_us: [i64; 2],
}

impl ScratchMotion {
    /// Move one turntable between the host's DP controls and an SP session.
    pub fn copy_side_from(&mut self, to: usize, source: &Self, from: usize) {
        self.digital_delta_ms[to] = source.digital_delta_ms[from];
        self.analog_held_us[to] = source.analog_held_us[from];
        self.analog_signed_us[to] = source.analog_signed_us[from];
        self.held_us[to] = source.held_us[from];
        self.signed_us[to] = source.signed_us[from];
    }

    pub fn advance(
        &mut self,
        key_mode: LayoutKeyMode,
        elapsed_us: i64,
        keyon: &[Option<TimeUs>; LANE_COUNT],
        held: &[LaneKeyHold; LANE_COUNT],
        legacy_delta_ms: &mut [i64; LANE_COUNT],
    ) {
        self.advance_with_legacy_ms(
            key_mode,
            elapsed_us,
            elapsed_us / 1000,
            keyon,
            held,
            legacy_delta_ms,
        );
    }

    pub(super) fn advance_with_legacy_ms(
        &mut self,
        key_mode: LayoutKeyMode,
        elapsed_us: i64,
        legacy_ms: i64,
        keyon: &[Option<TimeUs>; LANE_COUNT],
        held: &[LaneKeyHold; LANE_COUNT],
        legacy_delta_ms: &mut [i64; LANE_COUNT],
    ) {
        if elapsed_us <= 0 {
            return;
        }
        for &lane in key_mode.active_lanes() {
            let i = lane.index();
            if keyon[i].is_none() {
                continue;
            }
            let sign = match held[i].direction.unwrap_or(ScratchDirection::Down) {
                ScratchDirection::Up => 1,
                ScratchDirection::Down => -1,
            };
            if lane.is_scratch() {
                let side = usize::from(lane == Lane::Scratch2);
                if !held[i].is_analog() {
                    self.digital_delta_ms[side] = (self.digital_delta_ms[side]
                        + sign * legacy_ms * 2)
                        .rem_euclid(SCRATCH_ANGLE_PERIOD_MS);
                } else {
                    self.analog_held_us[side] =
                        self.analog_held_us[side].saturating_add(elapsed_us);
                    self.analog_signed_us[side] =
                        self.analog_signed_us[side].saturating_add(sign * elapsed_us);
                }
                self.held_us[side] = self.held_us[side].saturating_add(elapsed_us);
                self.signed_us[side] = self.signed_us[side].saturating_add(sign * elapsed_us);
            }
            // Preserve beatoraja's integer millisecond phase and wrap period.
            legacy_delta_ms[i] =
                (legacy_delta_ms[i] + sign * legacy_ms * 2).rem_euclid(SCRATCH_ANGLE_PERIOD_MS);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Ready,
    Playing,
    Finished,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HispeedMode {
    Normal,
    Classic,
    Floating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatingPolicy {
    Disabled,
    Toggle,
    Locked,
}

#[derive(Debug, Clone, Copy)]
pub struct PlayOffsets {
    pub input_offset_us: i64,
    pub visual_offset_us: i64,
}

pub const INPUT_OFFSET_AUTO_ADJUST_MIN_US: i64 = -500_000;
pub const INPUT_OFFSET_AUTO_ADJUST_MAX_US: i64 = 500_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputOffsetAutoAdjustState {
    pub sum_delta_us: i64,
    pub count: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct PlayAudioMix {
    pub master_volume: f32,
    /// 譜面の等倍ミックスから求めた固定ゲイン。マスター・キー音・BGMの設定には依存しない。
    ///
    /// 正規化のON/OFFでは上書きせず、`effective_normalization_gain`で適用値を決める。
    pub chart_normalization_gain: f32,
    pub normalize_chart_volume: bool,
    pub key_volume: f32,
    pub bgm_volume: f32,
    /// キー音自動再生モード。ON なら押鍵時のキー音を鳴らさず、譜面の生タイミング
    /// (入力オフセット・表示オフセットの影響を受けない `NoteEvent.time`) で
    /// キー音を自動再生する。音量は `key_volume` を使う。
    pub auto_keysound: bool,
    /// `auto_keysound` 有効時、空押し (判定候補が無かった押下) の代替キー音も
    /// 鳴らすかどうか。
    pub auto_keysound_fallback: bool,
    /// `auto_keysound` 有効時、地雷命中時の譜面指定キー音も鳴らすかどうか。
    pub auto_keysound_mine: bool,
}

impl PlayAudioMix {
    pub fn with_chart_normalization_gain(mut self, gain: f32) -> Self {
        self.chart_normalization_gain = gain;
        self
    }

    pub fn effective_normalization_gain(self) -> f32 {
        let gain = self.chart_normalization_gain;
        if self.normalize_chart_volume && gain.is_finite() {
            gain.clamp(0.0, MAX_PLAY_GAIN)
        } else {
            1.0
        }
    }

    pub(super) fn key_gain(self) -> f32 {
        self.channel_gain(self.key_volume)
    }

    pub fn bgm_gain(self) -> f32 {
        self.channel_gain(self.bgm_volume)
    }

    fn channel_gain(self, volume: f32) -> f32 {
        (self.effective_normalization_gain() * volume * self.master_volume)
            .clamp(0.0, MAX_PLAY_GAIN)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlaySkinOffset {
    pub id: i32,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub r: i32,
    pub a: i32,
}

#[derive(Debug, Clone, Copy)]
pub struct FrameTimes {
    pub audio_now: TimeUs,
    pub audio_schedule_until: TimeUs,
}

#[derive(Debug, Clone, Default)]
pub struct BgmScheduler {
    pub next_index: usize,
    pub(super) skip: std::collections::HashSet<usize>,
}

/// キー音自動再生用のレーン別カーソル。押下有無に関わらず、譜面の生タイミング
/// (入力オフセット・表示オフセットの影響を受けない `NoteEvent.time`) でキー音を鳴らす。
#[derive(Debug, Clone)]
pub struct AutoKeysoundScheduler {
    pub next_note_index: [usize; LANE_COUNT],
    pub(super) skip: std::collections::HashSet<(NoteId, SoundId)>,
    /// A seek's start: a note before it is never scheduled, wherever it is stored (a lane stored
    /// out of time order can keep one behind the resume cursor).
    not_before: Option<TimeUs>,
}

impl Default for AutoKeysoundScheduler {
    fn default() -> Self {
        Self { next_note_index: [0; LANE_COUNT], skip: Default::default(), not_before: None }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum AssistLevel {
    #[default]
    None,
    LightAssist,
    Assist,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AssistRuntime {
    /// 選択されたアシスト。beatoraja button 301..307 を bit 0..6 に対応させる。
    pub configured_mask: u32,
    /// 実際に譜面・判定へ効果が出たアシスト。
    pub effective_mask: u32,
    pub level: AssistLevel,
    pub judge_area: bool,
    pub mark_note: bool,
    pub bpm_guide: bool,
    pub extra_note_depth: u8,
    pub mine_mode: i64,
    pub scroll_mode: i64,
    pub long_note_mode: i64,
}

#[derive(Debug, Clone)]
pub struct ReplayLaneProjection {
    /// Physical/chart lane to the source replay lane. `None` omits inputs on
    /// presentation-only lanes from the saved source-mode replay.
    pub record_to_source: [Option<Lane>; LANE_COUNT],
    /// Source replay lane to the physical/chart lane for fixed mappings.
    pub playback_to_chart: [Lane; LANE_COUNT],
    /// Candidate chart lanes for a projected source scratch. Dynamic 7K-to-9K
    /// modes select the closest pending scratch note from this set.
    pub playback_scratch_lane_mask: [bool; LANE_COUNT],
    pub active_playback_scratch_lane: Option<Lane>,
}

impl AssistRuntime {
    /// EX SCORE・BP・コンボ等の通常スコアを更新できるか。
    ///
    /// beatoraja の `updateScore=false` は結果全体を破棄する指定ではなく、
    /// 数値ベストを更新せず、クリアランプ・回数・統計だけを更新する指定として扱われる。
    pub const fn score_update_enabled(self) -> bool {
        matches!(self.level, AssistLevel::None)
    }
}

pub struct GameSession {
    pub comparisons: Vec<RuleComparison>,
    pub comparison_only: bool,
    pub conditional: super::conditional::ConditionalRuntime,
    pub play_end: Arc<PlayEndSignal>,
    /// SessionMode is owned by the app crate; keep its stable skin/API index so
    /// Result can preserve the mode even when a battle target is attached.
    pub session_mode_index: u8,
    pub chart: Arc<PlayableChart>,
    /// LN policy / course override 適用後の譜面で実際にスコア対象となるノート数。
    /// Tap と LongStart に加えて、CN / HCN の LongEnd を数える。
    pub scored_total_notes: u32,
    pub assist: AssistRuntime,
    /// `chart` の BPM 変化と STOP を取り込んだ tick<->time マップ。
    /// スクロール位置を BPM に追従させるために使う。
    pub timing_map: Arc<TimingMap>,
    pub audio_clock: AudioClock,
    pub input_system: InputSystem,
    pub judge: JudgeEngine,
    /// プロファイル既定の判定窓。`#RANK` / `#EXRANK` 倍率の基準値。
    pub base_judge_window: JudgeWindow,
    pub base_judge_windows: JudgeWindows,
    pub rule_mode: RuleMode,
    pub score: ScoreState,
    /// All opponent scoring, timers and independent replay state.
    pub opponent: OpponentRuntime,
    /// Course-mode display combo carry. ScoreState remains per-chart for
    /// storage; these fields only affect the rendered combo/max combo.
    pub course_combo_carry: u32,
    pub course_combo_carry_active: bool,
    pub course_max_combo: u32,
    pub gauge: GaugeState,
    pub replay_recorder: ReplayRecorder,
    pub replay_player: Option<ReplayPlayer>,
    /// Recorded chart-time judgement scale, independent of viewing speed.
    pub replay_judge_rate_percent: u16,
    /// Optional source-mode replay normalization used by presentation-only
    /// key-mode conversions such as score-eligible 7K-to-9K.
    pub replay_lane_projection: Option<ReplayLaneProjection>,
    /// Some の場合、リプレイが担当するレーンだけ true。
    /// 通常リプレイの None は従来通り全レーンをリプレイが占有する。
    pub replay_lane_mask: Option<[bool; LANE_COUNT]>,
    /// 対戦ゴーストなど、描画・判定は行うが主プレイヤーのスコア／ゲージ／音声へ
    /// 反映しないレーン。
    pub display_only_lane_mask: [bool; LANE_COUNT],
    pub autoplay: Option<AutoplayController>,
    pub recent_inputs: Vec<InputEvent>,
    /// 各レーンのキー押下開始時刻。押下中のみ Some。skin の keyon タイマー(100..=107)。
    pub lane_keyon_started_at: [Option<TimeUs>; LANE_COUNT],
    /// 各レーンのキー解放時刻。離した直後のみ Some(次の Press でクリア)。skin の keyoff タイマー(120..=127)。
    pub lane_keyoff_started_at: [Option<TimeUs>; LANE_COUNT],
    /// Held inputs and the active turntable direction for each lane.
    pub lane_key_hold: [LaneKeyHold; LANE_COUNT],
    /// Extra turntable phase accumulated by scratch input, in beatoraja scratch-angle ms.
    pub lane_scratch_angle_delta_ms: [i64; LANE_COUNT],
    pub scratch_motion: ScratchMotion,
    pub scratch_angle_last_render_at: Option<TimeUs>,
    /// オートプレイで Press したレーンの自動 Release 予定時刻。
    /// `audio_now` がこの時刻を超えたら keyon → keyoff へ遷移する。
    pub lane_auto_release_at: [Option<TimeUs>; LANE_COUNT],
    pub recent_judgements: Vec<JudgementEvent>,
    /// 判定が発生した瞬間の表示用コンボを保持した判定列。
    ///
    /// DP/BATTLE では左右の判定表示が独立して残るため、現在の全体コンボから
    /// 再計算せず、beatoraja と同じく各判定時点の値を描画へ渡す。
    pub recent_display_judgements: Vec<DisplayJudgementEvent>,
    /// 直近の BAD / POOR の譜面時刻 (`is_misslayer_judge`)。BMS `#TEXT00` のミス表示に使う。
    /// 判定列と違い表示時間で捨てないため、ミスレイヤー時間が長くても失わない。
    pub last_miss_judgement_time: Option<TimeUs>,
    /// 直近のミスより後に処理した最初の PGREAT / GREAT / GOOD の譜面時刻。
    /// `hide_misslayer_on_good` のとき、ミスレイヤーと同じく `#TEXT00` のミス表示を消す。
    /// 時刻ではなく処理順で決めるため、multi-BAD の同時刻 BAD→GOOD は消し、GOOD→BAD は残す。
    pub miss_hidden_by_good_time: Option<TimeUs>,
    /// Skin runtime がフレーム間で入力・判定履歴を構築するためのイベント列。
    /// `advance_session_frame` の終端で drain し、長時間プレイでもセッション側に
    /// 無制限に蓄積しない。sequence は同一時刻のイベント順も一意にする。
    pub pending_skin_events: Vec<SkinRuntimeEvent>,
    pub next_skin_event_sequence: u64,
    /// Result 統計グラフ用の最終ノート判定詳細。
    /// beatoraja の Result は譜面上の Note.state / playTime を走査してグラフ化するため、
    /// BMZ でも score 集計とは別に note_id 単位の判定差分を保持する。
    pub result_judgements: HashMap<NoteId, ResultJudgementDetail>,
    /// HitErrorVisualizer 用の直近判定タイミング (ms)。beatoraja `recentJudges` 相当。
    pub hit_error_ring: HitErrorRing,
    /// Gauge increase animation start time. Skin timer 42/43 uses elapsed time from here.
    pub gauge_increase_started_at: Option<TimeUs>,
    /// Gauge max animation start time. Skin timer 44/45 is active while the current gauge is maxed.
    pub gauge_max_started_at: Option<TimeUs>,
    /// Full combo animation start time. Set once when all notes have been judged
    /// and the combo still matches the total note count.
    pub full_combo_started_at: Option<TimeUs>,
    pub bgm_scheduler: BgmScheduler,
    pub auto_keysound_scheduler: AutoKeysoundScheduler,
    pub offsets: PlayOffsets,
    pub input_offset_auto_adjust_enabled: bool,
    pub input_offset_auto_adjust: Option<InputOffsetAutoAdjustState>,
    pub audio_mix: PlayAudioMix,
    pub hispeed: f32,
    /// プレイ開始時の表示上のHS値。比率方式のHS変更で、1回の変化量の基準にする。
    pub hispeed_change_base: f32,
    pub hispeed_mode: HispeedMode,
    pub base_hispeed_mode: HispeedMode,
    pub floating_policy: FloatingPolicy,
    pub normal_hispeed_level: u8,
    pub target_green_number: u32,
    pub constant_enabled: bool,
    /// このプレイでCONSTANTが一度でもONだったか。OFFに戻しても false にしない。
    pub constant_used: bool,
    pub constant_fade_ms: i32,
    pub guide_se_enabled: bool,
    /// 未処理の通常ノートを判定ラインへ滞留させる表示設定。
    pub note_retention: bool,
    /// プレイスキンが `DST_NOTE2` を持つ。beatoraja と同じく、キーモードによらず
    /// 見逃しノーツを判定ラインに留めてから落として描く。
    pub missed_note_fall: bool,
    /// Floating hispeed の曲開始前基準 BPM。曲開始後は現在 BPM で再計算する。
    pub hsfix_base_bpm: f64,
    /// HS CONFIG = LR2。Classic倍率をHS-FIXの基準BPMに対するBPM150基準の値として扱う。
    pub lr2_hispeed: bool,
    pub lift: f32,
    pub lane_cover: f32,
    /// レーンカバー(SUDDEN+)の表示有無。
    /// false のときは描画/判定の visible_max 計算で lane_cover が 0 として扱われる。
    pub lane_cover_visible: bool,
    /// beatoraja `OPTION_LANECOVER1_ON` (271): SUDDEN+ 機能が有効か。
    pub lanecover_enabled: bool,
    /// beatoraja `OPTION_LIFT1_ON` (272): LIFT 機能が有効か。
    pub lift_enabled: bool,
    /// beatoraja `OPTION_HIDDEN1_ON` (273): HIDDEN 機能が有効か。
    pub hidden_enabled: bool,
    /// beatoraja `PlayConfig.enableHispeedAutoAdjust`。
    pub hispeed_auto_adjust: bool,
    /// Start/Select 押下中など、レーンカバー数値表示を出す状態。
    pub lane_cover_changing: bool,
    pub hidden_cover: f32,
    pub skin_offsets: Vec<PlaySkinOffset>,
    pub bga_enabled: bool,
    pub poor_bga_duration_us: i64,
    pub hide_misslayer_on_good: bool,
    pub play_keysound_on_miss: bool,
    /// Optional chart-event deadline before the usual result margin. This is
    /// independent of scoring/chart length and of decoded PCM durations.
    pub result_wait_end_time: Option<TimeUs>,
    pub bga_stretch: i32,
    /// LN モードでも終端 (tail) キャップを描画するか。既定 OFF (beatoraja 準拠)。
    pub show_ln_tail_cap: bool,
    /// レーン上に不可視ノーツの位置を表示する。判定・音声処理は参照しない。
    pub show_hidden_notes: bool,
    /// Visibility only. The replay keeps its precomputed presses across toggles and seeks.
    pub show_replay_inputs: bool,
    /// Practice の区間切り出し前から不可視だったノーツ。`None` ならすべての不可視ノーツが表示対象。
    /// 描画キャッシュは譜面の差し替えで作り直すため、ここで保持する。
    pub practice_source_hidden_notes: Option<Arc<HashSet<NoteId>>>,
    pub hide_auto_scratch_notes: bool,
    /// Scratch lanes AUTO SCRATCH / BATTLE AS took out of scoring. Their notes
    /// are display-only even under full autoplay, which never presses them.
    pub auto_scratch_lanes: [bool; LANE_COUNT],
    /// HCN passing 中のレーン状態。beatoraja の TIMER_HCN_ACTIVE / TIMER_HCN_DAMAGE 相当。
    /// HCN の区間内 (始端ノート判定済み) のレーンのみ Some。
    pub lane_hcn_timer: [Option<HcnLaneTimer>; LANE_COUNT],
    /// HCN キー音のミュート状態。終端を BAD 以下で判定済みの passing HCN のみ Some。
    pub lane_hcn_keysound_muted: [Option<bool>; LANE_COUNT],
    /// 判定処理で発火したキー音。EmptyPoor や LN 終端のように、スコア対象
    /// note_id とキー音対象 note_id が一致しないケースがあるため別に持つ。
    pub pending_keysounds: Vec<KeySoundEvent>,
    /// 当該フレームで適用するキー音音量変更。`advance_session_frame` の終端で
    /// `SessionFrame.keysound_volumes` に吸い出される (app 層が audio engine に反映)。
    pub pending_keysound_volumes: Vec<(NoteId, f32)>,
    /// beatoraja `event_index(BUTTON_HSFIX=55)`。
    pub hsfix_index: i32,
    pub input_timestamp_anchor: Option<InputTimestampAnchor>,
    /// 当該フレーム中に発火した Mine ヒット。`advance_session_frame` の終端で
    /// `SessionFrame.mine_hits` に吸い出される（app 層が地雷 SE を鳴らす）。
    pub pending_mine_hits: Vec<MineHitEvent>,
    pub state: PlayState,
    /// プレイヤーの操作 (Esc / START+SELECT 長押しなど) で曲の途中に止めたか。
    /// `state` はゲージ落ちと同じ `Failed` になるため、完走判定にはこちらを使う。
    pub manually_stopped: bool,
    /// Explicit completion that closed scoring before natural settlement.
    pub finished_early: bool,
    /// 採用する結果を確定し、採点を閉じた譜面時刻。
    ///
    /// 自然確定 ([`super::natural_result_settled`]) か、`Finished` / `Failed` への
    /// 停止境界で一度だけ設定する。以後の入力はスコア・ゲージ・コンボ・判定詳細・
    /// 記録用リプレイを変更せず、表示とキー音だけを進める。新しいセッションでは `None`。
    pub scoring_closed_at: Option<TimeUs>,
    /// Natural result settlement for play effects. Manual exits and failures do not start it.
    pub natural_result_settled_at: Option<TimeUs>,
    /// HCN ゲージ増減の前回更新時刻。
    pub last_hcn_gauge_at: Option<TimeUs>,
    /// LR2: how far each lane was integrated when an edge of its own took it past the
    /// poll's time. Lanes without one are integrated to `last_hcn_gauge_at`.
    pub lane_hcn_gauge_at: [Option<TimeUs>; LANE_COUNT],
}

/// A silent judge of the same performed chart. Only the primary session owns
/// the input backend, audio output, branch selection and replay recording.
pub struct RuleComparison {
    pub session: GameSession,
    pub frame_judgements: Vec<JudgementEvent>,
    pub interrupted: bool,
    pub(super) inputs: Vec<crate::replay::TimedInput>,
}

impl RuleComparison {
    pub fn new(mut session: GameSession) -> Self {
        session.comparison_only = true;
        session.state = PlayState::Playing;
        session.input_offset_auto_adjust = None;
        session.judge.prepare_comparison_lanes(&mut session.chart);
        // A batched replay can reach the first late input before this
        // comparison has advanced on its own clock.
        super::frame::sync_judge_windows(&mut session, TimeUs(0));
        Self { session, frame_judgements: Vec::new(), inputs: Vec::new(), interrupted: false }
    }
}

impl GameSession {
    /// CONSTANTの表示設定を変える。ONにしたことは、比較用のセッションも含めて残す。
    /// 採点を終えたセッションの成績は変えない。比較側だけが判定を続けている間がこれに当たる。
    pub fn set_constant_enabled(&mut self, enabled: bool) {
        self.constant_enabled = enabled;
        if enabled {
            self.constant_used |= self.scoring_closed_at.is_none();
            for comparison in &mut self.comparisons {
                comparison.session.constant_used |= comparison.session.scoring_closed_at.is_none();
            }
        }
    }

    /// 結果の保存に使うアシスト。LR2ルールでCONSTANTを使ったプレイはLight Assist以上にする。
    /// 全レーンのリプレイ再生は、記録時ではなく今の表示設定なので対象外。
    pub fn result_assist(&self) -> AssistRuntime {
        let mut assist = self.assist;
        if self.lr2_auto_scratch_settled() {
            assist.level = assist.level.max(AssistLevel::Assist);
        }
        let replay_playback = self.replay_player.is_some() && self.replay_lane_mask.is_none();
        if self.rule_mode == RuleMode::Lr2 && self.constant_used && !replay_playback {
            assist.level = assist.level.max(AssistLevel::LightAssist);
        }
        assist
    }

    /// Whether the LR2 rule's AUTO SCRATCH took something that is part of the play. A branch
    /// changes nothing before its evaluation, so what comes before the earliest undecided one
    /// stays. At the end of a play the DEFAULT branches left in the chart are what was played.
    pub fn lr2_auto_scratch_settled(&self) -> bool {
        self.rule_mode == RuleMode::Lr2
            && self.chart.metadata.lr2_auto_scratch_from.is_some_and(|first| {
                matches!(self.state, PlayState::Finished | PlayState::Failed)
                    || super::conditional::next_evaluation(self).is_none_or(|at| first < at)
            })
    }

    /// Read the resolved modes from the same chart the judge is advancing.
    pub fn key_modes(&self) -> bmz_core::key_mode::PlayKeyModes {
        let modes = self.chart.metadata.key_modes;
        if self.opponent.local.is_some() {
            use bmz_core::key_mode::{KeyTransformation, PlayKeyModes};
            let auto_scratch = self.auto_scratch_lanes[Lane::Scratch.index()];
            return PlayKeyModes::try_new(
                modes.source(),
                KeyTransformation::LocalBattle { auto_scratch },
            )
            .unwrap_or(modes);
        }
        modes
    }

    /// Inclusive cutoff of the primary. A replay can discover a fatal miss
    /// earlier than the live update that delivered it to the gauge.
    pub fn replay_stop_scored_through(&self) -> Option<TimeUs> {
        if self.manually_stopped || self.finished_early {
            Some(self.conditional.processed_time.unwrap_or(TimeUs(-1)))
        } else if self.state == PlayState::Failed && !self.judge.is_legacy() {
            self.gauge.current().death_point.map(|point| point.time)
        } else {
            None
        }
    }

    /// 採用する結果の確定時刻。採点を閉じていない `Playing` の間は `None`。
    ///
    /// 更新を経ずに終了状態へ置かれたセッションは、現在の譜面時刻を停止境界とする。
    pub fn result_settled_at(&self) -> Option<TimeUs> {
        self.scoring_closed_at.or_else(|| {
            matches!(self.state, PlayState::Finished | PlayState::Failed)
                .then(|| self.audio_clock.now())
        })
    }

    /// 手動中断を、gameplay の所有スレッドで現在の状態に対して再確認してから適用する。
    ///
    /// 全ノーツ処理後・採点確定後・終了後に届いた要求は、確定済みの結果を
    /// FAILED へ再分類しないよう無視する。
    pub fn request_manual_stop(&mut self) -> bool {
        let stopped = self.stop_if_unsettled();
        let Some(other) = self.local_player_mut() else { return stopped };
        let other_stopped = other.stop_if_unsettled();
        if stopped != other_stopped {
            // The remaining side is either in the outro or has no playable
            // notes (e.g. AUTO SCRATCH). A stop at time zero can reach the
            // owner before READY has transitioned to Playing.
            let settled = if stopped { other } else { self };
            if matches!(settled.state, PlayState::Ready | PlayState::Playing) {
                settled.finish_playback();
            }
        }
        stopped || other_stopped
    }

    fn stop_if_unsettled(&mut self) -> bool {
        if !matches!(self.state, PlayState::Ready | PlayState::Playing)
            || self.scoring_closed_at.is_some()
            || self.judge.is_exhausted(&self.chart)
        {
            return false;
        }
        self.state = PlayState::Failed;
        self.manually_stopped = true;
        true
    }

    /// Practice の中断要求。ノーツが残る間は手動中断し、所有スレッドで既に全ノーツを
    /// 処理していた場合は明示的な退出として完走扱いで終える。
    ///
    /// Practice は要求の直後に時計を止めて終了演出へ進むため、要求を拒否して
    /// `Playing` のまま残すと自然確定へ進めず、そのラウンドの結果を取得できない。
    pub fn request_practice_round_end(&mut self) -> bool {
        self.request_manual_stop() || self.request_finish()
    }

    /// 全ノーツ処理後の明示的な退出要求。`Playing` の間だけ `Finished` にし、
    /// 途中 FAILED などの確定済みの終了理由を上書きしない。
    pub fn request_finish(&mut self) -> bool {
        let other_finished = self.local_player_mut().is_some_and(Self::request_finish);
        if self.state != PlayState::Playing {
            return other_finished;
        }
        self.finish_playback();
        true
    }

    fn finish_playback(&mut self) {
        self.finished_early = self.scoring_closed_at.is_none();
        self.state = PlayState::Finished;
    }

    pub(super) fn recorded_replay_end(&self) -> Option<&bmz_chart::kaleid::KaleidPlayEvidence> {
        if self.replay_lane_mask.is_some() {
            return None;
        }
        self.replay_player
            .as_ref()?
            .kaleid
            .as_ref()
            .filter(|evidence| evidence.manually_stopped || evidence.finished_early)
    }
}

/// G-BATTLE opponent state. The opponent uses its own chart and judge cursor so
/// its arrangement never changes the primary player's score chart.
pub struct BattleOpponentSession {
    pub conditional: super::conditional::ConditionalRuntime,
    pub chart: Arc<PlayableChart>,
    pub scored_total_notes: u32,
    pub judge: JudgeEngine,
    pub base_judge_windows: JudgeWindows,
    pub rule_mode: RuleMode,
    pub score: ScoreState,
    pub gauge: GaugeState,
    pub replay_player: Option<ReplayPlayer>,
    /// A judgement history has no input timestamps. It drives only the
    /// opponent's score and presentation, without running the input judge.
    pub ghost: Option<BattleGhost>,
    /// The opponent replay's recorded rate, independent of the primary clock.
    pub replay_judge_rate_percent: u16,
    /// Full autoplay fallback used when the provider has no input replay.
    pub autoplay: Option<AutoplayController>,
    /// G-BATTLE presents the opponent on the primary player's final lane
    /// arrangement even when replay judgement uses the rival's arrangement.
    pub display_uses_primary_arrangement: bool,
    /// Publish opponent judgements to the battle skin's 2P judgement region.
    /// Normal mode still advances the opponent score for comparison, but its
    /// single-player judgement/combo presentation must remain primary-only.
    pub publish_display_judgements: bool,
    /// Skin timer 43/45/49 state owned by the independent opponent rather than
    /// the legacy display-only 2P path on `GameSession`.
    pub gauge_increase_started_at: Option<TimeUs>,
    pub gauge_max_started_at: Option<TimeUs>,
    pub full_combo_started_at: Option<TimeUs>,
    pub lane_keyon_started_at: [Option<TimeUs>; LANE_COUNT],
    pub lane_key_hold: [LaneKeyHold; LANE_COUNT],
    pub lane_hcn_timer: [Option<HcnLaneTimer>; LANE_COUNT],
    pub last_hcn_gauge_at: Option<TimeUs>,
    /// LR2: how far each lane was integrated when an edge of its own took it past the
    /// poll's time. Lanes without one are integrated to `last_hcn_gauge_at`.
    pub lane_hcn_gauge_at: [Option<TimeUs>; LANE_COUNT],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResultJudgementDetail {
    pub judge: Judge,
    pub side: TimingSide,
    /// BMZ 判定エンジンの差分。正が入力遅れ、負が入力早め。
    pub delta: TimeUs,
    pub time: TimeUs,
}

#[derive(Debug, Clone)]
pub struct FrameOutput<TSnapshot> {
    pub render_snapshot: TSnapshot,
    /// 当該フレームで発生した判定。result graph など、app 層がフレーム単位で
    /// 蓄積する副作用に使う。
    pub judgements: Vec<JudgementEvent>,
    /// 当該フレームで踏んだ Mine ノーツ。app 層が地雷 SE を鳴らすのに使う。
    pub mine_hits: Vec<MineHitEvent>,
    /// 当該フレームで適用するキー音音量変更 (HCN 早離し時のミュート/復帰)。
    pub keysound_volumes: Vec<(NoteId, f32)>,
    /// 当該フレームで発生した、skin runtime 向けの順序付き入力・判定イベント。
    pub skin_events: Vec<SkinRuntimeEvent>,
    pub state: PlayState,
}

#[derive(Debug, Clone)]
pub struct SessionFrame {
    pub times: FrameTimes,
    pub judgements: Vec<JudgementEvent>,
    /// 当該フレームで踏んだ Mine ノーツ。地雷 SE 再生など、UI / audio 側の
    /// 副作用処理に使う。`apply_judge_outcome` の中ですでにゲージは削っている。
    pub mine_hits: Vec<MineHitEvent>,
    /// 当該フレームで適用するキー音音量変更 (HCN 早離し時のミュート/復帰)。
    /// app 層が audio engine の `set_note_volume` に反映する。
    pub keysound_volumes: Vec<(NoteId, f32)>,
    /// 当該フレームで発生した、skin runtime 向けの順序付き入力・判定イベント。
    pub skin_events: Vec<SkinRuntimeEvent>,
    pub state: PlayState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinRuntimeEvent {
    pub sequence: u64,
    pub kind: SkinRuntimeEventKind,
    /// The result of this press, after applying the outcome. Simultaneous
    /// inputs can all precede their judgement events in the presentation queue.
    /// Releases, unscored presses (including LN heads) and non-input events have none.
    pub press_judgement: Option<(Judge, TimingSide)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayJudgementEvent {
    pub judgement: JudgementEvent,
    pub combo: u32,
    /// 演出の開始時刻。実入力では入力オフセット補正前の譜面時刻を保持する。
    /// 採点・FAST/SLOW・リプレイ用の `judgement.time` とは独立する。
    pub display_time: TimeUs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkinRuntimeEventKind {
    Input(InputEvent),
    Judgement(JudgementEvent),
}

impl BgmScheduler {
    /// Starts scheduling at `start_time` without recreating BGM events that
    /// have already passed. Events exactly on the boundary remain playable.
    pub fn starting_at(chart: &PlayableChart, start_time: TimeUs) -> Self {
        Self {
            next_index: chart.bgm_events.partition_point(|event| event.time < start_time),
            ..Self::default()
        }
    }

    /// Starts scheduling at `start_time` and recreates only BGM voices that
    /// began earlier but whose decoded sample still spans the seek position.
    ///
    /// BGM events use `StopSameSound`, so only the latest past event for each
    /// sound ID can still be active. A later short event therefore prevents an
    /// older long event with the same ID from being resurrected.
    pub fn starting_at_with_carryover(
        chart: &PlayableChart,
        start_time: TimeUs,
        clock: &AudioClock,
        volume: f32,
        mut sample_duration_us: impl FnMut(SoundId) -> Option<i64>,
    ) -> (Self, Vec<ScheduledSound>) {
        Self::carryover(chart, start_time, clock, volume, None, |sound, elapsed| {
            (sample_duration_us(sound.sound_id)? > elapsed).then(|| {
                (u128::try_from(elapsed).unwrap_or(0) * u128::from(clock.sample_rate) / 1_000_000)
                    .min(u128::from(u64::MAX)) as u64
            })
        })
    }

    fn carryover(
        chart: &PlayableChart,
        start_time: TimeUs,
        clock: &AudioClock,
        volume: f32,
        history: Option<&BgmSeekHistory>,
        mut seek_offset: impl FnMut(ScheduledSound, i64) -> Option<u64>,
    ) -> (Self, Vec<ScheduledSound>) {
        let mut scheduler = Self::starting_at(chart, start_time);
        if let Some(history) = history {
            for (index, key) in
                chart.metadata.conditional_bgm_keys.iter().enumerate().skip(scheduler.next_index)
            {
                if history.played.contains(key) {
                    scheduler.skip.insert(index);
                }
            }
        }
        // A boundary event restarts the same sound at the requested position,
        // so its pre-seek voice must not be heard even for the first callback.
        let mut seen_sounds = chart.bgm_events[scheduler.next_index..]
            .iter()
            .enumerate()
            .take_while(|(_, event)| event.time == start_time)
            .filter(|(index, _)| !scheduler.skip.contains(&(index + scheduler.next_index)))
            .map(|(_, event)| event.sound)
            .collect::<std::collections::HashSet<_>>();
        let mut carryover = Vec::new();
        let mut add = |id, event: BgmSeekEvent| {
            if seen_sounds.insert(id) {
                let mut sound = event.sound;
                sound.start_time = clock.time_to_instant(start_time);
                sound.start_frame = clock.start_output_frame;
                sound.volume = (volume * sound.volume).clamp(0.0, MAX_PLAY_GAIN);
                if let Some(offset) = seek_offset(sound, start_time.0.saturating_sub(event.time.0))
                {
                    sound.sample_offset_frames = offset;
                    carryover.push((event.time, sound));
                }
            }
        };
        if let Some(history) = history {
            for (&id, &event) in &history.latest {
                add(id, event);
            }
        } else {
            for event in chart.bgm_events[..scheduler.next_index].iter().rev() {
                add(event.sound, BgmSeekEvent::new(chart, event));
            }
        }
        carryover.sort_by_key(|(time, sound)| (*time, sound.sound_id.0));
        (scheduler, carryover.into_iter().map(|(_, sound)| sound).collect())
    }

    pub fn schedule_until(
        &mut self,
        chart: &PlayableChart,
        clock: &AudioClock,
        until: TimeUs,
        volume: f32,
        audio: &mut dyn AudioScheduler,
    ) {
        while let Some(event) = chart.bgm_events.get(self.next_index) {
            if event.time > until {
                break;
            }

            if self.skip.remove(&self.next_index) {
                self.next_index += 1;
                continue;
            }

            let chart_volume = bmz_chart::volume::chart_channel_volume_factor(
                bmz_chart::volume::chart_volume_at_time(&chart.bgm_volume_events, event.time),
            );
            audio.schedule_from_chart(
                ScheduledSound {
                    bus: bmz_core::audio_mixer::Bus::Bgm,
                    immediate: !clock.schedule_ahead,
                    start_time: clock
                        .schedule_ahead
                        .then(|| clock.time_to_instant(event.time))
                        .flatten(),
                    start_frame: if clock.schedule_ahead {
                        clock.time_to_output_frame(event.time)
                    } else {
                        0
                    },
                    sample_offset_frames: 0,
                    sample_end_frames: None,
                    source_slice: None,
                    note_id: None,
                    sound_id: event.sound,
                    volume: (volume * chart_volume).clamp(0.0, MAX_PLAY_GAIN),
                    pan: 0.0,
                    loop_playback: false,
                    fade_in_frames: 0,
                    fade_out_frames: 0,
                    catch_up: clock.schedule_ahead,
                    restart_policy: RestartPolicy::StopSameSound,
                }
                .with_chart_slice(chart),
            );

            self.next_index += 1;
        }
    }

    pub fn is_done(&self, chart: &PlayableChart) -> bool {
        self.next_index >= chart.bgm_events.len()
    }
}

#[derive(Clone, Copy, Debug)]
struct BgmSeekEvent {
    time: TimeUs,
    sound: ScheduledSound,
}

impl BgmSeekEvent {
    fn new(chart: &PlayableChart, event: &bmz_chart::model::SoundEvent) -> Self {
        let volume = bmz_chart::volume::chart_channel_volume_factor(
            bmz_chart::volume::chart_volume_at_time(&chart.bgm_volume_events, event.time),
        );
        let mut sound =
            ScheduledSound::one_shot(0, event.sound, volume, 0.0).with_chart_slice(chart);
        sound.bus = bmz_core::audio_mixer::Bus::Bgm;
        sound.restart_policy = RestartPolicy::StopSameSound;
        Self { time: event.time, sound }
    }
}

/// Captures the original slice and restart behavior at each branch boundary
/// while the seek is restoring the conditional timeline.
#[derive(Debug, Default)]
pub(super) struct BgmSeekHistory {
    since: Option<TimeUs>,
    played: std::collections::HashSet<bmz_chart::conditional::BgmKey>,
    latest: std::collections::HashMap<SoundId, BgmSeekEvent>,
}

impl BgmSeekHistory {
    pub(super) fn record_before(&mut self, chart: &PlayableChart, until: TimeUs) {
        let start = self
            .since
            .map_or(0, |since| chart.bgm_events.partition_point(|event| event.time < since));
        for (index, event) in chart
            .bgm_events
            .iter()
            .enumerate()
            .skip(start)
            .take_while(|(_, event)| event.time < until)
        {
            if chart
                .metadata
                .conditional_bgm_keys
                .get(index)
                .is_none_or(|key| self.played.insert(*key))
            {
                self.latest.insert(event.sound, BgmSeekEvent::new(chart, event));
            }
        }
        self.since = Some(until);
    }
}

impl GameSession {
    pub fn clear_bgm_seek_history(&mut self) {
        self.conditional.bgm_seek_history = None;
    }

    pub fn bgm_after_seek(
        &self,
        start_time: TimeUs,
        volume: f32,
        seek_offset: impl FnMut(ScheduledSound, i64) -> Option<u64>,
    ) -> (BgmScheduler, Vec<ScheduledSound>) {
        BgmScheduler::carryover(
            &self.chart,
            start_time,
            &self.audio_clock,
            volume,
            self.conditional.bgm_seek_history.as_deref(),
            seek_offset,
        )
    }
}

impl AutoKeysoundScheduler {
    /// Skip notes before the seek position while keeping notes exactly on the boundary.
    pub fn starting_at(chart: &PlayableChart, start_time: TimeUs) -> Self {
        let mut scheduler = Self { not_before: Some(start_time), ..Self::default() };
        for &lane in chart.layout_key_mode().active_lanes() {
            scheduler.next_note_index[lane.index()] =
                chart.first_note_index_at_or_after(lane, start_time);
        }
        scheduler
    }

    /// A conditional branch replaced `old` with `new`. Each lane continues after the notes it has
    /// already walked, found by ID, so a note stored behind the cursor with an earlier time is
    /// still scheduled. The sounds of the walked notes that `new` keeps are not scheduled again,
    /// and `not_before` is kept.
    pub(super) fn rebind_chart(&mut self, old: &PlayableChart, new: &PlayableChart) {
        for lane in Lane::ALL {
            let index = lane.index();
            let old_notes = old.notes_for_lane(lane);
            let walked = &old_notes[..self.next_note_index[index].min(old_notes.len())];
            let done: std::collections::HashSet<NoteId> = walked.iter().map(|n| n.id).collect();
            let new_notes = new.notes_for_lane(lane);
            let cursor = new_notes.iter().take_while(|n| done.contains(&n.id)).count();
            let remaining: std::collections::HashSet<NoteId> =
                new_notes[cursor..].iter().map(|n| n.id).collect();
            for note in walked {
                if remaining.contains(&note.id) {
                    self.skip.extend(note.sounds().map(|sound| (note.id, sound)));
                }
            }
            self.next_note_index[index] = cursor;
        }
    }

    pub fn schedule_until(
        &mut self,
        chart: &PlayableChart,
        display_only_lane_mask: &[bool; LANE_COUNT],
        clock: &AudioClock,
        until: TimeUs,
        volume: f32,
        audio: &mut dyn AudioScheduler,
        play_end: &PlayEndSignal,
    ) {
        for &lane in chart.layout_key_mode().active_lanes() {
            let lane_index = lane.index();
            if display_only_lane_mask[lane_index] {
                continue;
            }
            let notes = chart.notes_for_lane(lane);
            while let Some(note) = notes.get(self.next_note_index[lane_index]) {
                // A pending exit stops this batch at once so a dense chart cannot delay it.
                // Only audio is cut short; scoring applies the request between updates, and
                // a rejected request leaves the remaining notes for the next update.
                if play_end.interrupts_update() {
                    return;
                }
                if note.time > until {
                    break;
                }
                self.next_note_index[lane_index] += 1;

                if !note.kind.is_scheduled_keysound() {
                    continue;
                }
                if self.not_before.is_some_and(|start| note.time < start) {
                    continue;
                }

                let chart_volume = bmz_chart::volume::chart_channel_volume_factor(
                    bmz_chart::volume::chart_volume_at_time(&chart.key_volume_events, note.time),
                );
                for sound_id in note.sounds() {
                    if self.skip.remove(&(note.id, sound_id)) {
                        continue;
                    }
                    audio.schedule_from_chart(
                        ScheduledSound {
                            bus: bmz_core::audio_mixer::Bus::Key,
                            immediate: !clock.schedule_ahead,
                            start_time: clock
                                .schedule_ahead
                                .then(|| clock.time_to_instant(note.time))
                                .flatten(),
                            start_frame: if clock.schedule_ahead {
                                clock.time_to_output_frame(note.time)
                            } else {
                                0
                            },
                            sample_offset_frames: 0,
                            sample_end_frames: None,
                            source_slice: None,
                            note_id: Some(note.id),
                            sound_id,
                            volume: (volume * chart_volume).clamp(0.0, MAX_PLAY_GAIN),
                            pan: 0.0,
                            loop_playback: false,
                            fade_in_frames: 0,
                            fade_out_frames: 0,
                            // Keysounds must start at the sample head. catch_up seek
                            // into short kick/bass WAVs sounds like a pitch change;
                            // a few ms late from-head is preferable and keeps manual
                            // key-press latency the same path.
                            catch_up: false,
                            restart_policy: RestartPolicy::StopSameSound,
                        }
                        .with_chart_slice(chart),
                    );
                }
            }
        }
    }
}

pub fn compute_frame_times(session: &GameSession) -> FrameTimes {
    let audio_now = session.audio_clock.now();
    let audio_schedule_until =
        TimeUs(audio_now.0.saturating_add(schedule_ahead_us(&session.audio_clock)));
    // A recorded stop bounds only the updates that can still score or end the
    // replay. The ending after it follows the clock, as it did in the recorded play.
    if matches!(session.state, PlayState::Ready | PlayState::Playing)
        && let Some(end) = session.recorded_replay_end()
    {
        // Finish leaves already queued audio playing. Reproduce the recording's
        // last scheduling window even if the viewer changes the playback speed.
        let tail = if end.manually_stopped || !session.audio_clock.schedule_ahead {
            0
        } else {
            audio_schedule_ahead_us(session.replay_judge_rate_percent)
        };
        let final_horizon = TimeUs(end.ended_at.0.saturating_add(tail));
        return FrameTimes {
            audio_now: audio_now.min(end.ended_at),
            audio_schedule_until: if audio_now >= end.ended_at {
                final_horizon
            } else {
                audio_schedule_until.min(final_horizon)
            },
        };
    }
    FrameTimes { audio_now, audio_schedule_until }
}

/// Chart-time width of the scheduling window. Wake deadlines use the same width.
pub(crate) fn schedule_ahead_us(clock: &AudioClock) -> i64 {
    if clock.schedule_ahead { audio_schedule_ahead_us(clock.playback_rate_percent()) } else { 0 }
}

fn audio_schedule_ahead_us(playback_rate_percent: u16) -> i64 {
    ((i128::from(AUDIO_SCHEDULE_AHEAD_US) * i128::from(playback_rate_percent)) / 100)
        .clamp(0, i128::from(i64::MAX)) as i64
}

#[cfg(test)]
mod frame_time_tests {
    use super::*;

    #[test]
    fn audio_schedule_horizon_preserves_wall_time_across_playback_rates() {
        assert_eq!(audio_schedule_ahead_us(25), 25_000);
        assert_eq!(audio_schedule_ahead_us(100), 100_000);
        assert_eq!(audio_schedule_ahead_us(300), 300_000);
    }
}
