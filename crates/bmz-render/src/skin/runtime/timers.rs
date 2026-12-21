use super::*;

/// 発火時刻のラッチや `dynamicTimer` observe 条件のエッジ検出を行う skin timer
/// ランタイム。scene ごとに Renderer が保持する。
#[derive(Debug, Clone)]
pub struct DynamicTimerRuntime {
    start_input_started_at_ms: Option<i32>,
    start_input_last_now_ms: Option<i32>,
    runtime_flags: HashMap<i32, bool>,
    runtime_flags_initialized: bool,
    starts: [Option<i32>; SKIN_DYNAMIC_TIMER_COUNT],
    logical_input_initialized: bool,
    logical_input_held: [bool; SKIN_BMZ_INPUT_COUNT],
    logical_input_starts: [Option<i32>; SKIN_BMZ_INPUT_COUNT],
    e1_e2_press_started_at_ms: Option<i32>,
    e1_e2_release_started_at_ms: Option<i32>,
    keybeam_keyon_starts: [Option<i64>; LANE_COUNT],
    keybeam_keyoff_starts: [Option<i64>; LANE_COUNT],
    keybeam_keyon_elapsed: [Option<i32>; LANE_COUNT],
    keybeam_keyoff_elapsed: [Option<i32>; LANE_COUNT],
    keybeam_suppressed: [bool; LANE_COUNT],
    keybeam_fade_allowed: [bool; LANE_COUNT],
    key_logger: KeyLoggerRuntime,
    judge_lane: JudgeLaneRuntime,
    gauge_animation: GaugeAnimationRuntime,
    hit_error: HitErrorVisualizerRuntime,
    qwilight: crate::skin::qwilight_animation::KeyAnimationRuntime,
}

#[derive(Debug, Clone)]
pub(in crate::skin) struct KeyLoggerRuntime {
    last_sequence: Option<u64>,
    frame: KeyLoggerFrame,
    press_history_us: VecDeque<i64>,
    cached_nps: u32,
    last_nps_update_us: Option<i64>,
    last_press_us: [Option<i64>; LANE_COUNT],
    next_event_slot: [usize; LANE_COUNT],
}

/// 同じ履歴を参照するフレームはタイムスタンプだけを更新する。
/// 全レーン × 16押下分の経過時間は、スキンが参照した要素だけを求める。
#[derive(Debug, Clone, PartialEq)]
pub struct KeyLoggerFrame {
    now_us: Option<i64>,
    pub(in crate::skin) events: Arc<KeyLoggerEvents>,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::skin) struct KeyLoggerEvents {
    chattering_started_us: [Option<i64>; LANE_COUNT],
    pub(in crate::skin) judge_counts: [[u32; 4]; LANE_COUNT],
    pub(in crate::skin) fast_slow_counts: [[u32; 3]; LANE_COUNT],
    /// 押下の chart time。経過時間も `ingest` の chart time から求める
    /// (`advance` の play scene 経過時間とは READY 前の分だけずれる)。
    event_started_us: [[Option<i64>; 16]; LANE_COUNT],
    pub(in crate::skin) event_judge: [[u8; 16]; LANE_COUNT],
    pub(in crate::skin) event_fast_slow: [[u8; 16]; LANE_COUNT],
}

impl Default for KeyLoggerFrame {
    fn default() -> Self {
        static EMPTY: std::sync::LazyLock<Arc<KeyLoggerEvents>> = std::sync::LazyLock::new(|| {
            Arc::new(KeyLoggerEvents {
                chattering_started_us: [None; LANE_COUNT],
                judge_counts: [[0; 4]; LANE_COUNT],
                fast_slow_counts: [[0; 3]; LANE_COUNT],
                event_started_us: [[None; 16]; LANE_COUNT],
                event_judge: [[0; 16]; LANE_COUNT],
                event_fast_slow: [[0; 16]; LANE_COUNT],
            })
        });
        Self { now_us: None, events: Arc::clone(&EMPTY) }
    }
}

impl KeyLoggerFrame {
    pub fn event_ms(&self, lane: usize, slot: usize) -> Option<i32> {
        let started = (*self.events.event_started_us.get(lane)?.get(slot)?)?;
        let elapsed_us = self.now_us?.saturating_sub(started);
        Some((elapsed_us / 1_000).clamp(i32::MIN as i64, i32::MAX as i64) as i32)
    }

