pub mod backend;
mod buses;
pub mod command;
mod decode_limits;
mod effects;
pub mod engine;
pub mod ffmpeg_loader;
pub mod loader;
pub mod loudness;
pub mod mixer;
mod peak_limiter;
pub mod sample;
pub mod sample_cache;
pub mod spectrum;
mod stretch;

pub use bmz_audio_contract::{clock, queue};

/// Test-only counterpart of the contract's test-only `OutputBufferTime::for_frames`.
#[cfg(test)]
pub(crate) fn output_buffer_time(
    start: std::time::Instant,
    frames: usize,
    rate: u32,
) -> clock::OutputBufferTime {
    clock::OutputBufferTime {
        start,
        end: start + std::time::Duration::from_secs_f64(frames as f64 / f64::from(rate)),
    }
}
