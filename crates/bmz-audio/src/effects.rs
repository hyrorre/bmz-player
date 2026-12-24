//! Realtime stereo effects. Delay storage belongs to the stream and is never
//! allocated, freed or bulk-cleared on a parameter change.
use crate::buses::Buses;
use bmz_core::audio_mixer::{Bus, Effect, FREQUENCIES, MixerSettings, Slot};
use std::f32::consts::TAU;

mod filter;
mod update;
pub(crate) use update::MixerUpdate;
#[cfg(test)]
mod tests;
use filter::Filter;
type Frame = [f32; 2];

pub(crate) struct OutputEffects {
    pub settings: MixerSettings,
    pub rate: u32,
    slots: [Processor; 3],
    eq: [Filter; 7],
    gain: [f32; 7],
    reduction: f32,
    pub total: Buses,
    pub source: Buses,
}
impl OutputEffects {
    pub fn new(max_rate: u32, samples: usize) -> Self {
        Self {
            settings: MixerSettings::default(),
            rate: 48000,
            slots: std::array::from_fn(|_| Processor::new(max_rate)),
            eq: Default::default(),
            gain: [0.; 7],
            reduction: 0.,
            total: Buses::new(samples),
            source: Buses::new(samples),
        }
    }

    pub fn begin(&mut self, len: usize) -> bool {
        let mut split = false;
        for (fx, slot) in self.slots.iter_mut().zip(self.settings.slots) {
            fx.prepare(slot, self.settings.bypass);
            split |= fx.mode != Effect::None && fx.bus != Bus::Master;
        }
        if split {
            self.total.clear(len);
        }
        split
    }

    pub fn process(&mut self, master: &mut [f32], split: bool) {
        let rate = self.rate.max(1) as f32;
        let active = self.settings.active()
            || self.slots.iter().any(|s| s.mode != Effect::None)
            || self.gain != [0.; 7];
        if !active && self.reduction == 0. {
            return;
        }
        // A single invalid input must not poison filter state or delay feedback.
        let sanitize = |samples: &mut [f32]| {
            for s in samples {
                if !s.is_finite() {
                    *s = 0.;
                } else {
                    // Leave 120 dB of headroom while keeping even malformed
                    // finite samples from overflowing a feedback path.
                    *s = s.clamp(-1e6, 1e6);
                }
            }
        };
        sanitize(master);
        if split {
            sanitize(&mut self.total.key);
            sanitize(&mut self.total.bgm);
            for fx in &mut self.slots {
                if fx.bus != Bus::Master {
                    fx.process(self.total.samples(master, fx.bus), rate);
                }
            }
            for ((s, k), b) in master.iter_mut().zip(&self.total.key).zip(&self.total.bgm) {
                *s += k + b;
            }
        }
        for fx in &mut self.slots {
            if fx.bus == Bus::Master {
                fx.process(master, rate);
            }
        }
        let enabled = self.settings.eq_enabled && !self.settings.bypass;
        for (i, band) in self.eq.iter_mut().enumerate() {
            let freq = FREQUENCIES[i] as f32;
            let target =
                if enabled && freq < rate * 0.45 { self.settings.gains[i] as f32 } else { 0. };
            let gain = &mut self.gain[i];
            if *gain == 0. && target == 0. {
                continue;
            }
            for chunk in master.chunks_mut(32) {
                if *gain != target {
                    let step = chunk.len() as f32 * 120. / rate;
                    *gain += (target - *gain).clamp(-step, step);
                    if *gain == 0. && target == 0. {
                        *band = Filter::default();
                        break;
                    }
                    band.peak(freq, rate, *gain);
                }
                band.process(chunk);
            }
        }
        // Stereo linked, zero lookahead. Release the residual attenuation
        // before returning to the unmodified, unlimited dry path.
        let release = 1. - 1. / (rate * 0.15).max(1.);
        for [l, r] in master.as_chunks_mut::<2>().0 {
            let peak = l.abs().max(r.abs());
            if active && peak * (1. - self.reduction) > 0.98 {
                self.reduction = 1. - 0.98 / peak;
            }
            if self.reduction > 0. {
                *l *= 1. - self.reduction;
                *r *= 1. - self.reduction;
                self.reduction *= release;
                if self.reduction < 1e-6 {
                    self.reduction = 0.;
                }
            }
        }
    }
}

// Read only samples written since the last type or bus change.
struct Delay {
    ring: Vec<Frame>,
    pos: usize,
    valid: usize,
}
impl Delay {
    fn new(len: usize) -> Self {
        Self { ring: vec![[0.; 2]; len.max(4)], pos: 0, valid: 0 }
    }
    fn read(&self, n: usize) -> Frame {
        if n > self.valid {
            return [0.; 2];
        }
        self.ring[(self.pos + self.ring.len() - n) % self.ring.len()]
    }
    fn tap(&self, delay: f32) -> Frame {
        let d = delay.clamp(1., (self.ring.len() - 1) as f32);
        let n = d as usize;
        let f = d - n as f32;
        let a = self.read(n);
        let b = self.read(n + 1);
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * f)
    }
    fn push(&mut self, s: Frame) {
        self.ring[self.pos] = s;
        self.pos = (self.pos + 1) % self.ring.len();
        self.valid = (self.valid + 1).min(self.ring.len());
    }
}

