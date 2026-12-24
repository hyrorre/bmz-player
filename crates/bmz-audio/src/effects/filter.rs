use super::{Effect, Frame, TAU};

/// Normalized biquad coefficients; transposed direct form II.
#[derive(Default)]
pub(super) struct Filter {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}
impl Filter {
    pub fn peak(&mut self, hz: f32, rate: f32, db: f32) {
        let (sin, cos) = (f64::from(TAU * hz / rate)).sin_cos();
        let alpha = sin / (2. * 1.05);
        let amp = 10f64.powf(f64::from(db) / 40.);
        let norm = 1. / (1. + alpha / amp);
        self.b = [1. + alpha * amp, -2. * cos, 1. - alpha * amp].map(|v| v * norm);
        self.a = [-2. * cos * norm, (1. - alpha / amp) * norm];
    }
    pub fn cut(&mut self, mode: Effect, rate: f32, freq: f32, q: f32) {
        let high = mode == Effect::HighPass;
        let hz = if high { 20. * 500f32.powf(freq) } else { 100. * 200f32.powf(freq) };
        let (sin, cos) = f64::from(TAU * (hz / rate).min(0.45)).sin_cos();
        let alpha = sin / (1.42 * 10f64.powf(f64::from(q)));
        let norm = 1. / (1. + alpha);
        let sign = if high { -1. } else { 1. };
        let k = (1. - sign * cos) * 0.5 * norm;
        self.b = [k, 2. * sign * k, k];
        self.a = [-2. * cos * norm, (1. - alpha) * norm];
    }
    pub fn run(&mut self, mut pair: Frame) -> Frame {
        for (v, z) in pair.iter_mut().zip(&mut self.z) {
            let x = f64::from(*v);
            let y = self.b[0] * x + z[0];
            z[0] = self.b[1] * x - self.a[0] * y + z[1];
            z[1] = self.b[2] * x - self.a[1] * y;
            *v = y as f32;
        }
        pair
    }
}
