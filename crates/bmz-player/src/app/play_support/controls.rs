pub(in crate::app) fn cycle_bga_option_with_direction(
    current: BgaModeConfig,
    direction: i32,
) -> BgaModeConfig {
    const VALUES: [BgaModeConfig; 3] = [BgaModeConfig::On, BgaModeConfig::Auto, BgaModeConfig::Off];
    cycle_enum(VALUES, current, direction)
}

pub(in crate::app) fn cycle_bga_expand_with_direction(
    current: BgaExpandConfig,
    direction: i32,
) -> BgaExpandConfig {
    const VALUES: [BgaExpandConfig; 3] =
        [BgaExpandConfig::KeepAspect, BgaExpandConfig::Full, BgaExpandConfig::Off];
    cycle_enum(VALUES, current, direction)
}

pub(in crate::app) fn select_option_panel_for_holds(start_held: bool, select_held: bool) -> u8 {
    match (start_held, select_held) {
        (true, true) => 3,
        (true, false) => 1,
        (false, true) => 2,
        (false, false) => 0,
    }
}

pub(in crate::app) fn select_option_panel_sound_for_transition(
    current_panel: u8,
    next_panel: u8,
) -> Option<crate::system_sound::SoundType> {
    use crate::system_sound::SoundType;

    match (current_panel == 0, next_panel == 0) {
        (true, false) => Some(SoundType::OptionOpen),
        (false, true) => Some(SoundType::OptionClose),
        _ => None,
    }
}

pub(in crate::app) fn select_option_panel_sound_for_scene_transition(
    scene_kind: AppSceneKind,
    current_panel: u8,
    next_panel: u8,
) -> Option<crate::system_sound::SoundType> {
    if scene_kind == AppSceneKind::Select {
        select_option_panel_sound_for_transition(current_panel, next_panel)
    } else {
        None
    }
}

pub(in crate::app) fn transition_select_option_panel(
    current_panel: &mut u8,
    on_started_at: &mut Instant,
    off_started_at: &mut [Option<Instant>; 7],
    exit_hold_started_at: &mut Option<Instant>,
    next_panel: u8,
    now: Instant,
) -> bool {
    if *current_panel == next_panel {
        return false;
    }
    *exit_hold_started_at = None;
    if let Some(off) =
        current_panel.checked_sub(1).and_then(|i| off_started_at.get_mut(usize::from(i)))
    {
        *off = Some(now);
    }
    if let Some(off) =
        next_panel.checked_sub(1).and_then(|i| off_started_at.get_mut(usize::from(i)))
    {
        *off = None;
    }
    *current_panel = next_panel;
    *on_started_at = now;
    true
}

#[cfg(test)]
pub(in crate::app) fn select_exit_hold_due(
    started_at: &mut Option<Instant>,
    allowed: bool,
    now: Instant,
) -> bool {
    select_exit_hold_due_after(started_at, allowed, now, SELECT_EXIT_HOLD_DURATION)
}

pub(in crate::app) fn select_exit_hold_due_after(
    started_at: &mut Option<Instant>,
    allowed: bool,
    now: Instant,
    duration: Duration,
) -> bool {
    if !allowed {
        *started_at = None;
    }
    started_at.is_some_and(|started| now.saturating_duration_since(started) >= duration)
}

/// 選曲画面で ESC を押したときの動作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SelectEscapePress {
    /// 設定フォルダ内の値・キー割当の編集を取り消す。
    CancelEdit,
    /// LR2 / beatoraja と同じくフォルダを1階層閉じる。
    ExitFolder,
    /// ルートでだけ、長押しによるアプリ終了の計測を始める。
    ArmExitHold,
}

/// ESC の優先順位: 編集の取消 → フォルダを閉じる → ルートで長押し終了。
/// BMZ メニューを閉じる操作はこれより前に window event 側で処理する。
pub(in crate::app) fn select_escape_press(editing: bool, folder_depth: usize) -> SelectEscapePress {
    if editing {
        SelectEscapePress::CancelEdit
    } else if folder_depth > 0 {
        SelectEscapePress::ExitFolder
    } else {
        SelectEscapePress::ArmExitHold
    }
}

