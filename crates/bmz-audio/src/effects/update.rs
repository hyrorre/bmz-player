use super::{Bus, Effect, MixerSettings, OutputEffects};
use freeverb::Freeverb;

/// Single-writer mailbox. Freeverb has no reset, so each activation or bus
/// change gets fresh delay lines made at the actual device rate. Only pointers
/// change hands in the callback, including when an earlier edit is superseded.
#[derive(Default)]
pub(crate) struct MixerUpdate {
    pub settings: MixerSettings,
    pending_rate: Option<u32>,
    reverbs: [Option<Box<Freeverb<f32>>>; 3],
}

fn reverb_bus(settings: &MixerSettings, index: usize) -> Option<Bus> {
    let slot = settings.slots[index];
    (!settings.bypass && slot.enabled && slot.effect == Effect::Reverb).then_some(slot.target)
}

impl MixerUpdate {
    pub fn new(rate: u32, previous: MixerSettings, settings: MixerSettings) -> Self {
        let reverbs = std::array::from_fn(|i| {
            let bus = reverb_bus(&settings, i)?;
            if reverb_bus(&previous, i) == Some(bus) {
                return None;
            }
            // Default wet gain is unity, dry is zero, damping is 0.2.
            // The shortest line is 225 samples at 44.1 kHz; avoid empty
            // delay lines even for an out-of-range device rate.
            Some(Box::new(Freeverb::new(rate.max(200) as usize)))
        });
        Self { settings, pending_rate: Some(rate), reverbs }
    }

    /// Leave superseded or retired allocations in the caller's update so
    /// they are freed after releasing the output command lock.
    pub fn publish(&mut self, update: &mut Self) {
        self.settings = update.settings;
        self.pending_rate = update.pending_rate;
        for (queued, fresh) in self.reverbs.iter_mut().zip(&mut update.reverbs) {
            if fresh.is_some() {
                std::mem::swap(queued, fresh);
            }
        }
    }

    pub fn apply(&mut self, output: &mut OutputEffects) {
        let Some(rate) = self.pending_rate.take() else { return };
        for (i, slot) in output.slots.iter_mut().enumerate() {
            let bus = reverb_bus(&self.settings, i);
            if bus.is_some() && bus != reverb_bus(&output.settings, i) {
                std::mem::swap(&mut slot.next_reverb, &mut self.reverbs[i]);
            }
        }
        output.rate = rate;
        output.settings = self.settings;
    }
}
