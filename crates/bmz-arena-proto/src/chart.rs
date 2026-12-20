//! Chart identification, the arranged layout and judge events, and the hashes that compare them.

use crate::Sha256Hex;
use serde::de::{self, SeqAccess, Visitor};
use serde::ser::SerializeTuple;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::fmt;

/// Chart identification and display info.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ChartInfo {
    pub sha256: Sha256Hex,
    /// Lowercase hex MD5 (32 digits); empty when unknown.
    #[serde(default)]
    pub md5: String,
    /// Title without subtitle.
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub artist: String,
    /// `"7k"`, `"5k"`, `"14k"`, `"10k"`, `"9k"` ...
    pub key_mode: String,
    /// PLAYLEVEL of the chart.
    #[serde(default)]
    pub level: Option<u32>,
}

/// One note of the arranged chart. JSON: `[id, time_us, lane, kind, end_time_us]`.
///
/// `kind`: 0 = normal note, 1 = LN (`end_time_us` is the end, non-zero). Mines, invisible and
/// dummy notes are excluded; an LN end is not a separate note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutNote {
    pub id: u32,
    pub time_us: i64,
    pub lane: u8,
    pub kind: u8,
    pub end_time_us: i64,
}

impl Serialize for LayoutNote {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut t = serializer.serialize_tuple(5)?;
        t.serialize_element(&self.id)?;
        t.serialize_element(&self.time_us)?;
        t.serialize_element(&self.lane)?;
        t.serialize_element(&self.kind)?;
        t.serialize_element(&self.end_time_us)?;
        t.end()
    }
}

impl<'de> Deserialize<'de> for LayoutNote {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LayoutNote;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an array [id, time_us, lane, kind, end_time_us]")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<LayoutNote, A::Error> {
                let id = seq.next_element()?.ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let time_us =
                    seq.next_element()?.ok_or_else(|| de::Error::invalid_length(1, &self))?;
                let lane =
                    seq.next_element()?.ok_or_else(|| de::Error::invalid_length(2, &self))?;
                let kind =
                    seq.next_element()?.ok_or_else(|| de::Error::invalid_length(3, &self))?;
                let end_time_us =
                    seq.next_element()?.ok_or_else(|| de::Error::invalid_length(4, &self))?;
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(LayoutNote { id, time_us, lane, kind, end_time_us })
            }
        }
        deserializer.deserialize_seq(V)
    }
}

/// One judgement. JSON: `[seq, time_us, lane, judge, side, delta_us, advances, note_id]`
/// (`note_id` is `null` when absent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JudgeEvent {
    /// `SkinRuntimeEvent.sequence` of the host application.
    pub seq: u64,
    /// Chart time.
    pub time_us: i64,
    pub lane: u8,
    /// 0 PGREAT / 1 GREAT / 2 GOOD / 3 BAD / 4 POOR (miss) / 5 empty POOR.
    pub judge: u8,
    /// 0 exact / 1 FAST / 2 SLOW.
    pub side: u8,
    /// Signed; positive is SLOW.
    pub delta_us: i64,
    /// Whether this advanced a score-target note (`JudgementEvent.advances_score`).
    pub advances: bool,
    pub note_id: Option<u32>,
}

impl Serialize for JudgeEvent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut t = serializer.serialize_tuple(8)?;
        t.serialize_element(&self.seq)?;
        t.serialize_element(&self.time_us)?;
        t.serialize_element(&self.lane)?;
        t.serialize_element(&self.judge)?;
        t.serialize_element(&self.side)?;
        t.serialize_element(&self.delta_us)?;
        t.serialize_element(&self.advances)?;
        t.serialize_element(&self.note_id)?;
        t.end()
    }
}

impl<'de> Deserialize<'de> for JudgeEvent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = JudgeEvent;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(
                    "an array [seq, time_us, lane, judge, side, delta_us, advances, note_id]",
                )
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<JudgeEvent, A::Error> {
                macro_rules! field {
                    ($i:expr) => {
                        seq.next_element()?.ok_or_else(|| de::Error::invalid_length($i, &self))?
                    };
                }
                let seq_no = field!(0);
                let time_us = field!(1);
                let lane = field!(2);
                let judge = field!(3);
                let side = field!(4);
                let delta_us = field!(5);
                let advances = field!(6);
                // note_id may be `null`, or the element may be absent entirely.
                let note_id = seq.next_element::<Option<u32>>()?.flatten();
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(JudgeEvent {
                    seq: seq_no,
                    time_us,
                    lane,
                    judge,
                    side,
                    delta_us,
                    advances,
                    note_id,
                })
            }
        }
        deserializer.deserialize_seq(V)
    }
}