pub(in crate::app) fn update_select_exit_hold(
    started_at: &mut Option<Instant>,
    state: ElementState,
    repeat: bool,
    now: Instant,
) {
    match state {
        ElementState::Released => *started_at = None,
        ElementState::Pressed if !repeat => {
            started_at.get_or_insert(now);
        }
        _ => {}
    }
}

/// 押下中の入力元をそれぞれ解決した結果から、E1〜E4 の保持状態を集計する。
/// 片側の E1 を離しても、他の入力元の E1 が押されていれば保持を続ける。
pub(in crate::app) fn select_hold_state_from_resolved(
    pressed: impl IntoIterator<Item = ResolvedControl>,
) -> (bool, bool, HashSet<InputActionConfig>) {
    let mut start_held = false;
    let mut select_held = false;
    let mut e_action_holds = HashSet::new();
    for control in pressed {
        start_held |= control.is_start();
        select_held |= control.is_e2();
        if let Some(action) = control.e_action() {
            e_action_holds.insert(action);
        }
    }
    (start_held, select_held, e_action_holds)
}

/// 長押し移動を始めた入力元が押されていなければ true。
pub(in crate::app) fn select_hold_control_released(
    hold_control: Option<&InputSource>,
    input: &AppInputRuntime,
) -> bool {
    hold_control.is_some_and(|source| !input.source_held(source.device, &source.control))
}

pub(in crate::app) fn skin_logical_input_snapshot_from_resolved(
    pressed: impl IntoIterator<Item = (ResolvedControl, ResolvedControl)>,
    keyboard: bmz_skin::LuaKeyboardState,
) -> SkinLogicalInputSnapshot {
    let mut held = [false; bmz_render::skin::SKIN_BMZ_INPUT_COUNT];
    let mut lua_input = bmz_skin::SkinLuaInput::default();
    for (scene, assigned) in pressed {
        assigned.add_held_lua_input(&mut lua_input);
        if let Some(index) = scene.e_action().and_then(crate::app::input_resolve::e_action_index) {
            held[index] = true;
        }
        match scene.standard() {
            Some(StandardKey::ArrowLeft) => held[4] = true,
            Some(StandardKey::ArrowRight) => held[5] = true,
            Some(StandardKey::ArrowUp) => held[6] = true,
            Some(StandardKey::ArrowDown) => held[7] = true,
            _ => {}
        }
    }
    SkinLogicalInputSnapshot { held, keyboard, lua_input, ..Default::default() }
}

pub(in crate::app) fn apply_skin_logical_input_to_scene(
    scene: &mut AppSceneSnapshot,
    skin_input: SkinLogicalInputSnapshot,
) {
    match scene {
        AppSceneSnapshot::Select(snapshot) => snapshot.skin_input = skin_input,
        AppSceneSnapshot::Decide(snapshot) => snapshot.skin_input = skin_input,
        AppSceneSnapshot::Play(snapshot) => {
            // プレイ画面ではE4をE1と同じ操作として扱い、E1連動のHSパネル等にも反映する。
            let mut skin_input = skin_input;
            skin_input.held[0] |= skin_input.held[3];
            snapshot.skin_input = skin_input;
        }
        AppSceneSnapshot::Result(snapshot) => snapshot.skin_input = skin_input,
    }
}

pub(in crate::app) fn play_control_hold_state_from_pressed_inputs(
    pressed_inputs: &HashSet<(DeviceId, PhysicalControl)>,
    input: &PlayOptionInput,
) -> (bool, bool, bool) {
    let action_held = |action| {
        pressed_inputs.iter().any(|(device, control)| {
            !input.resolves_lane(*device, control) && input.is_action(*device, control, action)
        })
    };
    let e1_held = action_held(InputActionConfig::E1);
    let e2_held = action_held(InputActionConfig::E2);
    let e3_held = action_held(InputActionConfig::E3);
    (e1_held, e2_held, e3_held)
}

