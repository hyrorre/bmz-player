use serde::{Deserialize, Serialize};

pub const FREQ_SEMITONES_MIN: i8 = -12;
pub const FREQ_SEMITONES_MAX: i8 = 12;

pub fn clamp_freq_semitones(semitones: i8) -> i8 {
    semitones.clamp(FREQ_SEMITONES_MIN, FREQ_SEMITONES_MAX)
}

/// The integer percentage used by the chart clock.
pub fn freq_playback_rate_percent(semitones: i8) -> u16 {
    let semitones = clamp_freq_semitones(semitones);
    (100.0 * 2f64.powf(f64::from(semitones) / 12.0)).round() as u16
}

pub fn bpm_at_playback_rate(bpm: f64, percent: u16) -> f64 {
    if percent == 100 { bpm } else { bpm * f64::from(percent) / 100.0 }
}

pub fn freq_title(title: String, semitones: i8) -> String {
    if semitones == 0 || title.is_empty() {
        return title;
    }
    let rate = freq_playback_rate_percent(semitones);
    format!("[{}.{:02}x] {title}", rate / 100, rate % 100)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FreqAudioMode {
    #[default]
    Frequency,
    Speed,
    Unprocessed,
}

impl FreqAudioMode {
    pub const ALL: [Self; 3] = [Self::Frequency, Self::Speed, Self::Unprocessed];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Frequency => "FREQUENCY",
            Self::Speed => "SPEED",
            Self::Unprocessed => "UNPROCESSED",
        }
    }
}
