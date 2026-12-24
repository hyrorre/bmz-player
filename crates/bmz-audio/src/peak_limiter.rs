/// Stereo-linked limiter. Each chart playback or prepared music source has
/// independent state. No lookahead, buffering or block-dependent gain.
#[derive(Debug, Default)]
pub(crate) struct StereoPeakLimiter {
    reduction: f32,
}

impl StereoPeakLimiter {
    // Leave room for inter-sample peaks without oversampling or adding latency.
    // Reconstructed peaks can still exceed the sample ceiling.
    pub(crate) const CEILING_DBFS: f32 = -2.0;
    pub(crate) const CEILING: f32 = 0.794_328_2;
    const RELEASE_SECONDS: f32 = 0.025;

    pub(crate) fn process(&mut self, output: &mut [f32], rate: u32) {
        let decay = Self::decay(rate);
        for [left, right] in output.as_chunks_mut::<2>().0 {
            let peak = left.abs().max(right.abs());
            if self.reduction == 0.0 && peak <= Self::CEILING {
                continue;
            }
            let gain = self.gain(peak, decay);
            *left *= gain;
            *right *= gain;
        }
    }

    /// A split chart still has a single linked normalization envelope.
    pub(crate) fn process_buses(
        &mut self,
        master: &mut [f32],
        buses: &mut crate::buses::Buses,
        rate: u32,
    ) {
        let decay = Self::decay(rate);
        for ((m, k), b) in master
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(buses.key.as_chunks_mut::<2>().0)
            .zip(buses.bgm.as_chunks_mut::<2>().0)
        {
            let gain = self.gain((m[0] + k[0] + b[0]).abs().max((m[1] + k[1] + b[1]).abs()), decay);
            for s in m.iter_mut().chain(k).chain(b) {
                *s *= gain;
            }
        }
    }

    pub(crate) fn process_mono(&mut self, output: &mut [f32], rate: u32) {
        let decay = Self::decay(rate);
        for value in output {
            *value *= self.gain(value.abs(), decay);
        }
    }

    fn decay(rate: u32) -> f32 {
        1.0 - 1.0 / (Self::RELEASE_SECONDS * rate as f32).max(1.0)
    }

    #[inline]
    fn gain(&mut self, peak: f32, decay: f32) -> f32 {
        let mut gain = 1.0 - self.reduction;
        if peak * gain > Self::CEILING {
            gain = Self::CEILING / peak;
            self.reduction = 1.0 - gain;
        }
        self.reduction *= decay;
        if self.reduction < 1.0e-6 {
            self.reduction = 0.0;
        }
        gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_linked_reduction_recovers_by_elapsed_time_across_buffers() {
        let ceiling = 10.0f32.powf(StereoPeakLimiter::CEILING_DBFS / 20.0);
        for rate in [44_100, 48_000, 96_000] {
            let release_frames = rate as usize / 40;
            let mut pcm = vec![0.25; 2 * (release_frames * 16 + 2)];
            pcm[2..4].copy_from_slice(&[ceiling, -2.0 * ceiling]);
            let mut split = pcm.clone();
            StereoPeakLimiter::default().process(&mut pcm, rate);
            let mut limiter = StereoPeakLimiter::default();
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
