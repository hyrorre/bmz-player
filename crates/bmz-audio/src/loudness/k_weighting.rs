//! BS.1770 K-weighting for offline stereo analysis. The filter state
//! follows the mix across voices, mix chunks and 100 ms energy blocks.

use std::f64::consts::PI;

struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z1: [f64; 2],
    z2: [f64; 2],
}

impl Biquad {
    fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Self { b, a, z1: [0.0; 2], z2: [0.0; 2] }
    }

    #[inline]
    fn filter(&mut self, x: f64, channel: usize) -> f64 {
        let y = self.b[0] * x + self.z1[channel];
        self.z1[channel] = self.b[1] * x - self.a[0] * y + self.z2[channel];
        self.z2[channel] = self.b[2] * x - self.a[1] * y;
        y
    }

    fn flush_tail(&mut self) {
        // Avoid subnormal arithmetic during extended silence.
        for z in self.z1.iter_mut().chain(&mut self.z2) {
            if z.abs() < 1e-30 {
                *z = 0.0;
            }
        }
    }
}

pub(super) struct KWeighting {
    shelf: Biquad,
    high_pass: Biquad,
}

impl KWeighting {
    pub(super) fn new(sample_rate: u32) -> Self {
        // Adapt the BS.1770-5 Annex 1 coefficients to the actual mix rate
        // (same parameterization as FFmpeg's ebur128). The RLB high-pass
        // numerator is deliberately independent of the sample rate.
        let rate = f64::from(sample_rate);
        let shelf_hz = 1681.974450955533;
        if rate <= 2.0 * shelf_hz {
            // The shelving corner is above Nyquist at synthetic test rates.
            let unity = || Biquad::new([1.0, 0.0, 0.0], [0.0, 0.0]);
            return Self { shelf: unity(), high_pass: unity() };
        }
        let k = (PI * shelf_hz / rate).tan();
        let r = k / 0.7071752369554196;
        let vh = 10.0_f64.powf(3.999843853973347 / 20.0);
        let vb = vh.powf(0.4996667741545416);
        let d = 1.0 + r + k * k;
        let shelf = Biquad::new(
            [(vh + vb * r + k * k) / d, 2.0 * (k * k - vh) / d, (vh - vb * r + k * k) / d],
            [2.0 * (k * k - 1.0) / d, (1.0 - r + k * k) / d],
        );
        let k = (PI * 38.13547087602444 / rate).tan();
        let r = k / 0.5003270373238773;
        let d = 1.0 + r + k * k;
        let high_pass =
            Biquad::new([1.0, -2.0, 1.0], [2.0 * (k * k - 1.0) / d, (1.0 - r + k * k) / d]);
        Self { shelf, high_pass }
    }

    pub(super) fn energy(&mut self, frames: impl Iterator<Item = [f32; 2]>, peak: &mut f32) -> f64 {
        let mut sum = 0.0;
        let mut raw_peak = *peak;
        for [left, right] in frames {
            raw_peak = raw_peak.max(left.abs()).max(right.abs());
            let l = self.high_pass.filter(self.shelf.filter(f64::from(left), 0), 0);
            let r = self.high_pass.filter(self.shelf.filter(f64::from(right), 1), 1);
            sum += l * l + r * r;
        }
        self.shelf.flush_tail();
        self.high_pass.flush_tail();
        *peak = raw_peak;
        sum
    }
}
