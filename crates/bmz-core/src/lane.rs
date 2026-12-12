use serde::{Deserialize, Serialize};

/// Stable width of legacy replay permutations and BMZ lane property blocks.
pub const LEGACY_LANE_COUNT: usize = 16;
/// Storage capacity. The two turntables and four wheel directions have distinct IDs.
pub const LANE_COUNT: usize = 54;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Lane {
    // 1P (SP / P1 side of DP)
    Scratch = 0,
    Key1 = 1,
    Key2 = 2,
    Key3 = 3,
    Key4 = 4,
    Key5 = 5,
    Key6 = 6,
    Key7 = 7,
    // 2P (P2 side of DP): Key8=P2Key1..Key14=P2Key7, Scratch2=P2Scratch
    // K9 モードでは Key8/Key9 は PMS Key8/Key9 として使う。
    Key8 = 8,
    Key9 = 9,
    Key10 = 10,
    Key11 = 11,
    Key12 = 12,
    Key13 = 13,
    Key14 = 14,
    Scratch2 = 15,
    // Append only. Legacy replay indices and lane names must not change.
    Key15 = 16,
    Key16 = 17,
    Key17 = 18,
    Key18 = 19,
    Key19 = 20,
    Key20 = 21,
    Key21 = 22,
    Key22 = 23,
    Key23 = 24,
    Key24 = 25,
    Key25 = 26,
    Key26 = 27,
    Key27 = 28,
    Key28 = 29,
    Key29 = 30,
    Key30 = 31,
    Key31 = 32,
    Key32 = 33,
    Key33 = 34,
    Key34 = 35,
    Key35 = 36,
    Key36 = 37,
    Key37 = 38,
    Key38 = 39,
    Key39 = 40,
    Key40 = 41,
    Key41 = 42,
    Key42 = 43,
    Key43 = 44,
    Key44 = 45,
    Key45 = 46,
    Key46 = 47,
    Key47 = 48,
    Key48 = 49,
    WheelUp = 50,
    WheelDown = 51,
    WheelUp2 = 52,
    WheelDown2 = 53,
}

