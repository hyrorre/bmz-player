//! Judge timing checker: the chart it plays and the offset arithmetic.
//! See `docs/settings.md` for how it is used.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bmz_audio::sample::DecodedSample;
use bmz_chart::model::SoundEvent;
use bmz_core::lane::KeyMode;
use bmz_core::time::TimeUs;
use bmz_gameplay::hit_error::HIT_ERROR_RING_LEN;
use bmz_render::snapshot::HitErrorRingSnapshot;

pub const CHART_FILE: &str = "check.bmson";
const CLICK_FILE: &str = "click.wav";
/// The sound of the notes to press: none, so that only the clicks are heard.
const SILENT_FILE: &str = "silent.wav";
const DIR_PREFIX: &str = "bmz-offset-check-";
/// How often and how many times a folder that cannot be removed is retried.
const RETRY_AFTER: Duration = Duration::from_secs(1);
const RETRIES: u8 = 5;
const CLICK_HZ: f32 = 880.0;
const CLICK_RATE: u32 = 44_100;
const BPM: u32 = 150;
const RESOLUTION: u64 = 240;
/// Beats before the first note, and the last beat. It is ten minutes in, so
/// the chart does not end while the player adjusts.
const FIRST_BEAT: u64 = 4;
const LAST_BEAT: u64 = 1500;

/// The average covers the last 16 judged presses, so that the first mistakes
/// do not stay in it.
const PRESS_SAMPLES: usize = 16;

/// How early or late the judged presses of a check were since the offset was
/// last changed. Only shown: the player moves the offset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PressStats {
    /// Positive is late. A ring of the last samples.
    errors_us: [i64; PRESS_SAMPLES],
    counted: usize,
    seen: u64,
}

impl PressStats {
    /// Takes what the judge added to `ring` since the last call: the errors
    /// the skin shows, of PGREAT to BAD.
    pub fn update(&mut self, ring: &HitErrorRingSnapshot) {
        let new = ring.sequence.saturating_sub(self.seen).min(HIT_ERROR_RING_LEN as u64);
        for back in (0..new as usize).rev() {
            let slot = (ring.index + HIT_ERROR_RING_LEN - back) % HIT_ERROR_RING_LEN;
            let error_us = ring.values[slot] * 1_000 + i64::from(ring.details[slot].remainder_us);
            self.errors_us[self.counted % PRESS_SAMPLES] = error_us;
            self.counted += 1;
        }
        self.seen = ring.sequence;
    }

    /// Forgets the presses made so far; they are not taken from the ring again.
    pub fn reset(&mut self) {
        self.counted = 0;
    }

    pub fn samples(&self) -> usize {
        self.counted.min(PRESS_SAMPLES)
    }

    /// The last press in milliseconds, positive for late. Cut to whole
    /// milliseconds as the skin does, so that the two show the same number.
    pub fn last_ms(&self) -> Option<i64> {
        let last = self.counted.checked_sub(1)?;
        Some(self.errors_us[last % PRESS_SAMPLES] / 1_000)
    }

    pub fn average_ms(&self) -> Option<i64> {
        let samples = i64::try_from(self.samples()).ok().filter(|&samples| samples > 0)?;
        let sum: i64 = self.errors_us[..self.samples()].iter().sum();
        Some(round_ms(sum / samples))
    }
}

fn round_ms(us: i64) -> i64 {
    (us as f64 / 1000.0).round() as i64
}

const OFFSET_LIMIT_US: i64 = 500_000;

/// The `mode_hint` of the check chart.
fn mode_hint(mode: KeyMode) -> &'static str {
    match mode {
        KeyMode::K4 => "generic-4keys",
        KeyMode::K5 => "beat-5k",
        KeyMode::K6 => "generic-6keys",
        KeyMode::K7 => "beat-7k",
        KeyMode::K8 => "generic-8keys",
        KeyMode::K9 => "popn-9k",
        KeyMode::K10 => "beat-10k",
        KeyMode::K14 => "beat-14k",
        KeyMode::K24 => "keyboard-24k",
        KeyMode::K48 => "keyboard-24k-double",
    }
}

/// The BMSON `x` of the four keys the notes go through: the first four that
/// are not a scratch or a wheel, on the 1P side.
pub fn note_columns(mode: KeyMode) -> [u64; 4] {
    match mode {
        KeyMode::K24 | KeyMode::K48 => {
            let mut keys = mode
                .active_lanes()
                .iter()
                .enumerate()
                .filter(|(_, lane)| !lane.is_scratch_or_wheel())
                .map(|(index, _)| index as u64 + 1);
            std::array::from_fn(|_| keys.next().unwrap_or(1))
        }
        _ => [1, 2, 3, 4],
    }
}

/// A chart with a background click and a silent note on every beat. The notes
/// go through [`note_columns`] in turn.
pub fn check_bmson(mode: KeyMode) -> String {
    let columns = note_columns(mode);
    let notes: Vec<_> = (FIRST_BEAT..=LAST_BEAT)
        .map(|beat| {
            let x = columns[(beat % 4) as usize];
            serde_json::json!({ "x": x, "y": beat * RESOLUTION, "l": 0, "c": false })
        })
        .collect();
    let clicks: Vec<_> = (FIRST_BEAT..=LAST_BEAT)
        .map(|beat| serde_json::json!({ "x": 0, "y": beat * RESOLUTION, "l": 0, "c": false }))
        .collect();
    let chart = serde_json::json!({
        "version": "1.0.0",
        "info": {
            "title": "Judge timing check",
            "artist": "",
            "genre": "",
            "mode_hint": mode_hint(mode),
            "level": 0,
            "init_bpm": BPM,
            "resolution": RESOLUTION,
        },
        "sound_channels": [
            { "name": CLICK_FILE, "notes": clicks },
            { "name": SILENT_FILE, "notes": notes },
        ],
    });
    chart.to_string()
}