struct Processor {
    mode: Effect,
    bus: Bus,
    desired: Slot,
    fade: f32,
    params: [f32; 2],
    phase: f32,
    delay: Delay,
    filter: Filter,
    reverb: Option<Box<freeverb::Freeverb<f32>>>,
    next_reverb: Option<Box<freeverb::Freeverb<f32>>>,
}
impl Processor {
    fn new(rate: u32) -> Self {
        Self {
            mode: Effect::None,
            bus: Bus::Master,
            desired: Slot::default(),
            fade: 0.,
            params: [0.; 2],
            phase: 0.,
            delay: Delay::new(rate as usize + 2),
            filter: Filter::default(),
            reverb: None,
            next_reverb: None,
        }
    }
    fn prepare(&mut self, mut s: Slot, bypass: bool) {
        s.enabled &= !bypass;
        self.desired = s;
        if self.fade == 0. {
            if (self.mode != Effect::Reverb || self.bus != s.target)
                && s.active()
                && s.effect == Effect::Reverb
            {
                // The old instance stays alive until a later control-thread update.
                std::mem::swap(&mut self.reverb, &mut self.next_reverb);
            }
            self.mode = if s.active() { s.effect } else { Effect::None };
            self.bus = s.target;
            self.params = s.params.map(|v| v as f32 * 0.01);
            self.phase = 0.;
            self.delay.valid = 0;
            self.filter = Filter::default();
        }
    }
    fn process(&mut self, samples: &mut [f32], rate: f32) {
        if self.mode == Effect::None {
            return;
        }
        let on = self.desired.active()
            && self.desired.effect == self.mode
            && self.desired.target == self.bus;
        let step = 1. / (0.02 * rate);
        let target = if on { self.desired.params.map(|v| v as f32 * 0.01) } else { self.params };
        let smooth = 1. / (0.05 * rate).max(1.);
        for block in samples.chunks_mut(64) {
            let [a, b] = self.params;
            let speed = match self.mode {
                Effect::Reverb => {
                    if let Some(reverb) = &mut self.reverb {
                        reverb.set_room_size(a);
                    }
                    0.
                }
                Effect::LowPass | Effect::HighPass => {
                    self.filter.cut(self.mode, rate, a, b);
                    0.
                }
                Effect::Flanger => 0.05 * 40f32.powf(b) / rate,
                Effect::Chorus => 0.1 * 40f32.powf(b) / rate,
                Effect::Distortion => 10f32.powf(1.5 * a),
                _ => 0.,
            };
            for pair in block.as_chunks_mut::<2>().0 {
                self.fade =
                    if on { (self.fade + step).min(1.) } else { (self.fade - step).max(0.) };
                if self.fade == 0. {
                    self.mode = Effect::None;
                    return;
                }
                for (p, t) in self.params.iter_mut().zip(target) {
                    let next = *p + (t - *p) * smooth;
                    *p = if next == *p || (t - next).abs() < 1e-6 { t } else { next };
                }
                let [a, b] = self.params;
                let dry = *pair;
                let wet = match self.mode {
                    Effect::None => dry,
                    Effect::LowPass | Effect::HighPass => self.filter.run(dry),
                    Effect::Distortion => dry.map(|s| s + ((s * speed).tanh() - s) * b),
                    Effect::Delay => {
                        let echo = self.delay.tap(rate * (0.01 + 0.99 * a));
                        self.delay.push(std::array::from_fn(|i| dry[i] + echo[i] * b * 0.9));
                        std::array::from_fn(|i| dry[i] + 0.5 * echo[i])
                    }
                    Effect::Chorus | Effect::Flanger => {
                        let chorus = self.mode == Effect::Chorus;
                        let offset = (if chorus { 0.015 } else { 0.001 })
                            + a * (if chorus { 0.01 } else { 0.005 });
                        let depth =
                            a * (if chorus { 0.01 } else { 0.005 }) * (self.phase * TAU).sin();
                        self.phase = (self.phase + speed).fract();
                        let echo = [
                            self.delay.tap(rate * (offset + depth))[0],
                            self.delay.tap(rate * (offset - depth))[1],
                        ];
                        self.delay.push(if chorus {
                            dry
                        } else {
                            std::array::from_fn(|i| dry[i] + 0.45 * echo[i])
                        });
                        std::array::from_fn(|i| dry[i] * 0.75 + echo[i] * 0.5)
                    }
                    Effect::Reverb => {
                        let Some(reverb) = &mut self.reverb else { continue };
                        // Freeverb sums L+R internally. A tiny DC bias keeps
                        // its private feedback lines out of subnormal arithmetic
                        // even after long silence. Suppress it in the wet return.
                        let (left, right) = reverb.tick((dry[0] + dry[1], 1e-24));
                        let wet = [left, right].map(|v| if v.abs() < 1e-18 { 0. } else { v * b });
                        [dry[0] + wet[0], dry[1] + wet[1]]
                    }
                };
                for i in 0..2 {
                    pair[i] = dry[i] + self.fade * (wet[i] - dry[i]);
                }
            }
        }
    }
}