/// Layout hash of an arranged chart: lowercase hex SHA-256 (64 digits).
///
/// A copy of `notes` is sorted ascending by `(time_us, lane, kind, end_time_us)` (the note `id`
/// is not hashed and does not affect ordering), then for each note the bytes are fed in order:
/// `time_us` as little-endian i64, `lane` as u8, `kind` as u8, `end_time_us` as little-endian
/// i64 (18 bytes per note).
///
/// ```
/// use bmz_arena_proto::{layout_hash, LayoutNote};
/// let h = layout_hash(&[LayoutNote { id: 0, time_us: 1, lane: 2, kind: 0, end_time_us: 0 }]);
/// assert_eq!(h.len(), 64);
/// assert_eq!(layout_hash(&[]), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
/// ```
pub fn layout_hash(notes: &[LayoutNote]) -> Sha256Hex {
    let mut keys: Vec<(i64, u8, u8, i64)> =
        notes.iter().map(|n| (n.time_us, n.lane, n.kind, n.end_time_us)).collect();
    keys.sort_unstable();
    let mut hasher = Sha256::new();
    for (time_us, lane, kind, end_time_us) in keys {
        hasher.update(time_us.to_le_bytes());
        hasher.update([lane, kind]);
        hasher.update(end_time_us.to_le_bytes());
    }
    hex_digest(hasher)
}

/// Lane hash of an arranged chart: lowercase hex SHA-256 (64 digits), independent of time.
///
/// `notes` are ordered like [`layout_hash`] (ascending by `(time_us, lane, kind, end_time_us)`),
/// then for each note `lane` (u8) and `kind` (u8) are fed in order.
///
/// ```
/// use bmz_arena_proto::{lane_hash, LayoutNote};
/// assert_eq!(lane_hash(&[]), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
/// let a = LayoutNote { id: 0, time_us: 1, lane: 2, kind: 0, end_time_us: 0 };
/// let b = LayoutNote { time_us: 9, ..a };
/// assert_eq!(lane_hash(&[a]), lane_hash(&[b]));
/// ```
pub fn lane_hash(notes: &[LayoutNote]) -> Sha256Hex {
    let mut keys: Vec<(i64, u8, u8, i64)> =
        notes.iter().map(|n| (n.time_us, n.lane, n.kind, n.end_time_us)).collect();
    keys.sort_unstable();
    let mut hasher = Sha256::new();
    for (_, lane, kind, _) in keys {
        hasher.update([lane, kind]);
    }
    hex_digest(hasher)
}

/// Hash of the branches a chart took (`#RANDOM` and `#SWITCH` choices): lowercase hex SHA-256.
///
/// The bytes fed in order: `random.len()` as little-endian u64, each `random` value as
/// little-endian i32, `switches.len()` as little-endian u64, each `switches` value as
/// little-endian u64. The order is the order the choices were recorded in.
///
/// ```
/// use bmz_arena_proto::branch_hash;
/// assert_eq!(
///     branch_hash(&[], &[]),
///     "374708fff7719dd5979ec875d56cd2286f6d3cf7ec317a3b25632aab28ec37bb"
/// );
/// ```
pub fn branch_hash(random: &[i32], switches: &[u64]) -> Sha256Hex {
    let mut hasher = Sha256::new();
    hasher.update((random.len() as u64).to_le_bytes());
    for value in random {
        hasher.update(value.to_le_bytes());
    }
    hasher.update((switches.len() as u64).to_le_bytes());
    for value in switches {
        hasher.update(value.to_le_bytes());
    }
    hex_digest(hasher)
}

fn hex_digest(hasher: Sha256) -> Sha256Hex {
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0'));
        out.push(char::from_digit(u32::from(b & 15), 16).unwrap_or('0'));
    }
    out
}