/// E1扱いの入力の押下・解放後に、E1をholdしているかを返す。E1扱いでなければ `None`。
/// E1とE4のように同じ扱いの入力が複数あるため、片方を離しても他方の押下を維持する。
pub(in crate::app) fn play_e1_held_after_input(
    pressed_inputs: &HashSet<(DeviceId, PhysicalControl)>,
    input: &PlayOptionInput,
    device: DeviceId,
    control: &PhysicalControl,
    pressed: bool,
) -> Option<bool> {
    let is_e1 = |device: DeviceId, control: &PhysicalControl| {
        !input.resolves_lane(device, control)
            && input.is_action(device, control, InputActionConfig::E1)
    };
    if !is_e1(device, control) {
        return None;
    }
    Some(
        pressed
            || pressed_inputs.iter().any(|(held_device, held_control)| {
                (*held_device != device || held_control != control)
                    && is_e1(*held_device, held_control)
            }),
    )
}

pub(in crate::app) fn session_uses_playback_rate_keys(
    session: &crate::gameplay_runtime::PlaySessionObservation,
) -> bool {
    session.autoplay.as_ref().is_some_and(|auto| auto.is_full()) || session.replay_player.is_some()
}

#[cfg(test)]
pub(in crate::app) fn autoplay_replay_playback_rate_from_pressed_inputs(
    pressed_inputs: &HashSet<(DeviceId, PhysicalControl)>,
    play_input: Option<&PlayOptionInput>,
) -> u16 {
    effective_autoplay_replay_playback_rate(pressed_inputs, play_input, 100)
}

pub(in crate::app) fn effective_autoplay_replay_playback_rate(
    pressed_inputs: &HashSet<(DeviceId, PhysicalControl)>,
    play_input: Option<&PlayOptionInput>,
    base_rate: u16,
) -> u16 {
    let factor = held_autoplay_replay_playback_rate(pressed_inputs, play_input).unwrap_or(100);
    let rate = (u32::from(base_rate) * u32::from(factor) + 50) / 100;
    bmz_audio::clock::clamp_playback_rate_percent(u16::try_from(rate).unwrap_or(u16::MAX))
}

/// Factor of the held speed key, or `None` to return to the session's own rate.
fn held_autoplay_replay_playback_rate(
    pressed_inputs: &HashSet<(DeviceId, PhysicalControl)>,
    play_input: Option<&PlayOptionInput>,
) -> Option<u16> {
    const SPEED_KEYS: [(&str, u16); 8] = [
        ("1", 25),
        ("Numpad1", 25),
        ("2", 50),
        ("Numpad2", 50),
        ("3", 200),
        ("Numpad3", 200),
        ("4", 300),
        ("Numpad4", 300),
    ];
    SPEED_KEYS.into_iter().find_map(|(control, rate)| {
        let control = PhysicalControl::KeyboardKey(control.to_string());
        (pressed_inputs.contains(&(W_KEYBOARD_DEVICE_ID, control.clone()))
            && !play_input.is_some_and(|input| play_input_claims_control(input, &control)))
        .then_some(rate)
    })
}

fn play_input_claims_control(input: &PlayOptionInput, control: &PhysicalControl) -> bool {
    input.resolves_lane(W_KEYBOARD_DEVICE_ID, control)
        || [
            InputActionConfig::E1,
            InputActionConfig::E2,
            InputActionConfig::E3,
            InputActionConfig::E4,
        ]
        .into_iter()
        .any(|action| input.is_action(W_KEYBOARD_DEVICE_ID, control, action))
}

pub(in crate::app) fn is_unassigned_autoplay_replay_playback_rate_key(
    physical_key: PhysicalKey,
    play_input: Option<&PlayOptionInput>,
) -> bool {
    if !is_autoplay_replay_playback_rate_key(physical_key) {
        return false;
    }
    let Some(control) = physical_key_name(physical_key).map(PhysicalControl::KeyboardKey) else {
        return false;
    };
    !play_input.is_some_and(|input| play_input_claims_control(input, &control))
}

pub(in crate::app) fn is_autoplay_replay_playback_rate_key(physical_key: PhysicalKey) -> bool {
    matches!(
        physical_key,
        PhysicalKey::Code(
            KeyCode::Digit1
                | KeyCode::Digit2
                | KeyCode::Digit3
                | KeyCode::Digit4
                | KeyCode::Numpad1
                | KeyCode::Numpad2
                | KeyCode::Numpad3
                | KeyCode::Numpad4
        )
    )
}

