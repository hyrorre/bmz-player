//! ID mapping shared by the LR2 and beatoraja Select panels. Button and
//! number IDs overlap, so keep their lookups independent.
pub use bmz_core::audio_mixer::{Bus, Effect, FREQUENCIES, MixerSettings};

/// Apply only the edited field so intervening panel edits and bypass are preserved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixerEdit {
    Equalizer(bool),
    Gain(usize, i8),
    ResetGains,
    Enabled(usize, bool),
    Type(usize, Effect),
    Target(usize, Bus),
    Param(usize, usize, u8),
}

impl MixerEdit {
    pub fn apply(self, mix: &mut MixerSettings) {
        match self {
            Self::Equalizer(enabled) => mix.eq_enabled = enabled,
            Self::Gain(band, gain) => {
                if let Some(db) = mix.gains.get_mut(band) {
                    *db = gain.clamp(-12, 12);
                }
            }
            Self::ResetGains => mix.gains.fill(0),
            Self::Enabled(i, enabled) => {
                if let Some(slot) = mix.slots.get_mut(i) {
                    slot.enabled = enabled;
                }
            }
            Self::Type(i, effect) => {
                if let Some(slot) = mix.slots.get_mut(i) {
                    slot.effect = effect;
                }
            }
            Self::Target(i, target) => {
                if let Some(slot) = mix.slots.get_mut(i) {
                    slot.target = target;
                }
            }
            Self::Param(i, param, value) => {
                if let Some(p) = mix.slots.get_mut(i).and_then(|s| s.params.get_mut(param)) {
                    *p = value.min(100);
                }
            }
        }
    }
}

/// Resolve a Select event in the native or LR2 button namespace.
pub fn panel_button_id(event: i32) -> Option<i32> {
    let id = match event {
        crate::LR2_BUTTON_BASE..=crate::LR2_BUTTON_LAST => event - crate::LR2_BUTTON_BASE,
        _ => event,
    };
    (20..=29).contains(&id).then_some(id)
}

/// Native 54 and 55 are DP option and HS-FIX. Only LR2 uses them for EQ.
pub fn panel_number_id(id: i32) -> Option<i32> {
    let id = match id {
        crate::LR2_NUMBER_BASE..=crate::LR2_NUMBER_LAST => id - crate::LR2_NUMBER_BASE,
        54 | 55 => return None,
        _ => id,
    };
    matches!(id, 50..=56 | 60..=65).then_some(id)
}

pub fn button(mix: &MixerSettings, id: i32) -> Option<i32> {
    match id {
        20..=22 => Some(mix.slots[(id - 20) as usize].effect as i32),
        23..=25 => Some(mix.slots[(id - 23) as usize].enabled.into()),
        26..=28 => Some(mix.slots[(id - 26) as usize].target as i32),
        29 => Some(mix.eq_enabled.into()),
        _ => None,
    }
}

pub fn click(mix: &mut MixerSettings, id: i32, direction: i32) -> bool {
    let Some(value) = button(mix, id) else { return false };
    let next = value + if direction < 0 { -1 } else { 1 };
    match id {
        20..=22 => mix.slots[(id - 20) as usize].effect = Effect::ALL[next.rem_euclid(8) as usize],
        23..=25 => mix.slots[(id - 23) as usize].enabled = value == 0,
        26..=28 => mix.slots[(id - 26) as usize].target = Bus::ALL[next.rem_euclid(3) as usize],
        29 => mix.eq_enabled = value == 0,
        _ => return false,
    }
    true
}

pub fn number(mix: &MixerSettings, id: i32) -> Option<i64> {
    match id {
        50..=56 => Some(mix.gains[(id - 50) as usize].into()),
        60..=65 => {
            let p = (id - 60) as usize;
            Some(mix.slots[p / 2].params[p % 2].into())
        }
        _ => None,
    }
}

pub fn slider(mix: &MixerSettings, id: i32) -> Option<f32> {
    match id {
        10..=16 => Some((number(mix, id + 40)? as f32 + 12.) / 24.),
        20..=25 => Some(number(mix, id + 40)? as f32 / 100.),
        _ => None,
    }
}

pub fn drag(mix: &mut MixerSettings, id: i32, value: f32) -> bool {
    if !value.is_finite() {
        return false;
    }
    let v = value.clamp(0., 1.);
    let before = *mix;
    match id {
        10..=16 => mix.gains[(id - 10) as usize] = (v * 24.).round() as i8 - 12,
        20..=25 => {
            let p = (id - 20) as usize;
            mix.slots[p / 2].params[p % 2] = (v * 100.).round() as u8;
        }
        _ => return false,
    }
    *mix != before
}