/// The clicks that may sound or wait in the audio engine at `now`. It holds them
/// for 100 ms ahead; the margin covers the age of the time. Each click is a sound
/// of its own.
pub fn clicks_near(clicks: &[SoundEvent], now: TimeUs) -> &[SoundEvent] {
    const MARGIN_US: i64 = 300_000;
    let from = clicks.partition_point(|click| click.time.0 < now.0 - MARGIN_US);
    let to = clicks.partition_point(|click| click.time.0 <= now.0 + MARGIN_US);
    &clicks[from..to]
}

/// A 40 ms decaying sine that starts at full attack.
fn click_sample(sample_rate: u32, hz: f32) -> DecodedSample {
    let frames = (0..sample_rate * 40 / 1000)
        .map(|frame| {
            let seconds = frame as f32 / sample_rate as f32;
            0.6 * (-seconds / 0.008).exp() * (std::f32::consts::TAU * hz * seconds).sin()
        })
        .collect();
    DecodedSample { channels: 1, sample_rate, frames }
}

/// 16-bit mono PCM.
fn wav_bytes(sample: &DecodedSample) -> Vec<u8> {
    let data_len = sample.frames.len() as u32 * 2;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&sample.sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample.sample_rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for &frame in &sample.frames {
        let value = (frame.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// The folder of this process.
pub fn temp_dir() -> PathBuf {
    std::env::temp_dir().join(format!("{DIR_PREFIX}{}", std::process::id()))
}

/// A symbolic link or, on Windows, any other reparse point such as a junction.
fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

fn metadata_if_present(path: &Path) -> io::Result<Option<std::fs::Metadata>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Removes the files a check writes and then the folder, if nothing else is in
/// it. Links are left alone.
pub fn remove_chart_dir(dir: &Path) -> io::Result<()> {
    let Some(metadata) = metadata_if_present(dir)? else { return Ok(()) };
    if is_link(&metadata) || !metadata.is_dir() {
        return Ok(());
    }
    for name in [CHART_FILE, CLICK_FILE, SILENT_FILE] {
        let path = dir.join(name);
        if metadata_if_present(&path)?.is_some_and(|file| !is_link(&file) && file.is_file()) {
            std::fs::remove_file(path)?;
        }
    }
    std::fs::remove_dir(dir)
}

/// Removes the folders of checks whose process ended without doing so.
pub fn remove_stale_dirs(root: &Path, own_pid: u32, is_running: impl Fn(u32) -> bool) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|name| name.strip_prefix(DIR_PREFIX))
            .filter(|pid| pid.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != own_pid
            && !is_running(pid)
            && let Err(error) = remove_chart_dir(&entry.path())
        {
            tracing::debug!(%error, pid, "failed to remove old judge timing check files");
        }
    }
}

/// A folder that could not be removed yet, for instance while a file is open.
#[derive(Debug)]
pub struct Leftover {
    dir: PathBuf,
    attempts: u8,
    next: Instant,
}

impl Leftover {
    /// Removes `dir`, or returns what is needed to try again.
    pub fn remove(dir: PathBuf, now: Instant) -> Option<Self> {
        Self { dir, attempts: 0, next: now }.retry(now)
    }

    /// `None` once the folder is gone or the attempts are used up.
    pub fn retry(mut self, now: Instant) -> Option<Self> {
        if now < self.next {
            return Some(self);
        }
        let Err(error) = remove_chart_dir(&self.dir) else { return None };
        tracing::debug!(%error, "failed to remove the judge timing check files");
        self.attempts += 1;
        self.next = now + RETRY_AFTER;
        (self.attempts <= RETRIES).then_some(self)
    }
}

/// Writes the chart and its sound into `dir` and returns the chart path.
pub fn write_chart(dir: &Path, mode: KeyMode) -> io::Result<PathBuf> {
    if metadata_if_present(dir)?.is_some_and(|metadata| is_link(&metadata)) {
        return Err(io::Error::other("the check folder is a link"));
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(CLICK_FILE), wav_bytes(&click_sample(CLICK_RATE, CLICK_HZ)))?;
    let silence = DecodedSample { channels: 1, sample_rate: CLICK_RATE, frames: vec![0.0] };
    std::fs::write(dir.join(SILENT_FILE), wav_bytes(&silence))?;
    let path = dir.join(CHART_FILE);
    std::fs::write(&path, check_bmson(mode))?;
    Ok(path)
}

pub fn clamp_offset_us(offset_us: i64) -> i64 {
    offset_us.clamp(-OFFSET_LIMIT_US, OFFSET_LIMIT_US)
}

pub fn at_offset_limit(offset_us: i64) -> bool {
    offset_us.abs() >= OFFSET_LIMIT_US
}

#[cfg(test)]
mod tests;