pub(in crate::app) fn play_ready_blocked_by_control_holds(e1_held: bool, e2_held: bool) -> bool {
    e1_held || e2_held
}

pub(in crate::app) fn play_ready_blocked_by_recent_control_hold(
    last_control_hold_at: Option<Instant>,
    now: Instant,
) -> bool {
    last_control_hold_at.is_some_and(|last_control_hold_at| {
        now.saturating_duration_since(last_control_hold_at) <= Duration::from_secs(1)
    })
}

pub(in crate::app) fn should_route_quick_retry_input(
    pressed: bool,
    repeat: bool,
    play_ending_active: bool,
) -> bool {
    pressed && !repeat && play_ending_active
}

pub(in crate::app) fn play_exit_should_leave_practice(
    practice_phase: Option<PracticePhase>,
) -> bool {
    practice_phase == Some(PracticePhase::Config)
}

pub(in crate::app) const fn play_exit_chord_pressed(e2_held: bool, e3_held: bool) -> bool {
    e2_held && e3_held
}

/// What a fresh E3 press does before READY starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum PreStartRearrangeAction {
    /// The press has no pre-start meaning.
    Ignore,
    /// Re-read the chart with a new arrangement right now (the session is installed).
    RetryNow,
    /// The chart is still loading; remember one request and apply it on install.
    Defer,
}

/// Facts about the play scene that decide whether a pre-start E3 press can rearrange.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct PreStartRearrangeScene {
    /// The opt-in profile setting `play.pre_start_e3_quick_retry`. Off leaves E3 alone.
    pub(in crate::app) e3_shortcut_enabled: bool,
    /// Single normal play: no course, practice, Autoplay / Replay or Viewer.
    pub(in crate::app) eligible: bool,
    pub(in crate::app) ready_started: bool,
    pub(in crate::app) play_ending: bool,
    pub(in crate::app) active_play: bool,
    pub(in crate::app) pending_play_start: bool,
}

/// A fresh E3 press (not a repeat) before READY re-reads the chart with a new arrangement.
/// E2+E3 stays the abort chord, so it never rearranges.
pub(in crate::app) const fn pre_start_rearrange_action(
    e3_pressed_edge: bool,
    e2_held: bool,
    scene: PreStartRearrangeScene,
) -> PreStartRearrangeAction {
    if !e3_pressed_edge
        || e2_held
        || !scene.e3_shortcut_enabled
        || !scene.eligible
        || scene.ready_started
        || scene.play_ending
        || !scene.pending_play_start
    {
        return PreStartRearrangeAction::Ignore;
    }
    if scene.active_play {
        PreStartRearrangeAction::RetryNow
    } else {
        PreStartRearrangeAction::Defer
    }
}

/// Whether a request recorded during loading still applies once the session is installed.
pub(in crate::app) const fn pre_start_rearrange_request_due(
    requested: bool,
    scene: PreStartRearrangeScene,
) -> bool {
    requested
        && scene.e3_shortcut_enabled
        && scene.eligible
        && scene.active_play
        && scene.pending_play_start
        && !scene.ready_started
        && !scene.play_ending
}

/// Facts about the play ending that decide whether the quick-retry controls are accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct QuickRetryEndingFacts {
    pub(in crate::app) failed: bool,
    /// The ending is the exit fade of an abort made before the chart started.
    pub(in crate::app) pre_start_abort: bool,
    pub(in crate::app) course: bool,
    pub(in crate::app) practice: bool,
    /// Autoplay / Replay as the primary session mode.
    pub(in crate::app) autoplay: bool,
    pub(in crate::app) viewer: bool,
    pub(in crate::app) autoplay_folder: bool,
    /// The failed or aborted attempt was a replay playback.
    pub(in crate::app) replay: bool,
}

/// Which ending a quick retry starts from. It decides whether the attempt counts as played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum QuickRetryEnding {
    /// FAILED animation: an attempt was played, so helper / OBS are told it ended.
    Failed,
    /// Abort during loading or READY: nothing was played, so helper / OBS stay silent.
    PreStartAbort,
}