impl Lane {
    pub const ALL: [Lane; LANE_COUNT] = [
        Lane::Scratch,
        Lane::Key1,
        Lane::Key2,
        Lane::Key3,
        Lane::Key4,
        Lane::Key5,
        Lane::Key6,
        Lane::Key7,
        Lane::Key8,
        Lane::Key9,
        Lane::Key10,
        Lane::Key11,
        Lane::Key12,
        Lane::Key13,
        Lane::Key14,
        Lane::Scratch2,
        Lane::Key15,
        Lane::Key16,
        Lane::Key17,
        Lane::Key18,
        Lane::Key19,
        Lane::Key20,
        Lane::Key21,
        Lane::Key22,
        Lane::Key23,
        Lane::Key24,
        Lane::Key25,
        Lane::Key26,
        Lane::Key27,
        Lane::Key28,
        Lane::Key29,
        Lane::Key30,
        Lane::Key31,
        Lane::Key32,
        Lane::Key33,
        Lane::Key34,
        Lane::Key35,
        Lane::Key36,
        Lane::Key37,
        Lane::Key38,
        Lane::Key39,
        Lane::Key40,
        Lane::Key41,
        Lane::Key42,
        Lane::Key43,
        Lane::Key44,
        Lane::Key45,
        Lane::Key46,
        Lane::Key47,
        Lane::Key48,
        Lane::WheelUp,
        Lane::WheelDown,
        Lane::WheelUp2,
        Lane::WheelDown2,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn is_scratch(self) -> bool {
        matches!(self, Self::Scratch | Self::Scratch2)
    }

    pub const fn is_wheel(self) -> bool {
        matches!(self, Self::WheelUp | Self::WheelDown | Self::WheelUp2 | Self::WheelDown2)
    }

    /// Wheels participate in scratch assists and EX shuffles, never in BSS judgements.
    pub const fn is_scratch_or_wheel(self) -> bool {
        self.is_scratch() || self.is_wheel()
    }

    /// Zero-based BMSON / beatoraja keyboard column. This is not the storage index.
    pub const fn keyboard_index(self) -> Option<usize> {
        Some(match self {
            Self::Scratch | Self::Scratch2 => return None,
            Self::WheelUp => 24,
            Self::WheelDown => 25,
            Self::WheelUp2 => 50,
            Self::WheelDown2 => 51,
            _ if self.index() < 15 => self.index() - 1,
            _ if self.index() < Self::Key25.index() => self.index() - 2,
            _ => self.index(),
        })
    }

    /// Pitch class within the octave, C = 0. Used only for keyboard layouts.
    pub const fn keyboard_pitch(self) -> Option<usize> {
        match self.keyboard_index() {
            Some(i) if i % 26 < 24 => Some((i % 26) % 12),
            _ => None,
        }
    }

    pub const fn is_keyboard_black(self) -> bool {
        matches!(self.keyboard_pitch(), Some(1 | 3 | 6 | 8 | 10))
    }

    pub const fn from_pms_key(key: u8) -> Option<Self> {
        match key {
            1 => Some(Lane::Key1),
            2 => Some(Lane::Key2),
            3 => Some(Lane::Key3),
            4 => Some(Lane::Key4),
            5 => Some(Lane::Key5),
            6 => Some(Lane::Key6),
            7 => Some(Lane::Key7),
            8 => Some(Lane::Key8),
            9 => Some(Lane::Key9),
            _ => None,
        }
    }
}

/// BMS キーモード。BMS ファイルのチャネル使用状況から判定する。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum KeyMode {
    /// Qwilight-style 4K (Scratch なし)
    K4,
    K5,
    #[default]
    K7,
    /// Qwilight-style 6K (Scratch なし)
    K6,
    /// Qwilight-style 8K (Scratch なし)
    K8,
    /// PMS 9K (Pop'n)。Scratch なし。PMS 5K もスキン/入力は K9 に寄せる。
    K9,
    K10,
    K14,
    K24,
    K48,
}

/// Beat 系譜面のキーレイアウト。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeatKeyLayout {
    Beat,
}

/// PMS 譜面のキーレイアウト variant。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmsKeyLayout {
    Standard,
    BmeType,
}

/// import 時のキーレイアウト family。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartKeyLayout {
    Beat(BeatKeyLayout),
    Pms(PmsKeyLayout),
}

impl ChartKeyLayout {
    pub const fn beat() -> Self {
        Self::Beat(BeatKeyLayout::Beat)
    }

    pub const fn pms(variant: PmsKeyLayout) -> Self {
        Self::Pms(variant)
    }

    pub const fn is_pms(self) -> bool {
        matches!(self, Self::Pms(_))
    }
}

/// 4K Qwilight 表示順 (Key1-4, Scratch なし)
const ACTIVE_K4: [Lane; 4] = [Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4];

/// 6K Qwilight 表示順 (Key1-6, Scratch なし)
const ACTIVE_K6: [Lane; 6] =
    [Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4, Lane::Key5, Lane::Key6];

/// 5K 表示順レーン配列 (Scratch, Key1-5)
const ACTIVE_K5: [Lane; 6] =
    [Lane::Scratch, Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4, Lane::Key5];

/// 7K 表示順レーン配列 (Scratch, Key1-7)
const ACTIVE_K7: [Lane; 8] = [
    Lane::Scratch,
    Lane::Key1,
    Lane::Key2,
    Lane::Key3,
    Lane::Key4,
    Lane::Key5,
    Lane::Key6,
    Lane::Key7,
];

/// 8K Qwilight 表示順 (Key1-8, Scratch なし)
const ACTIVE_K8: [Lane; 8] = [
    Lane::Key1,
    Lane::Key2,
    Lane::Key3,
    Lane::Key4,
    Lane::Key5,
    Lane::Key6,
    Lane::Key7,
    Lane::Key8,
];