    pub fn chattering_ms(&self, lane: usize) -> Option<i32> {
        let started = (*self.events.chattering_started_us.get(lane)?)?;
        let elapsed_us = self.now_us?.saturating_sub(started);
        (0..=KEYLOGGER_CHATTERING_DURATION_US)
            .contains(&elapsed_us)
            .then_some((elapsed_us / 1_000) as i32)
    }
}

impl Default for KeyLoggerRuntime {
    fn default() -> Self {
        Self {
            last_sequence: None,
            frame: KeyLoggerFrame::default(),
            press_history_us: VecDeque::new(),
            cached_nps: 0,
            last_nps_update_us: None,
            last_press_us: [None; LANE_COUNT],
            next_event_slot: [0; LANE_COUNT],
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PendingKeyLoggerPress {
    /// キーロガーの列 (0 始まり)。
    lane: usize,
    input_lane: Lane,
    time_us: i64,
    slot: usize,
    classification: Option<KeyLoggerClassification>,
}

#[derive(Debug, Clone, Copy)]
struct KeyLoggerClassification {
    judge: usize,
    side: Option<usize>,
}

/// 入力レーンを書き込むキーロガーの列 (0 始まり)。skin が表示列ごとの key-on timer を
/// 持てばその対応に従い (PeacefulPlay の 7 to 9 版のレーン割り当て)、無ければキーモードの
/// レーン順を使う。
fn keylogger_column(
    lane: Lane,
    key_mode: KeyMode,
    skin_lanes: &[SkinKeyloggerLaneDef],
) -> Option<usize> {
    if skin_lanes.is_empty() {
        return key_mode.active_lanes().iter().position(|candidate| *candidate == lane);
    }
    skin_lanes
        .iter()
        .find(|def| SkinKeyProperty::KeyOn.lane(def.keyon_timer, key_mode) == Some(lane))
        .and_then(|def| def.lane.checked_sub(1))
        .filter(|column| *column < LANE_COUNT)
}

const KEYLOGGER_NPS_UPDATE_INTERVAL_US: i64 = 1_000_000;
const KEYLOGGER_CHATTERING_DEFAULT_THRESHOLD_MS: i64 = 50;
const KEYLOGGER_CHATTERING_DURATION_US: i64 = 2_000_000;

/// BMZ拡張の判定領域×Scratch/鍵盤別の最新判定。
///
/// 標準判定表示の800msリストとは別にrenderer runtimeへラッチし、destinationの
/// timer/loopだけで各チャンネルの表示時間を決められるようにする。
#[derive(Debug, Clone)]
struct JudgeLaneRuntime {
    last_now_us: Option<i64>,
    region_count: Option<usize>,
    region_started_us: [Option<i64>; MAX_JUDGE_REGIONS],
    region_judge_index: [Option<usize>; MAX_JUDGE_REGIONS],
    region_combo: [u32; MAX_JUDGE_REGIONS],
    region_timing_sign: [Option<i8>; MAX_JUDGE_REGIONS],
    region_timing_ms: [Option<i32>; MAX_JUDGE_REGIONS],
    started_us: [Option<i64>; SKIN_BMZ_JUDGE_LANE_COUNT],
    judge_index: [Option<usize>; SKIN_BMZ_JUDGE_LANE_COUNT],
    timing_sign: [Option<i8>; SKIN_BMZ_JUDGE_LANE_COUNT],
    timing_ms: [Option<i32>; SKIN_BMZ_JUDGE_LANE_COUNT],
    timing_ms_suppressed: [bool; SKIN_BMZ_JUDGE_LANE_COUNT],
}

impl Default for JudgeLaneRuntime {
    fn default() -> Self {
        Self {
            last_now_us: None,
            region_count: None,
            region_started_us: [None; MAX_JUDGE_REGIONS],
            region_judge_index: [None; MAX_JUDGE_REGIONS],
            region_combo: [0; MAX_JUDGE_REGIONS],
            region_timing_sign: [None; MAX_JUDGE_REGIONS],
            region_timing_ms: [None; MAX_JUDGE_REGIONS],
            started_us: [None; SKIN_BMZ_JUDGE_LANE_COUNT],
            judge_index: [None; SKIN_BMZ_JUDGE_LANE_COUNT],
            timing_sign: [None; SKIN_BMZ_JUDGE_LANE_COUNT],
            timing_ms: [None; SKIN_BMZ_JUDGE_LANE_COUNT],
            timing_ms_suppressed: [false; SKIN_BMZ_JUDGE_LANE_COUNT],
        }
    }
}

impl Default for DynamicTimerRuntime {
    fn default() -> Self {
        Self {
            start_input_started_at_ms: None,
            start_input_last_now_ms: None,
            runtime_flags: HashMap::new(),
            runtime_flags_initialized: false,
            starts: [None; SKIN_DYNAMIC_TIMER_COUNT],
            logical_input_initialized: false,
            logical_input_held: [false; SKIN_BMZ_INPUT_COUNT],
            logical_input_starts: [None; SKIN_BMZ_INPUT_COUNT],
            e1_e2_press_started_at_ms: None,
            e1_e2_release_started_at_ms: None,
            keybeam_keyon_starts: [None; LANE_COUNT],
            keybeam_keyoff_starts: [None; LANE_COUNT],
            keybeam_keyon_elapsed: [None; LANE_COUNT],
            keybeam_keyoff_elapsed: [None; LANE_COUNT],
            keybeam_suppressed: [false; LANE_COUNT],
            keybeam_fade_allowed: [false; LANE_COUNT],
            key_logger: KeyLoggerRuntime::default(),
            judge_lane: JudgeLaneRuntime::default(),
            gauge_animation: GaugeAnimationRuntime::default(),
            hit_error: HitErrorVisualizerRuntime::default(),
            qwilight: Default::default(),
        }
    }
}

impl DynamicTimerRuntime {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// スキン install / scene 再入場時に、timer と runtime flag を初期状態へ戻す。
    pub fn reset_for_document(&mut self, document: Option<&SkinDocument>) {
        self.reset();
        if let Some(document) = document {
            self.initialize_runtime_flags(document);
        }
    }

    /// beatoraja の各 scene が `now > skin.input` を初めて満たした描画フレームで
    /// TIMER_STARTINPUT (1) を開始する。閾値を超えた量ではなく、実際に
    /// `switchTimer(..., true)` が呼ばれた時点を 0 ms としてラッチする。
    pub fn start_input_elapsed_ms(&mut self, now_ms: i32, input_ms: i32) -> Option<i32> {
        if self.start_input_last_now_ms.is_some_and(|last| now_ms < last) {
            self.start_input_started_at_ms = None;
        }
        self.start_input_last_now_ms = Some(now_ms);

        if now_ms <= input_ms {
            self.start_input_started_at_ms = None;
            return None;
        }

        let started_at = self.start_input_started_at_ms.get_or_insert(now_ms);
        Some(now_ms.saturating_sub(*started_at))
    }

    /// 宣言済み runtime event を dispatch する。対象 event がなければ false。
    pub fn dispatch_runtime_event(&mut self, document: &SkinDocument, event_id: i32) -> bool {
        self.ensure_runtime_flags(document);
        let mut handled = false;
        for event in document.runtime_events.iter().filter(|event| event.id == event_id) {
            handled = true;
            for flag_id in &event.toggle_flags {
                let flag = self.runtime_flags.entry(*flag_id).or_insert(false);
                *flag = !*flag;
            }
        }
        handled
    }

    /// observe 条件を評価し、`state.dynamic_timer_ms` を更新する。
    pub fn advance(&mut self, document: &SkinDocument, state: &mut SkinDrawState, now_ms: i32) {
        self.qwilight.advance(document, state, now_ms);
        self.gauge_animation.advance(document, state);
        self.hit_error.advance(document, state);
        self.ensure_runtime_flags(document);
        self.advance_logical_inputs(document, state.logical_input_held, now_ms);
        state.runtime_flags.clone_from(&self.runtime_flags);
        state.logical_input_press_ms =
            self.logical_input_starts.map(|start| start.map(|start| now_ms.saturating_sub(start)));
        state.e1_e2_press_ms =
            self.e1_e2_press_started_at_ms.map(|start| now_ms.saturating_sub(start));
        state.e1_e2_release_ms =
            self.e1_e2_release_started_at_ms.map(|start| now_ms.saturating_sub(start));
        self.advance_keybeam(state);
        self.key_logger.write_state(state);
        self.judge_lane.write_state(state);
        state.keylogger_exclude_cool = !document.graph.iter().any(|graph| {
            graph.id.starts_with("keylogger-graph-judge-") && graph.id.ends_with("-cool")
        });
        state.fixed_delay_timer_ms.clear();
        for def in &document.fixed_delay_timers {
            let Some(source_elapsed) = skin_timer_elapsed_ms(Some(def.source_timer), state) else {
                continue;
            };
            if source_elapsed >= def.delay_ms {
                state
                    .fixed_delay_timer_ms
                    .insert(def.id, source_elapsed.saturating_sub(def.delay_ms));
            }
        }
        for def in &document.dynamic_timers {
            let idx = def.id.saturating_sub(SKIN_DYNAMIC_TIMER_BASE) as usize;
            if idx >= SKIN_DYNAMIC_TIMER_COUNT {
                continue;
            }
            if eval_skin_draw_condition(&def.observe, state) {
                let start = self.starts[idx].get_or_insert(now_ms);
                state.dynamic_timer_ms[idx] = Some(now_ms.saturating_sub(*start));
            } else {
                self.starts[idx] = None;
                state.dynamic_timer_ms[idx] = None;
            }
        }
    }

    fn ensure_runtime_flags(&mut self, document: &SkinDocument) {
        if !self.runtime_flags_initialized {
            self.initialize_runtime_flags(document);
        }
    }

    fn advance_logical_inputs(
        &mut self,
        document: &SkinDocument,
        held: [bool; SKIN_BMZ_INPUT_COUNT],
        now_ms: i32,
    ) {
        if !self.logical_input_initialized {
            self.logical_input_initialized = true;
            self.logical_input_held = held;
            return;
        }
        let was_e1_e2_held = self.logical_input_held[0] || self.logical_input_held[1];
        let is_e1_e2_held = held[0] || held[1];
        if is_e1_e2_held && !was_e1_e2_held {
            self.e1_e2_press_started_at_ms = Some(now_ms);
            self.e1_e2_release_started_at_ms = None;
        } else if !is_e1_e2_held && was_e1_e2_held && self.e1_e2_press_started_at_ms.is_some() {
            self.e1_e2_press_started_at_ms = None;
            self.e1_e2_release_started_at_ms = Some(now_ms);
        }
        for (index, &is_held) in held.iter().enumerate() {
            if is_held && !self.logical_input_held[index] {
                self.logical_input_starts[index] = Some(now_ms);
                for event in document.runtime_events.iter().filter(|event| {
                    event.trigger_action.is_some_and(|action| action.index() == index)
                }) {
                    for flag_id in &event.toggle_flags {
                        let flag = self.runtime_flags.entry(*flag_id).or_insert(false);
                        *flag = !*flag;
                    }
                }
            }
        }
        self.logical_input_held = held;
    }

    fn initialize_runtime_flags(&mut self, document: &SkinDocument) {
        self.runtime_flags =
            document.runtime_flags.iter().map(|flag| (flag.id, flag.initial)).collect();
        self.runtime_flags_initialized = true;
    }

    pub fn ingest_skin_events(
        &mut self,
        document: Option<&SkinDocument>,
        events: &[SkinRuntimeEvent],
        key_mode: KeyMode,
        now_us: i64,
    ) {
        self.key_logger.ingest(
            events,
            key_mode,
            document.map_or(&[], |document| document.keylogger_lanes.as_slice()),
            now_us,
            keylogger_chattering_threshold_us(document),
        );
    }

    pub(crate) fn ingest_judge_lane_state(
        &mut self,
        judgements: &[crate::snapshot::DisplayJudgement],
        ghost_lanes: &crate::snapshot::LaneArray<bool>,
        key_mode: KeyMode,
        region_count: usize,
        now_us: i64,
    ) {
        self.judge_lane.ingest(judgements, ghost_lanes, key_mode, region_count, now_us);
        self.qwilight.ingest(judgements, now_us);
    }

    fn advance_keybeam(&mut self, state: &mut SkinDrawState) {
        for lane in 0..state.key_mode.pattern_len() {
            if keybeam_timer_changed(
                state.keyon_ms[lane],
                state.keyon_started_us[lane],
                self.keybeam_keyon_elapsed[lane],
                self.keybeam_keyon_starts[lane],
            ) {
                self.keybeam_suppressed[lane] = false;
                self.keybeam_fade_allowed[lane] = false;
            }
            if state.hold_ms[lane].is_some() && state.keyon_ms[lane].is_some() {
                self.keybeam_suppressed[lane] = true;
            }

            state.keybeam_hold_active[lane] =
                state.keyon_ms[lane].is_some() && !self.keybeam_suppressed[lane];
            if keybeam_timer_changed(
                state.keyoff_ms[lane],
                state.keyoff_started_us[lane],
                self.keybeam_keyoff_elapsed[lane],
                self.keybeam_keyoff_starts[lane],
            ) {
                self.keybeam_fade_allowed[lane] = !self.keybeam_suppressed[lane];
                self.keybeam_suppressed[lane] = false;
            }
            state.keybeam_fade_active[lane] =
                state.keyoff_ms[lane].is_some() && self.keybeam_fade_allowed[lane];
            self.keybeam_keyon_starts[lane] = state.keyon_started_us[lane];
            self.keybeam_keyoff_starts[lane] = state.keyoff_started_us[lane];
            self.keybeam_keyon_elapsed[lane] = state.keyon_ms[lane];
            self.keybeam_keyoff_elapsed[lane] = state.keyoff_ms[lane];
        }
    }
}

fn keybeam_timer_changed(
    elapsed: Option<i32>,
    started_us: Option<i64>,
    previous_elapsed: Option<i32>,
    previous_started_us: Option<i64>,
) -> bool {
    elapsed.is_some_and(|elapsed| {
        previous_elapsed.is_none()
            || match started_us {
                Some(started_us) => Some(started_us) != previous_started_us,
                // Standalone draw states may omit identities. An unchanged elapsed
                // value is a cached frame, not another input at the current scene time.
                None => previous_elapsed.is_some_and(|previous| elapsed < previous),
            }
    })
}

impl JudgeLaneRuntime {
    fn ingest(
        &mut self,
        judgements: &[crate::snapshot::DisplayJudgement],
        ghost_lanes: &crate::snapshot::LaneArray<bool>,
        key_mode: KeyMode,
        region_count: usize,
        now_us: i64,
    ) {
        let region_count = region_count.clamp(1, MAX_JUDGE_REGIONS);
        if self.last_now_us.is_some_and(|last| now_us < last)
            || self.region_count.is_some_and(|last| last != region_count)
        {
            *self = Self::default();
        }
        self.last_now_us = Some(now_us);
        self.region_count = Some(region_count);

        // recent_judgements は発生順なので、同時刻の同一チャンネルは後の判定を採用する。
        for judgement in judgements {
            let region = lane_judge_region(judgement.lane, key_mode, region_count);
            // A ghost stores only the judgement bucket. A real PGREAT hidden by
            // the display threshold still has a measured delta for refs 528..533.
            let timing_ms = (!ghost_lanes[judgement.lane.index()]).then_some(
                (judgement.delta_us / 1_000).clamp(i32::MIN as i64, i32::MAX as i64) as i32,
            );
            if self.region_started_us[region].is_none_or(|last| judgement.time.0 >= last) {
                self.region_started_us[region] = Some(judgement.time.0);
                self.region_judge_index[region] =
                    Some(judge_image_index_for_judge(judgement.judge));
                self.region_combo[region] = judgement.combo;
                self.region_timing_sign[region] = judgement.display_timing_sign();
                self.region_timing_ms[region] =
                    timing_ms.filter(|_| !judgement.timing_ms_suppressed);
            }
            let lane_kind = usize::from(!matches!(judgement.lane, Lane::Scratch | Lane::Scratch2));
            let slot = region * 2 + lane_kind;
            if self.started_us[slot].is_some_and(|last| judgement.time.0 < last) {
                continue;
            }
            self.started_us[slot] = Some(judgement.time.0);
            self.judge_index[slot] = Some(judge_image_index_for_judge(judgement.judge));
            self.timing_sign[slot] = judgement.display_timing_sign();
            self.timing_ms[slot] = timing_ms;
            self.timing_ms_suppressed[slot] = judgement.timing_ms_suppressed;
        }
    }

    fn write_state(&self, state: &mut SkinDrawState) {
        let Some(now_us) = self.last_now_us else {
            return;
        };
        state.judge_ms = self.region_started_us.map(|started| {
            started.map(|started| {
                (now_us.saturating_sub(started) / 1_000).clamp(i32::MIN as i64, i32::MAX as i64)
                    as i32
            })
        });
        state.judge_index = self.region_judge_index;
        state.judge_combo = self.region_combo;
        state.judge_timing_sign = self.region_timing_sign;
        state.judge_timing_ms = self.region_timing_ms;
        state.judge_lane_ms = self.started_us.map(|started| {
            started.map(|started| {
                (now_us.saturating_sub(started) / 1_000).clamp(i32::MIN as i64, i32::MAX as i64)
                    as i32
            })
        });
        state.judge_lane_index = self.judge_index;
        state.judge_lane_timing_sign = self.timing_sign;
        state.judge_lane_timing_ms = self.timing_ms;
        state.judge_lane_timing_ms_suppressed = self.timing_ms_suppressed;
    }
}

impl KeyLoggerRuntime {
    pub(in crate::skin) fn ingest(
        &mut self,
        events: &[SkinRuntimeEvent],
        key_mode: KeyMode,
        skin_lanes: &[SkinKeyloggerLaneDef],
        now_us: i64,
        chattering_threshold_us: i64,
    ) {
        if self.frame.now_us.is_some_and(|last| now_us < last) {
            *self = Self::default();
        }
        self.frame.now_us = Some(now_us);
        // GameSession は各 Input の直後へ、その入力で生じた Judgement を順序付きで
        // 格納する。この境界ごとに確定して event_index 相当を1回だけ集計する。
        let mut pending_press = None;
        for event in events {
            if self.last_sequence.is_some_and(|last| event.sequence <= last) {
                continue;
            }
            self.last_sequence = Some(event.sequence);
            match &event.kind {
                SkinRuntimeEventKind::Input(input) if input.kind == InputKind::Press => {
                    self.commit_pending_press(pending_press.take());
                    let Some(lane) = keylogger_column(input.lane, key_mode, skin_lanes) else {
                        continue;
                    };
                    let history = Arc::make_mut(&mut self.frame.events);
                    if self.last_press_us[lane].is_some_and(|last| {
                        let interval = input.time.0.saturating_sub(last);
                        interval >= 0 && interval < chattering_threshold_us
                    }) {
                        history.chattering_started_us[lane] = Some(input.time.0);
                    }
                    self.last_press_us[lane] = Some(input.time.0);
                    self.press_history_us.push_back(input.time.0);
                    let slot = self.next_event_slot[lane];
                    history.event_started_us[lane][slot] = Some(input.time.0);
                    history.event_judge[lane][slot] = 0;
                    history.event_fast_slow[lane][slot] = 0;
                    self.next_event_slot[lane] = (slot + 1) % 16;
                    pending_press = Some(PendingKeyLoggerPress {
                        lane,
                        input_lane: input.lane,
                        time_us: input.time.0,
                        slot,
                        classification: None,
                    });
                }
                SkinRuntimeEventKind::Judgement(judgement) => {
                    let Some(pending) = pending_press.as_mut() else {
                        continue;
                    };
                    if pending.input_lane != judgement.lane || pending.time_us != judgement.time.0 {
                        continue;
                    }
                    if !judgement.affects_score {
                        // Traditional LN の押下開始は beatoraja の event_index=8 に相当し、
                        // キーロガーの判定数には含めない。
                        pending.classification = None;
                    } else if judgement.judge != Judge::Poor {
                        // 同一押下で複数判定が発生した場合は、Gameplay が最後に出す
                        // 主判定で上書きし、1押下を1回だけ集計する。
                        pending.classification =
                            Some(keylogger_classification(judgement.judge, judgement.side));
                    }
                }
                SkinRuntimeEventKind::Input(_) => {
                    self.commit_pending_press(pending_press.take());
                }
            }
        }
        self.commit_pending_press(pending_press);

        let keep_from = now_us.saturating_sub(KEYLOGGER_NPS_UPDATE_INTERVAL_US);
        while self.press_history_us.front().is_some_and(|time| *time < keep_from) {
            self.press_history_us.pop_front();
        }
        match self.last_nps_update_us {
            None => self.last_nps_update_us = Some(now_us),
            Some(last) if now_us.saturating_sub(last) >= KEYLOGGER_NPS_UPDATE_INTERVAL_US => {
                self.cached_nps = self.press_history_us.len().min(999) as u32;
                self.last_nps_update_us = Some(now_us);
            }
            Some(_) => {}
        }
    }

    pub(in crate::skin) fn write_state(&self, state: &mut SkinDrawState) {
        state.keylogger_nps = self.cached_nps;
        state.keylogger = self.frame.clone();
    }

    fn commit_pending_press(&mut self, pending: Option<PendingKeyLoggerPress>) {
        let Some(pending) = pending else {
            return;
        };
        let Some(classification) = pending.classification else {
            return;
        };
        let history = Arc::make_mut(&mut self.frame.events);
        history.judge_counts[pending.lane][classification.judge] =
            history.judge_counts[pending.lane][classification.judge].saturating_add(1);
        if let Some(side) = classification.side {
            history.fast_slow_counts[pending.lane][side] =
                history.fast_slow_counts[pending.lane][side].saturating_add(1);
        }
        history.event_judge[pending.lane][pending.slot] = (classification.judge + 1) as u8;
        history.event_fast_slow[pending.lane][pending.slot] =
            classification.side.map_or(0, |side| (side + 1) as u8);
    }
}

fn keylogger_classification(judge: Judge, side: TimingSide) -> KeyLoggerClassification {
    let judge = match judge {
        Judge::PGreat => 0,
        Judge::Great => 1,
        Judge::Good => 2,
        Judge::Bad | Judge::Poor | Judge::EmptyPoor => 3,
    };
    let side = match judge {
        0 => Some(0),
        _ => Some(match side {
            TimingSide::Fast => 1,
            TimingSide::Slow => 2,
        }),
    };
    KeyLoggerClassification { judge, side }
}

pub(in crate::skin) fn keylogger_chattering_threshold_us(document: Option<&SkinDocument>) -> i64 {
    let threshold_ms = document
        .and_then(|document| {
            let property = document
                .property
                .iter()
                .find(|property| property.category == "key_logger_threshold")?;
            let selected = document
                .user_selected_options
                .as_deref()
                .and_then(|options| property.item.iter().find(|item| options.contains(&item.op)))
                .or_else(|| property.item.iter().find(|item| item.name == property.def))
                .or_else(|| property.item.first())?;
            selected.name.strip_suffix("ms").and_then(|value| value.parse::<i64>().ok()).or_else(
                || {
                    (11640..=11649)
                        .contains(&selected.op)
                        .then_some(i64::from(selected.op - 11639) * 10)
                },
            )
        })
        .unwrap_or(KEYLOGGER_CHATTERING_DEFAULT_THRESHOLD_MS);
    threshold_ms.saturating_mul(1_000)
}

#[derive(Clone, Copy)]
pub(in crate::skin) struct SkinRuntimeGraphs<'a> {
    pub(in crate::skin) play_judge_graph_density: &'a [u8],
    pub(in crate::skin) play_bpm_graph_segments: &'a [crate::chart_graph::BpmGraphSegment],
    pub(in crate::skin) result_gauge_graph_points: &'a [crate::snapshot::ResultGaugeGraphPoint],
    pub(in crate::skin) result_timing_points: &'a [crate::snapshot::ResultTimingPoint],
    pub(in crate::skin) result_judge_graph_buckets: &'a [crate::snapshot::ResultJudgeGraphBucket],
    pub(in crate::skin) result_note_graph_buckets: &'a [crate::snapshot::ResultNoteGraphBucket],
    pub(in crate::skin) result_early_late_graph_buckets:
        &'a [crate::snapshot::ResultEarlyLateGraphBucket],
    pub(in crate::skin) result_timing_distribution: &'a crate::snapshot::ResultTimingDistribution,
    /// Set while playing, where the buckets replace the Result ones.
    pub(in crate::skin) play_note_graphs: Option<&'a crate::snapshot::PlayNoteGraphs>,
}

impl<'a> SkinRuntimeGraphs<'a> {
    pub(in crate::skin) fn from_document(document: &'a SkinDocument) -> Self {
        Self {
            play_judge_graph_density: &document.play_judge_graph_density,
            play_bpm_graph_segments: &document.play_bpm_graph_segments,
            result_gauge_graph_points: &document.result_gauge_graph_points,
            result_timing_points: &document.result_timing_points,
            result_judge_graph_buckets: &document.result_judge_graph_buckets,
            result_note_graph_buckets: &document.result_note_graph_buckets,
            result_early_late_graph_buckets: &document.result_early_late_graph_buckets,
            result_timing_distribution: &document.result_timing_distribution,
            play_note_graphs: None,
        }
    }

    pub(in crate::skin) fn from_document_with_play_graphs(
        document: &'a SkinDocument,
        play_judge_graph_density: &'a [u8],
        play_bpm_graph_segments: &'a [crate::chart_graph::BpmGraphSegment],
        play_note_graphs: &'a crate::snapshot::PlayNoteGraphs,
    ) -> Self {
        Self {
            play_judge_graph_density,
            play_bpm_graph_segments,
            result_gauge_graph_points: &document.result_gauge_graph_points,
            result_timing_points: &document.result_timing_points,
            result_judge_graph_buckets: &play_note_graphs.judge,
            result_note_graph_buckets: &play_note_graphs.notes,
            result_early_late_graph_buckets: &play_note_graphs.early_late,
            result_timing_distribution: &document.result_timing_distribution,
            play_note_graphs: Some(play_note_graphs),
        }
    }

    pub(in crate::skin) fn from_result_graph(
        graph: &'a crate::snapshot::ResultGraphSnapshot,
    ) -> Self {
        Self {
            play_judge_graph_density: &graph.judge_graph_density,
            play_bpm_graph_segments: &graph.bpm_graph_segments,
            result_gauge_graph_points: &graph.gauge_points,
            result_timing_points: &graph.timing_points,
            result_judge_graph_buckets: &graph.judge_graph_buckets,
            result_note_graph_buckets: &graph.note_graph_buckets,
            result_early_late_graph_buckets: &graph.early_late_graph_buckets,
            result_timing_distribution: &graph.timing_distribution,
            play_note_graphs: None,
        }
    }
}

pub(in crate::skin) struct DestinationResolveContext<'a, 'text> {
    pub(in crate::skin) cursor_items: &'a mut Vec<SkinRenderItem>,
    pub(in crate::skin) objects: Option<&'a DestinationObjectIndices>,
    pub(in crate::skin) images: &'a SkinImageLookup<'a>,
    pub(in crate::skin) values: &'a SkinValueLookup<'a>,
    pub(in crate::skin) enabled_options: &'a [i32],
    pub(in crate::skin) state: &'a SkinDrawState,
    pub(in crate::skin) text_state: &'a SkinTextState<'text>,
    pub(in crate::skin) sources: &'a HashMap<String, SkinDocumentTexture>,
    pub(in crate::skin) runtime_graphs: SkinRuntimeGraphs<'a>,
    pub(in crate::skin) cache: Option<&'a mut ResultRenderCache>,
    /// Select has its own frame cache; other scenes use `cache.numbers`.
    pub(in crate::skin) number_cache: Option<&'a mut NumberRenderCache>,
    /// Lua IntegerProperty already evaluated before this destination's draw.
    pub(in crate::skin) prepared_number: Option<i64>,
}

/// beatoraja `PlaySkin.judgeregion` 上限 (TIMER_JUDGE_1P/2P/3P = 46/47/247)。
pub const MAX_JUDGE_REGIONS: usize = 3;
pub(in crate::skin) const LUA_DRAW_CALLBACK_PREFIX: &str = "bmz:lua_draw_callback:";
pub(in crate::skin) const LUA_VALUE_CALLBACK_PREFIX: &str = "bmz:lua_value_callback:";