/// Accepts quick retry during the FAILED animation, or the exit fade of a pre-start abort
/// in single normal play. Course (including a retired course), practice, Autoplay, replay
/// playback, Viewer and folder Autoplay are excluded.
pub(in crate::app) const fn quick_retry_ending(
    facts: QuickRetryEndingFacts,
) -> Option<QuickRetryEnding> {
    if facts.course || facts.practice || facts.autoplay || facts.replay {
        return None;
    }
    if facts.failed {
        return Some(QuickRetryEnding::Failed);
    }
    if facts.pre_start_abort && !facts.viewer && !facts.autoplay_folder {
        return Some(QuickRetryEnding::PreStartAbort);
    }
    None
}

/// Where a quick retry starts from. It decides which helper / OBS notices are sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum QuickRetryOrigin {
    /// Retry after a played (FAILED) attempt.
    Played,
    /// Retry from the exit fade of an abort before the chart started.
    PreStartAbort,
    /// E3 re-roll before READY; nothing was aborted.
    PreStartRearrange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct QuickRetryNotices {
    pub(in crate::app) helper_play_end: bool,
    pub(in crate::app) obs_retry: bool,
}

/// Helper play-end suppression and the OBS lifecycle are separate: a pre-start abort played
/// nothing, but it already sent PLAY_ENDED, so OBS must be moved on to start recording again.
pub(in crate::app) const fn quick_retry_notices(origin: QuickRetryOrigin) -> QuickRetryNotices {
    match origin {
        QuickRetryOrigin::Played => QuickRetryNotices { helper_play_end: true, obs_retry: true },
        QuickRetryOrigin::PreStartAbort => {
            QuickRetryNotices { helper_play_end: false, obs_retry: true }
        }
        QuickRetryOrigin::PreStartRearrange => {
            QuickRetryNotices { helper_play_end: false, obs_retry: false }
        }
    }
}

/// The arrangement a retry reproduces: the running session wins over the one saved at abort.
pub(in crate::app) const fn retry_arrange_source<'a>(
    active: Option<&'a AppliedArrange>,
    saved: Option<&'a AppliedArrange>,
) -> Option<&'a AppliedArrange> {
    match active {
        Some(active) => Some(active),
        None => saved,
    }
}

/// SameArrange reproduces the arrangement; DifferentArrange keeps the settings and re-rolls the pattern.
pub(in crate::app) fn apply_retry_arrange(
    options: &mut PlayStartOptions,
    applied: &AppliedArrange,
    mode: ResultRetryMode,
) {
    if mode == ResultRetryMode::SameArrange {
        apply_same_arrange_retry(options, applied);
        return;
    }
    copy_requested_conversion(options, applied);
    options.beatoraja_replay_layout = applied.beatoraja_replay_layout;
    options.score_save_disabled |= applied.score_persistence_disabled();
    options.arrange = applied.arrange;
    if applied.arranges_second_side() {
        options.arrange_2p = applied.arrange_2p;
    }
    copy_requested_double_option(options, applied);
    options.arrange_pattern = None;
}

/// SameArrange: the arrangement of the play, prepared with the key options it asked for.
pub(in crate::app) fn apply_same_arrange_retry(
    options: &mut PlayStartOptions,
    applied: &AppliedArrange,
) {
    apply_arrange_override(options, applied);
    copy_requested_conversion(options, applied);
    copy_requested_double_option(options, applied);
}

/// Keep the original session if switching to practice or battle would make the
/// recorded OpenLR2 placement impossible to reproduce on a manual retry.
pub(in crate::app) fn keep_session_of_openlr2_placement(
    options: &mut PlayStartOptions,
    applied: &AppliedArrange,
    played: SessionMode,
) {
    use crate::screens::play_session::SRandomScheme::OpenLr2V1;
    let placed =
        applied.s_random_scheme == OpenLr2V1 || applied.s_random_scheme_2p == Some(OpenLr2V1);
    let blocked = options.session_mode.is_practice()
        || (options.session_mode.is_battle() && options.battle_target.is_none());
    if placed && blocked {
        options.session_mode = played;
        options.autoplay = played.primary_autoplay();
    }
}

/// The key options the play asked for. An imported beatoraja layout is played as it was applied.
fn requested_keys(
    applied: &AppliedArrange,
) -> Option<crate::screens::play_session::RequestedKeyOptions> {
    applied.requested_keys.filter(|_| applied.beatoraja_replay_layout.is_none())
}

