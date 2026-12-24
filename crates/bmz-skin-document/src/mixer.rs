//! ID mapping shared by the LR2 and beatoraja Select panels. Button and
//! number IDs overlap, so keep their lookups independent.
use bmz_core::audio_mixer::{Bus, Effect, MixerSettings};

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
