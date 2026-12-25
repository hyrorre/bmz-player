#[cfg(test)]
pub(in crate::app) fn hispeed_action(
    physical_key: PhysicalKey,
    state: ElementState,
    repeat: bool,
) -> Option<HispeedChange> {
    match keyboard_lane_action(
        &ControlInputEvent::keyboard_parts(physical_key, state, repeat),
        &crate::config::play_input::default_profile_input(),
    ) {
        Some(PlayLaneAction::Hispeed(change)) => Some(change),
        _ => None,
    }
}

/// プレイ中の E1 / E2 + 鍵盤・スクラッチ操作。現在のプレイセッションの設定対象モードで
/// 解決したレーンだけを使い、選曲側の設定へは戻らない。
pub(in crate::app) fn play_option_control_for_input(
    input: &ResolvedInput,
    e1_held: bool,
    e2_held: bool,
    play_input: Option<&PlayOptionInput>,
    profile_input: &ProfileInputConfig,
) -> Option<PlayOptionControl> {
    let play_input = play_input?;
    let control = input.play()?;
    let resolved = control.lane();
    if resolved.is_none() && ((e1_held && control.is_e2()) || (e2_held && control.is_play_start()))
    {
        return Some(PlayOptionControl::ToggleHispeedMode);
    }
    if e1_held == e2_held {
        return None;
    }

    let resolved = resolved?;
    if play_input.key_mode == InputKeyMode::K9 {
        let direction = match resolved.lane {
            Lane::Key8 => Some(1),
            Lane::Key9 => Some(-1),
            _ => None,
        };
        if let Some(direction) = direction {
            return Some(PlayOptionControl::LaneCoverKey(
                direction * lane_cover_press_step_units(profile_input, e2_held),
            ));
        }
    }
    if let Some(direction) = crate::config::play_input::hispeed_direction_for_lane(
        profile_input,
        play_input.key_mode.raw(),
        resolved.lane,
    ) {
        if e1_held {
            return Some(PlayOptionControl::Hispeed(match direction {
                HispeedDirectionConfig::Down => HispeedChange::Down,
                HispeedDirectionConfig::Up => HispeedChange::Up,
            }));
        }
        // beatoraja 0.8.9 は E1 と同じ向き、0.8.7 以前は逆向き。設定で後者を選べる。
        let lowers =
            (direction == HispeedDirectionConfig::Down) != profile_input.invert_e2_key_green_number;
        return Some(PlayOptionControl::GreenNumber(if lowers {
            GreenNumberChange::Down
        } else {
            GreenNumberChange::Up
        }));
    }

    // WHEEL-UP は減少方向。スクラッチとしての判定やレーン配置とは独立。
    let direction = match resolved.lane {
        Lane::WheelUp | Lane::WheelUp2 => ScratchDirection::Down,
        Lane::WheelDown | Lane::WheelDown2 => ScratchDirection::Up,
        _ => resolved.scratch?,
    };
    match (e1_held, direction) {
        (true, ScratchDirection::Up) => Some(PlayOptionControl::LaneCover(LaneCoverChange::Up)),
        (true, ScratchDirection::Down) => Some(PlayOptionControl::LaneCover(LaneCoverChange::Down)),
        (false, ScratchDirection::Up) => {
            Some(PlayOptionControl::GreenNumber(GreenNumberChange::Up))
        }
        (false, ScratchDirection::Down) => {
            Some(PlayOptionControl::GreenNumber(GreenNumberChange::Down))
        }
    }
}

/// Practice 設定 egui がゲーム入力を占有している間でも、プレイ操作へ渡すべき入力か。
///
/// E1/E2 自体の Press を先にプレイ側へ渡すことでホールドを開始できるようにし、
/// ホールド中は全キーをプレイ側へ切り替える。egui 表示前やホールド中に app 側へ
/// 渡したキーの Release も通し、押下状態を残さない。
pub(in crate::app) fn keyboard_input_bypasses_egui(
    has_play_context: bool,
    e1_held: bool,
    e2_held: bool,
    app_key_held: bool,
    control: Option<&PhysicalControl>,
    play_input: Option<&PlayOptionInput>,
) -> bool {
    if app_key_held {
        return true;
    }
    if !has_play_context {
        return false;
    }
    if e1_held || e2_held {
        return true;
    }
    let (Some(control), Some(play_input)) = (control, play_input) else {
        return false;
    };
    !play_input.resolves_lane(W_KEYBOARD_DEVICE_ID, control)
        && (play_input.is_action(W_KEYBOARD_DEVICE_ID, control, InputActionConfig::E1)
            || play_input.is_action(W_KEYBOARD_DEVICE_ID, control, InputActionConfig::E2))
}

pub(in crate::app) fn egui_blocks_raw_play_keyboard(
    practice_overlay: bool,
    e1_held: bool,
    e2_held: bool,
) -> bool {
    practice_overlay && !e1_held && !e2_held
}

/// Window keyboard を app 側の画面操作へ伝播させず、egui に留めるか。
///
/// Practice 設定は未消費キーも含めて排他的に扱う。通常プレイは egui の消費状態に
/// かかわらずプレイへ渡し、Select 等の非プレイ画面は egui が実際に消費した入力だけを止める。
pub(in crate::app) fn egui_blocks_window_keyboard_route(
    has_play_context: bool,
    practice_overlay: bool,
    play_owns_keyboard_input: bool,
    egui_consumed: bool,
) -> bool {
    if play_owns_keyboard_input || (has_play_context && !practice_overlay) {
        return false;
    }
    practice_overlay || egui_consumed
}

pub(in crate::app) fn visual_offset_delta_control(control: &ResolvedControl) -> Option<i32> {
    match control.ui_key()? {
        5 => Some(-1),
        7 => Some(1),
        _ => None,
    }
}

