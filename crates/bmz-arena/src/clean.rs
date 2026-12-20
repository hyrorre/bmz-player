//! Limits on values that come from other devices. Every received value goes through these.

use bmz_arena_proto::{ChartInfo, PlayResult, PlayStart, Tick};

/// Most notes of a registered play.
pub const MAX_NOTES: usize = 200_000;
/// Most judge events in one `Judges` message.
pub const JUDGES_PER_MESSAGE: usize = 2000;
/// A `PlayStart` whose JSON is larger than this is sent without its notes.
pub const MAX_PEER_PLAY_START_BYTES: usize = 900_000;
/// Most judge events held for a seat that has not started yet.
pub const MAX_HELD_JUDGES: usize = 400_000;
pub const NAME_MAX_CHARS: usize = 32;
/// Longest chart a registered play may announce (6 hours); a longer one is cut to this.
pub const MAX_END_TIME_US: i64 = 6 * 3600 * 1_000_000;
/// Largest round trip that is used for the release time.
pub const MAX_ROUND_TRIP_MS: u64 = 2000;

pub fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

pub fn clean_name(name: &str) -> String {
    truncate_chars(name.trim(), NAME_MAX_CHARS)
}

pub fn clean_chart(mut chart: ChartInfo) -> ChartInfo {
    chart.sha256 = truncate_chars(&chart.sha256, 64);
    chart.md5 = truncate_chars(&chart.md5, 32);
    chart.title = truncate_chars(&chart.title, 256);
    chart.subtitle = truncate_chars(&chart.subtitle, 256);
    chart.artist = truncate_chars(&chart.artist, 256);
    chart.key_mode = truncate_chars(&chart.key_mode, 16);
    chart
}

pub fn clean_play_start(mut start: PlayStart) -> PlayStart {
    start.chart = clean_chart(start.chart);
    start.notes.truncate(MAX_NOTES);
    start.total_notes = start.total_notes.min(MAX_NOTES as u32);
    start.end_time_us = start.end_time_us.clamp(0, MAX_END_TIME_US);
    start.scratch_lanes.truncate(64);
    start.arrange = truncate_chars(&start.arrange, 32);
    start.arrange_2p = truncate_chars(&start.arrange_2p, 32);
    start.double_option = truncate_chars(&start.double_option, 32);
    start.ln_policy = truncate_chars(&start.ln_policy, 32);
    start.rule_mode = truncate_chars(&start.rule_mode, 32);
    start.gauge = truncate_chars(&start.gauge, 32);
    start.srandom_algorithm = start.srandom_algorithm.map(|text| truncate_chars(&text, 32));
    start.layout_hash = truncate_chars(&start.layout_hash, 64);
    start.lane_hash = start.lane_hash.map(|hash| truncate_chars(&hash, 64));
    start
}

pub fn clean_f32(value: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() { value.clamp(min, max) } else { 0.0 }
}

pub fn clean_tick(mut tick: Tick) -> Tick {
    tick.time_us = tick.time_us.clamp(0, MAX_END_TIME_US);
    tick.gauge = clean_f32(tick.gauge, 0.0, 100.0);
    tick.gauge_type = tick.gauge_type.map(|text| truncate_chars(&text, 32));
    tick
}

pub fn clean_result(mut result: PlayResult) -> PlayResult {
    result.clear = result.clear.min(10);
    result.gauge = clean_f32(result.gauge, 0.0, 100.0);
    result.score_rate = clean_f32(result.score_rate, 0.0, 100.0);
    result
}

pub fn same_sha(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}
