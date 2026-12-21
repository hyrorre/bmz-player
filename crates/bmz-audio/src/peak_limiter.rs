/// Stereo-linked chart limiter. No lookahead, buffering or block-dependent gain.
/// State belongs to one playback, never to the shared sample bank.
#[derive(Debug, Default)]
pub(crate) struct ChartPeakLimiter {
    reduction: f32,
}

impl ChartPeakLimiter {
    // Leave room for inter-sample peaks without oversampling or adding latency.
    // Reconstructed peaks can still exceed the sample ceiling.
    pub(crate) const CEILING_DBFS: f32 = -2.0;
    const CEILING: f32 = 0.794_328_2;
    const RELEASE_SECONDS: f32 = 0.025;

    pub(crate) fn process(&mut self, output: &mut [f32], rate: u32) {
        let decay = 1.0 - 1.0 / (Self::RELEASE_SECONDS * rate as f32).max(1.0);
        for [left, right] in output.as_chunks_mut::<2>().0 {
            let peak = left.abs().max(right.abs());
            if self.reduction == 0.0 && peak <= Self::CEILING {
                continue;
            }
            let mut gain = 1.0 - self.reduction;
            if peak * gain > Self::CEILING {
                gain = Self::CEILING / peak;
                self.reduction = 1.0 - gain;
            }
            *left *= gain;
            *right *= gain;
            self.reduction *= decay;
            if self.reduction < 1.0e-6 {
                self.reduction = 0.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_linked_reduction_recovers_by_elapsed_time_across_buffers() {
        let ceiling = 10.0f32.powf(ChartPeakLimiter::CEILING_DBFS / 20.0);
        for rate in [44_100, 48_000, 96_000] {
            let release_frames = rate as usize / 40;
            let mut pcm = vec![0.25; 2 * (release_frames * 16 + 2)];
            pcm[2..4].copy_from_slice(&[ceiling, -2.0 * ceiling]);
            let mut split = pcm.clone();
            ChartPeakLimiter::default().process(&mut pcm, rate);
            let mut limiter = ChartPeakLimiter::default();
            for chunk in split.chunks_mut(64 * 2) {
                limiter.process(chunk, rate);
            }
            assert_eq!(split, pcm);
            assert_eq!(&pcm[..2], &[0.25; 2]);
            assert!((pcm[2] - 0.5 * ceiling).abs() < 1e-6);
            assert!((pcm[3] + ceiling).abs() < 1e-6);
            assert!(pcm.iter().all(|v| v.abs() <= ceiling + 1e-6));
            assert!(
                (pcm[2 * (release_frames + 1)] - 0.25 * (1.0 - 0.5 / std::f32::consts::E)).abs()
                    < 0.001
            );
            assert_eq!(pcm.last(), Some(&0.25));
        }
    }
}
