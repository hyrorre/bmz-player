use bmz_core::audio_mixer::Bus;

/// Split only while a channel effect is running. MASTER-only sources retain
/// their ordinary summation order, including when the whole mixer is off.
pub(crate) struct Buses {
    pub key: Vec<f32>,
    pub bgm: Vec<f32>,
}
impl Buses {
    pub fn new(samples: usize) -> Self {
        Self { key: vec![0.; samples], bgm: vec![0.; samples] }
    }
    pub fn clear(&mut self, samples: usize) {
        for bus in [&mut self.key, &mut self.bgm] {
            bus.resize(samples, 0.);
            bus.fill(0.);
        }
    }
    pub fn add(&mut self, source: &Self) {
        for (a, b) in
            self.key.iter_mut().chain(&mut self.bgm).zip(source.key.iter().chain(&source.bgm))
        {
            *a += b;
        }
    }
    pub fn samples<'a>(&'a mut self, master: &'a mut [f32], bus: Bus) -> &'a mut [f32] {
        match bus {
            Bus::Master => master,
            Bus::Key => &mut self.key,
            Bus::Bgm => &mut self.bgm,
        }
    }
}
