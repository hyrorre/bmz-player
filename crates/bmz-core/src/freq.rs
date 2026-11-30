use serde::{Deserialize, Serialize};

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
