//! Profile values shared by the mixer and the LR2 / beatoraja skin interfaces.
use serde::{Deserialize, Serialize};

pub const FREQUENCIES: [u32; 7] = [62, 160, 400, 1000, 2500, 6250, 16000];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bus {
    #[default]
    Master,
    Key,
    Bgm,
}

impl Bus {
    pub const ALL: [Self; 3] = [Self::Master, Self::Key, Self::Bgm];
    pub fn label(self) -> &'static str {
        match self {
            Self::Master => "MASTER",
            Self::Key => "KEY",
            Self::Bgm => "BGM",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    #[default]
    None,
    Reverb,
    Delay,
    LowPass,
    HighPass,
    Flanger,
    Chorus,
    Distortion,
}

impl Effect {
    pub const ALL: [Self; 8] = [
        Self::None,
        Self::Reverb,
        Self::Delay,
        Self::LowPass,
        Self::HighPass,
        Self::Flanger,
        Self::Chorus,
        Self::Distortion,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::Reverb => "REVERB",
            Self::Delay => "DELAY",
            Self::LowPass => "LOWPASS",
            Self::HighPass => "HIGHPASS",
            Self::Flanger => "FLANGER",
            Self::Chorus => "CHORUS",
            Self::Distortion => "DISTORTION",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slot {
    pub enabled: bool,
    pub effect: Effect,
    pub target: Bus,
    pub params: [u8; 2],
}
impl Default for Slot {
    fn default() -> Self {
        Self { enabled: false, effect: Effect::None, target: Bus::Master, params: [50; 2] }
    }
}
impl Slot {
    pub fn active(self) -> bool {
        self.enabled && self.effect != Effect::None
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MixerSettings {
    pub eq_enabled: bool,
    pub gains: [i8; 7],
    pub slots: [Slot; 3],
    #[serde(skip)]
    pub bypass: bool,
}
impl MixerSettings {
    pub fn normalize(&mut self) {
        for db in &mut self.gains {
            *db = (*db).clamp(-12, 12);
        }
        for slot in &mut self.slots {
            slot.params = slot.params.map(|p| p.min(100));
        }
    }
    pub fn active(&self) -> bool {
        !self.bypass
            && ((self.eq_enabled && self.gains != [0; 7]) || self.slots.iter().any(|s| s.active()))
    }
}
