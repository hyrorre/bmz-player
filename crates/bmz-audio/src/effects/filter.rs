use super::{Effect, Frame};
use biquad::{Biquad, Coefficients, DirectForm1, Type};

// DF1 retains input/output history when the user changes the coefficients.
pub(super) struct Filter {
    channels: [DirectForm1<f64>; 2],
    quiet: [bool; 2],
}

impl Default for Filter {
    fn default() -> Self {
        let identity = Coefficients { a1: 0., a2: 0., b0: 1., b1: 0., b2: 0. };
        Self { channels: [DirectForm1::new(identity); 2], quiet: [false; 2] }
    }
}

impl Filter {
    pub fn peak(&mut self, hz: f32, rate: f32, db: f32) {
        self.update(Type::PeakingEQ(f64::from(db)), hz, rate, 1.05);
    }

    pub fn cut(&mut self, mode: Effect, rate: f32, freq: f32, q: f32) {
        let (kind, hz) = if mode == Effect::HighPass {
            (Type::HighPass, 20. * 500f32.powf(freq))
        } else {
            (Type::LowPass, 100. * 200f32.powf(freq))
        };
        self.update(kind, hz, rate, 0.707 * 10f64.powf(f64::from(q)));
    }

    fn update(&mut self, kind: Type<f64>, hz: f32, rate: f32, q: f64) {
        // The crate normalizes frequency to Nyquist. Keep BMZ's 45% limit.
        let normalized = (2. * f64::from(hz) / f64::from(rate)).min(0.9);
        if let Ok(coefficients) = Coefficients::from_normalized_params(kind, normalized, q) {
            for channel in &mut self.channels {
                channel.update_coefficients(coefficients);
            }
        }
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        // Only the last two frames can contribute to the next EQ block's
        // history. Keep the silence checks out of the main loop.
        let frames = samples.as_chunks_mut::<2>().0;
        let (body, tail) = frames.split_at_mut(frames.len().saturating_sub(2));
        if !body.is_empty() {
            self.quiet = [false; 2];
            for frame in body {
                *frame = std::array::from_fn(|i| self.channels[i].run(f64::from(frame[i])) as f32);
            }
        }
        for frame in tail {
            *frame = self.run(*frame);
        }
    }

    pub fn run(&mut self, pair: Frame) -> Frame {
        std::array::from_fn(|i| {
            let y = self.channels[i].run(f64::from(pair[i]));
            // DF1 has two samples of history. Clear only after both have
            // decayed, so a zero crossing alone cannot truncate a tail.
            let quiet = pair[i] == 0. && y.abs() < 1e-25;
            if quiet && self.quiet[i] && y != 0. {
                self.channels[i].reset_state();
            }
            self.quiet[i] = quiet;
            y as f32
        })
    }
}