pub(in crate::app) fn green_number_delta_control(control: &ResolvedControl) -> Option<i32> {
    match control.ui_key()? {
        4 => Some(-1),
        6 => Some(1),
        _ => None,
    }
}

#[cfg(test)]
pub(in crate::app) fn lane_cover_step(
    physical_key: PhysicalKey,
    state: ElementState,
    repeat: bool,
) -> Option<f32> {
    match keyboard_lane_action(
        &ControlInputEvent::keyboard_parts(physical_key, state, repeat),
        &crate::config::play_input::default_profile_input(),
    ) {
        Some(PlayLaneAction::LaneCoverDelta(delta)) => Some(delta),
        _ => None,
    }
}

pub(in crate::app) fn lane_cover_change_step(change: LaneCoverChange) -> f32 {
    match change {
        LaneCoverChange::Up => LANE_COVER_STEP,
        LaneCoverChange::Down => -LANE_COVER_STEP,
    }
}

/// アナログスクラッチによる緑数字操作は、レーンカバー操作とは増減方向が逆。
/// 正の step (Scratch Down) で緑数字を上げ、負の step (Scratch Up) で下げる。
pub(in crate::app) fn green_number_change_from_analog_steps(steps: i32) -> GreenNumberChange {
    if steps > 0 { GreenNumberChange::Up } else { GreenNumberChange::Down }
}

pub(in crate::app) fn green_number_change_step(change: GreenNumberChange) -> i32 {
    match change {
        GreenNumberChange::Up => 1,
        GreenNumberChange::Down => -1,
    }
}

pub(in crate::app) fn hispeed_step_for_profile(profile: &ProfileConfig, mode: HispeedMode) -> f32 {
    fixed_hispeed_step(profile.editable_mode_adjustments(), mode)
}

pub(super) fn fixed_hispeed_step(steps: ModeAdjustments, mode: HispeedMode) -> f32 {
    match mode {
        HispeedMode::Normal | HispeedMode::Classic => {
            normalize_classic_hispeed_step(steps.classic_hispeed_step)
        }
        HispeedMode::Floating => normalize_floating_hispeed_step(steps.floating_hispeed_step),
    }
}

/// プレイ中のHS変更量。`key` はE1+鍵盤、`cover` は操作できるレーンカバーがない
/// ときのカバー操作（EndlessDream互換のHS操作）に使う。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct PlayHispeedSteps {
    pub(in crate::app) key: f32,
    pub(in crate::app) cover: f32,
}

impl PlayHispeedSteps {
    #[cfg(test)]
    pub(in crate::app) const fn uniform(step: f32) -> Self {
        Self { key: step, cover: step }
    }

    pub(in crate::app) fn for_active_play(
        profile: &ProfileConfig,
        session: &crate::gameplay_runtime::PlaySessionObservation,
    ) -> Self {
        Self::from_adjustments(
            profile.mode_adjustments(session.key_modes().input()),
            session.hispeed_mode,
            session.hispeed_change_base,
        )
    }

    /// `change_base` はプレイ開始時の表示上のHS値。HS変更方式がRatioのときだけ
    /// E1+鍵盤の変更量に使い、カバー操作は常に固定刻みにする。
    pub(in crate::app) fn from_adjustments(
        steps: ModeAdjustments,
        mode: HispeedMode,
        change_base: f32,
    ) -> Self {
        let fixed = fixed_hispeed_step(steps, mode);
        let key = match steps.hispeed_change_type {
            HispeedChangeTypeConfig::Fixed => fixed,
            HispeedChangeTypeConfig::Ratio => {
                ratio_hispeed_step(change_base, steps.hispeed_change_ratio)
            }
        };
        Self { key, cover: fixed }
    }
}

/// 基準HSに比率を掛けた変更量。0.01単位へ丸め、0.01..=20.0に収める。
pub(in crate::app) fn ratio_hispeed_step(change_base: f32, ratio: f32) -> f32 {
    crate::config::play::quantize_hispeed(change_base * normalize_hispeed_change_ratio(ratio))
}

pub(in crate::app) fn adjusted_normal_hispeed_level(current: u8, change: HispeedChange) -> u8 {
    let delta = match change {
        HispeedChange::Down => -1,
        HispeedChange::Up => 1,
    };
    (i16::from(current) + delta).clamp(
        i16::from(crate::config::play::NORMAL_HISPEED_LEVEL_MIN),
        i16::from(crate::config::play::NORMAL_HISPEED_LEVEL_MAX),
    ) as u8
}

pub(in crate::app) fn adjusted_hispeed(current: f32, change: HispeedChange, step: f32) -> f32 {
    let delta = match change {
        HispeedChange::Down => -step,
        HispeedChange::Up => step,
    };
    crate::config::play::quantize_hispeed(current + delta)
}

/// Classic + HS-FIXでは、実効倍率ではなくBPM150基準のHS値に対して操作する。
/// 操作後の表示値は0.01刻みへ揃える。
pub(in crate::app) fn adjust_hispeed_in_display_units(
    hispeed: f32,
    mode: HispeedMode,
    classic_hsfix_scale: f32,
    adjust: impl FnOnce(f32) -> f32,
) -> f32 {
    if mode != HispeedMode::Classic || classic_hsfix_scale == 1.0 {
        return crate::config::play::quantize_hispeed(adjust(hispeed));
    }
    let display = crate::config::play::classic_display_hispeed(hispeed, classic_hsfix_scale);
    let display = crate::config::play::quantize_hispeed(adjust(display));
    crate::config::play::classic_effective_hispeed(display, classic_hsfix_scale)
}
use super::*;
use crate::config::profile_config::ModeAdjustments;
use bmz_core::key_mode::InputKeyMode;
