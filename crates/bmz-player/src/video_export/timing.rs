//! Wall-clock phases of one export attempt. The summary goes to stderr so
//! performance comparisons can separate fixed costs from per-frame work.
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct ExportTiming {
    pub device: Duration,
    pub encoder: Duration,
    pub skin: Duration,
    pub media_load: Duration,
    pub setup: Duration,
    pub simulate: Duration,
    pub media: Duration,
    pub render: Duration,
    pub capture: Duration,
    pub frames: Duration,
    pub finish: Duration,
}

impl ExportTiming {
    pub fn measure<T>(slot: &mut Duration, run: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let value = run();
        *slot += started.elapsed();
        value
    }

    pub fn summary(&self) -> String {
        let s = |duration: Duration| duration.as_secs_f64();
        format!(
            "Export timing: setup {:.3}s (device {:.3}s, encoder {:.3}s, skin {:.3}s, media {:.3}s) \
             | rendering {:.3}s (simulate {:.3}s, media {:.3}s, render {:.3}s, capture {:.3}s) \
             | finish {:.3}s",
            s(self.setup),
            s(self.device),
            s(self.encoder),
            s(self.skin),
            s(self.media_load),
            s(self.frames),
            s(self.simulate),
            s(self.media),
            s(self.render),
            s(self.capture),
            s(self.finish),
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn summary_is_not_parsed_as_a_progress_line() {
        let summary = super::ExportTiming::default().summary();
        assert!(!summary.contains(" frames | "), "{summary}");
    }
}