fn copy_requested_conversion(options: &mut PlayStartOptions, applied: &AppliedArrange) {
    if let Some(requested) = requested_keys(applied) {
        options.key_mode_conversion = requested.key_mode_conversion;
        options.seven_to_nine_pattern = requested.seven_to_nine_pattern;
        options.seven_to_nine_type = requested.seven_to_nine_type;
        options.seven_to_nine_rule_mode = requested.seven_to_nine_rule_mode;
    } else {
        options.key_mode_conversion = applied.key_mode_conversion;
        options.seven_to_nine_pattern = applied.seven_to_nine_pattern;
        options.seven_to_nine_type = applied.seven_to_nine_type;
        options.seven_to_nine_rule_mode = applied.seven_to_nine_rule_mode;
    }
}

fn copy_requested_double_option(options: &mut PlayStartOptions, applied: &AppliedArrange) {
    options.double_option =
        requested_keys(applied).map_or(applied.double_option, |requested| requested.double_option);
}

/// Keep the layout bound to the chart that produced the result, even on a cache miss.
pub(in crate::app) fn apply_result_retry_same_arrange(
    options: &mut PlayStartOptions,
    finished: &FinishedPlaySession,
    played: SessionMode,
) {
    options.retry_chart_sha256 = Some(finished.result.chart_sha256);
    apply_same_arrange_retry(options, &finished.applied_arrange);
    keep_session_of_openlr2_placement(options, &finished.applied_arrange, played);
}

/// DifferentArrange from the result screen: the options of the selection, with the 1P option and
/// the conversion of the finished play.
pub(in crate::app) fn apply_result_retry_different_arrange(
    options: &mut PlayStartOptions,
    applied: &AppliedArrange,
) {
    if applied.beatoraja_replay_layout.is_some() {
        apply_retry_arrange(options, applied, ResultRetryMode::DifferentArrange);
        return;
    }
    copy_requested_conversion(options, applied);
    options.score_save_disabled |= applied.score_persistence_disabled();
    options.arrange = applied.arrange;
    options.arrange_pattern = None;
}

pub(in crate::app) fn should_begin_play_fadeout_after_final_notes(
    input: &ResolvedInput,
    ready_started: bool,
    play_ending_active: bool,
    play_state: bmz_gameplay::session::PlayState,
    final_notes_processed: bool,
) -> bool {
    ready_started
        && !play_ending_active
        && play_state == bmz_gameplay::session::PlayState::Playing
        && final_notes_processed
        && play_fadeout_after_final_notes_control(input)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum FinalNotesControlAction {
    ReturnToPractice,
    BeginResultFadeout,
}

pub(in crate::app) fn final_notes_control_action(
    should_begin: bool,
    practice_playing: bool,
) -> Option<FinalNotesControlAction> {
    should_begin.then_some(if practice_playing {
        FinalNotesControlAction::ReturnToPractice
    } else {
        FinalNotesControlAction::BeginResultFadeout
    })
}

#[cfg(test)]
pub(in crate::app) fn should_play_retire_sound_for_failed_transition(
    previous: bmz_gameplay::session::PlayState,
    current: bmz_gameplay::session::PlayState,
) -> bool {
    previous == bmz_gameplay::session::PlayState::Playing
        && current == bmz_gameplay::session::PlayState::Failed
}

pub(in crate::app) fn play_fadeout_after_final_notes_control(input: &ResolvedInput) -> bool {
    let control = input.play().unwrap_or(input.scene());
    control.is_play_start() || control.is_e2() || control.standard() == Some(StandardKey::Escape)
}

pub(in crate::app) fn should_toggle_select_gauge_auto_shift(
    control: &ResolvedControl,
    start_held: bool,
    select_held: bool,
) -> bool {
    start_held && (select_held || control.is_e2()) && control.is_ui_key(2)
}

pub(in crate::app) fn should_toggle_select_judge_auto_adjust(
    control: &ResolvedControl,
    start_held: bool,
    select_held: bool,
) -> bool {
    start_held && (select_held || control.is_e2()) && control.is_ui_key(3)
}
use super::*;