/// 9K PMS 表示順 (Scratch なし, Key1-9)
const ACTIVE_K9: [Lane; 9] = [
    Lane::Key1,
    Lane::Key2,
    Lane::Key3,
    Lane::Key4,
    Lane::Key5,
    Lane::Key6,
    Lane::Key7,
    Lane::Key8,
    Lane::Key9,
];

/// 10K 表示順レーン配列 (P1Scratch, P1Key1-5, P2Key1-5, P2Scratch)
const ACTIVE_K10: [Lane; 12] = [
    Lane::Scratch,
    Lane::Key1,
    Lane::Key2,
    Lane::Key3,
    Lane::Key4,
    Lane::Key5,
    Lane::Key8,
    Lane::Key9,
    Lane::Key10,
    Lane::Key11,
    Lane::Key12,
    Lane::Scratch2,
];

/// 14K 表示順レーン配列 (P1Scratch, P1Key1-7, P2Key1-7, P2Scratch)
const ACTIVE_K14: &[Lane] = Lane::ALL.split_at(LEGACY_LANE_COUNT).0;

/// BMSON x=1..52 (one or two sets of 24 keys + two independent wheel lanes).
const KEYBOARD: [Lane; 52] = [
    Lane::Key1,
    Lane::Key2,
    Lane::Key3,
    Lane::Key4,
    Lane::Key5,
    Lane::Key6,
    Lane::Key7,
    Lane::Key8,
    Lane::Key9,
    Lane::Key10,
    Lane::Key11,
    Lane::Key12,
    Lane::Key13,
    Lane::Key14,
    Lane::Key15,
    Lane::Key16,
    Lane::Key17,
    Lane::Key18,
    Lane::Key19,
    Lane::Key20,
    Lane::Key21,
    Lane::Key22,
    Lane::Key23,
    Lane::Key24,
    Lane::WheelUp,
    Lane::WheelDown,
    Lane::Key25,
    Lane::Key26,
    Lane::Key27,
    Lane::Key28,
    Lane::Key29,
    Lane::Key30,
    Lane::Key31,
    Lane::Key32,
    Lane::Key33,
    Lane::Key34,
    Lane::Key35,
    Lane::Key36,
    Lane::Key37,
    Lane::Key38,
    Lane::Key39,
    Lane::Key40,
    Lane::Key41,
    Lane::Key42,
    Lane::Key43,
    Lane::Key44,
    Lane::Key45,
    Lane::Key46,
    Lane::Key47,
    Lane::Key48,
    Lane::WheelUp2,
    Lane::WheelDown2,
];

/// KEY15 to KEY24 and the two wheels of 24K.
const LEGACY_EXTRA_K24: [Lane; 12] = [
    Lane::Key15,
    Lane::Key16,
    Lane::Key17,
    Lane::Key18,
    Lane::Key19,
    Lane::Key20,
    Lane::Key21,
    Lane::Key22,
    Lane::Key23,
    Lane::Key24,
    Lane::WheelUp,
    Lane::WheelDown,
];

impl KeyMode {
    pub const fn is_keyboard(self) -> bool {
        matches!(self, Self::K24 | Self::K48)
    }

    pub const fn is_double(self) -> bool {
        matches!(self, Self::K10 | Self::K14 | Self::K48)
    }

    pub const fn is_second_player(self, lane: Lane) -> bool {
        match self {
            Self::K48 => matches!(lane.keyboard_index(), Some(26..)),
            Self::K10 | Self::K14 => matches!(lane.index(), 8..=15),
            _ => false,
        }
    }

    pub const fn battle_mode(self) -> Option<Self> {
        match self {
            Self::K5 => Some(Self::K10),
            Self::K7 => Some(Self::K14),
            Self::K24 => Some(Self::K48),
            _ => None,
        }
    }

    pub const fn battle_source(self) -> Option<Self> {
        match self {
            Self::K10 => Some(Self::K5),
            Self::K14 => Some(Self::K7),
            Self::K48 => Some(Self::K24),
            _ => None,
        }
    }

    /// Corresponding lane on the opposite DP side (also used to build battles).
    pub const fn flipped_lane(self, lane: Lane) -> Lane {
        match self {
            Self::K48 => match lane.keyboard_index() {
                Some(x) => KEYBOARD[(x + 26) % 52],
                None => lane,
            },
            Self::K10 | Self::K14 => match lane {
                Lane::Scratch => Lane::Scratch2,
                Lane::Scratch2 => Lane::Scratch,
                _ => match lane.index() {
                    1..=7 => Lane::ALL[lane.index() + 7],
                    8..=14 => Lane::ALL[lane.index() - 7],
                    _ => lane,
                },
            },
            _ => lane,
        }
    }

    /// Preserve the legacy two-scratch mask even for SP. An independently
    /// judged battle opponent must never inherit the primary player's assist.
    pub const fn auto_scratch_lanes(self, primary_only: bool) -> &'static [Lane] {
        match self {
            Self::K48 if !primary_only => {
                &[Lane::WheelUp, Lane::WheelDown, Lane::WheelUp2, Lane::WheelDown2]
            }
            Self::K24 | Self::K48 => &[Lane::WheelUp, Lane::WheelDown],
            _ if primary_only => &[Lane::Scratch],
            _ => &[Lane::Scratch, Lane::Scratch2],
        }
    }

    /// One-based key on each side (including keyboard wheels 25/26), scratch = 0.
    pub const fn side_key(self, lane: Lane) -> usize {
        if self.is_keyboard() {
            match lane.keyboard_index() {
                Some(index) => index % 26 + 1,
                None => 0,
            }
        } else if lane.is_scratch() {
            0
        } else if self.is_second_player(lane) {
            lane.index() - 7
        } else {
            lane.index()
        }
    }

    /// Preserve the original 16-entry order for stored legacy permutations.
    pub const fn pattern_len(self) -> usize {
        if self.is_keyboard() { LANE_COUNT } else { LEGACY_LANE_COUNT }
    }

    /// Compute a sparse lane-indexed table without evaluating inactive lanes.
    pub fn map_active_lanes<T: Copy + Default>(
        self,
        mut value: impl FnMut(usize) -> T,
    ) -> [T; LANE_COUNT] {
        let mut table = [T::default(); LANE_COUNT];
        for lane in self.active_lanes() {
            table[lane.index()] = value(lane.index());
        }
        table
    }

    pub fn lane_count(self) -> usize {
        self.active_lanes().len()
    }

    /// The lanes after the sixteen of beat that the LR2 poll visits for this mode, in lane
    /// index order. Empty but for 24K and 48K.
    pub const fn legacy_extra_lanes(self) -> &'static [Lane] {
        match self {
            KeyMode::K24 => &LEGACY_EXTRA_K24,
            KeyMode::K48 => Lane::ALL.split_at(LEGACY_LANE_COUNT).1,
            _ => &[],
        }
    }

    pub fn active_lanes(self) -> &'static [Lane] {
        match self {
            KeyMode::K4 => &ACTIVE_K4,
            KeyMode::K5 => &ACTIVE_K5,
            KeyMode::K6 => &ACTIVE_K6,
            KeyMode::K7 => &ACTIVE_K7,
            KeyMode::K8 => &ACTIVE_K8,
            KeyMode::K9 => &ACTIVE_K9,
            KeyMode::K10 => &ACTIVE_K10,
            KeyMode::K14 => ACTIVE_K14,
            KeyMode::K24 => &KEYBOARD[..26],
            KeyMode::K48 => &KEYBOARD,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            KeyMode::K4 => "4K",
            KeyMode::K5 => "5K",
            KeyMode::K6 => "6K",
            KeyMode::K7 => "7K",
            KeyMode::K8 => "8K",
            KeyMode::K9 => "9K",
            KeyMode::K10 => "10K",
            KeyMode::K14 => "14K",
            KeyMode::K24 => "24K",
            KeyMode::K48 => "48K",
        }
    }

    /// profile `[input.play.*]` の map キー (小文字)。
    pub fn play_map_key(self) -> &'static str {
        match self {
            KeyMode::K4 => "4k",
            KeyMode::K5 => "5k",
            KeyMode::K6 => "6k",
            KeyMode::K7 => "7k",
            KeyMode::K8 => "8k",
            KeyMode::K9 => "9k",
            KeyMode::K10 => "10k",
            KeyMode::K14 => "14k",
            KeyMode::K24 => "24k",
            KeyMode::K48 => "48k",
        }
    }

    /// `play_map_key` / `as_str` の逆 (大文字小文字無視)。
    pub fn from_play_map_key(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "4k" => Some(KeyMode::K4),
            "5k" => Some(KeyMode::K5),
            "6k" => Some(KeyMode::K6),
            "7k" => Some(KeyMode::K7),
            "8k" => Some(KeyMode::K8),
            "9k" => Some(KeyMode::K9),
            "10k" => Some(KeyMode::K10),
            "14k" => Some(KeyMode::K14),
            "24k" | "keyboard-24k" => Some(KeyMode::K24),
            "48k" | "24k_double" | "keyboard-24k-double" => Some(KeyMode::K48),
            _ => None,
        }
    }

    pub fn from_str_opt(value: &str) -> Option<Self> {
        Self::from_play_map_key(value)
    }

    /// layout family に応じてキーモードを推定する。
    pub fn detect_from_lanes_with_layout(
        layout: ChartKeyLayout,
        lanes: impl Iterator<Item = Lane>,
    ) -> Self {
        match layout {
            ChartKeyLayout::Beat(_) => Self::detect_from_lanes(lanes),
            ChartKeyLayout::Pms(_) => Self::detect_pms_from_lanes(lanes),
        }
    }

    /// PMS 譜面用。5K/9K どちらもスキン/入力は K9 に寄せる。
    pub fn detect_pms_from_lanes(_lanes: impl Iterator<Item = Lane>) -> Self {
        KeyMode::K9
    }

    /// Beat 系 BMS オブジェクトのレーン集合からキーモードを推定する。
    pub fn detect_from_lanes(lanes: impl Iterator<Item = Lane>) -> Self {
        let mut has_p2_key = false;
        let mut has_p2_key67 = false;
        let mut has_p1_key67 = false;

        for lane in lanes {
            match lane {
                Lane::Key8
                | Lane::Key9
                | Lane::Key10
                | Lane::Key11
                | Lane::Key12
                | Lane::Scratch2 => has_p2_key = true,
                Lane::Key13 | Lane::Key14 => {
                    has_p2_key = true;
                    has_p2_key67 = true;
                }
                Lane::Key6 | Lane::Key7 => has_p1_key67 = true,
                _ => {}
            }
        }

        if has_p2_key {
            if has_p1_key67 || has_p2_key67 { KeyMode::K14 } else { KeyMode::K10 }
        } else if has_p1_key67 {
            KeyMode::K7
        } else {
            KeyMode::K5
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_extra_lanes_are_the_active_lanes_after_the_sixteen_in_index_order() {
        for mode in [
            KeyMode::K4,
            KeyMode::K5,
            KeyMode::K6,
            KeyMode::K7,
            KeyMode::K8,
            KeyMode::K9,
            KeyMode::K10,
            KeyMode::K14,
            KeyMode::K24,
            KeyMode::K48,
        ] {
            let mut expected: Vec<_> = mode
                .active_lanes()
                .iter()
                .copied()
                .filter(|lane| lane.index() >= LEGACY_LANE_COUNT)
                .collect();
            expected.sort_by_key(|lane| lane.index());
            assert_eq!(mode.legacy_extra_lanes(), expected, "{mode:?}");
        }
    }

    #[test]
    fn all_storage_indices_and_keyboard_columns_roundtrip() {
        for (i, lane) in Lane::ALL.into_iter().enumerate() {
            assert_eq!(lane.index(), i);
        }
        assert_eq!(KeyMode::K14.active_lanes(), &Lane::ALL[..16]);
        assert_eq!(Lane::Scratch2.index(), 15);
        assert_eq!(KeyMode::K24.active_lanes(), &KEYBOARD[..26]);
        for mode in [KeyMode::K24, KeyMode::K48] {
            assert_eq!(KeyMode::from_str_opt(mode.as_str()), Some(mode));
            assert_eq!(KeyMode::from_play_map_key(mode.play_map_key()), Some(mode));
            for (i, &lane) in mode.active_lanes().iter().enumerate() {
                assert_eq!(lane.keyboard_index(), Some(i));
                assert_eq!(mode.is_second_player(lane), i >= 26);
                assert_eq!(mode.side_key(lane), i % 26 + 1);
                assert_eq!(lane.is_wheel(), i % 26 >= 24);
                assert!(!lane.is_scratch());
                let black = matches!(i % 26, 1 | 3 | 6 | 8 | 10 | 13 | 15 | 18 | 20 | 22);
                assert_eq!(lane.is_keyboard_black(), black);
            }
        }
        assert_eq!(KeyMode::K14.side_key(Lane::Key8), 1);
        assert_eq!(KeyMode::K9.side_key(Lane::Key8), 8);
        assert_eq!(KeyMode::K24.side_key(Lane::Key8), 8);
    }

    #[test]
    fn k9_active_lanes_are_nine_keys_without_scratch() {
        assert_eq!(KeyMode::K9.lane_count(), 9);
        assert_eq!(KeyMode::K9.active_lanes(), &ACTIVE_K9);
        assert_eq!(KeyMode::K9.as_str(), "9K");
        assert_eq!(KeyMode::from_str_opt("9k"), Some(KeyMode::K9));
    }

    #[test]
    fn k8_active_lanes_are_eight_keys_without_scratch() {
        assert_eq!(KeyMode::K8.lane_count(), 8);
        assert_eq!(KeyMode::K8.active_lanes(), &ACTIVE_K8);
        assert_eq!(KeyMode::K8.as_str(), "8K");
        assert_eq!(KeyMode::from_str_opt("8k"), Some(KeyMode::K8));
    }

    #[test]
    fn pms_detect_always_returns_k9() {
        let lanes = [Lane::Key1, Lane::Key2, Lane::Key3];
        assert_eq!(KeyMode::detect_pms_from_lanes(lanes.into_iter()), KeyMode::K9,);
    }

    #[test]
    fn beat_detect_does_not_classify_k9_lanes_as_k10() {
        let lanes = [Lane::Key1, Lane::Key8, Lane::Key9];
        assert_eq!(KeyMode::detect_from_lanes(lanes.into_iter()), KeyMode::K10);
    }

    #[test]
    fn detect_with_pms_layout_uses_k9_even_for_five_keys() {
        let lanes = [Lane::Key1, Lane::Key2, Lane::Key3, Lane::Key4, Lane::Key5];
        assert_eq!(
            KeyMode::detect_from_lanes_with_layout(
                ChartKeyLayout::pms(PmsKeyLayout::Standard),
                lanes.into_iter(),
            ),
            KeyMode::K9,
        );
    }

    #[test]
    fn lane_from_pms_key_maps_one_to_nine() {
        assert_eq!(Lane::from_pms_key(1), Some(Lane::Key1));
        assert_eq!(Lane::from_pms_key(9), Some(Lane::Key9));
        assert_eq!(Lane::from_pms_key(0), None);
    }
}
