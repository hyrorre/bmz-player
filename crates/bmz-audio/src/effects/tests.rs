use super::*;

fn slot(effect: Effect, target: Bus) -> Slot {
    Slot { effect, enabled: true, target, params: [20, 65] }
}

fn master(fx: &mut OutputEffects, pcm: &mut [f32]) {
    assert!(!fx.begin(pcm.len()));
    fx.process(pcm, false);
}

#[test]
fn disabled_flat_and_bypassed_leave_pcm_untouched() {
    let mut fx = OutputEffects::new(48000, 0);
    let samples = [0., -0., 1.25, -1.5, 0.3, -0.2];
    for settings in [
        MixerSettings::default(),
        MixerSettings { eq_enabled: true, ..Default::default() },
        MixerSettings {
            bypass: true,
            eq_enabled: true,
            gains: [12; 7],
            slots: [slot(Effect::Reverb, Bus::Key); 3],
        },
    ] {
        fx.settings = settings;
        let mut out = samples;
        master(&mut fx, &mut out);
        assert_eq!(out.map(f32::to_bits), samples.map(f32::to_bits));
    }
}

#[test]
fn invalid_input_does_not_poison_filter_history() {
    let mut fx = OutputEffects::new(48000, 0);
    fx.settings.slots[0] = slot(Effect::LowPass, Bus::Master);
    master(&mut fx, &mut [f32::NAN, f32::INFINITY]);
    let mut out = [0.1; 128];
    master(&mut fx, &mut out);
    assert!(out.iter().all(|s| s.is_finite() && *s > 0.));
}

#[test]
fn all_effects_change_the_signal_and_stay_bounded() {
    for rate in [44100, 48000, 96000] {
        let mut fx = OutputEffects::new(rate, 0);
        fx.rate = rate;
        for kind in Effect::ALL.into_iter().skip(1) {
            fx.settings.slots = [slot(kind, Bus::Master); 3];
            master(&mut fx, &mut vec![0.; rate as usize / 10]);
            let mut impulse = vec![0.; rate as usize];
            impulse[0] = 0.15;
            impulse[1] = -0.25;
            let dry = impulse.clone();
            master(&mut fx, &mut impulse);
            assert_ne!(impulse, dry, "{kind:?}");
            assert!(impulse.iter().all(|s| s.is_finite() && s.abs() <= 0.981));
            fx.settings.slots[0].params = [100; 2];
            master(&mut fx, &mut impulse);
            assert!(impulse.iter().all(|s| s.is_finite() && s.abs() <= 0.981));
            fx.settings.slots = [Slot::default(); 3];
            master(&mut fx, &mut vec![0.; rate as usize / 10]);
        }
    }
}

#[test]
fn effects_follow_their_bus_and_switch_without_reusing_history() {
    let mut fx = OutputEffects::new(48000, 0);
    fx.settings.slots[0] = slot(Effect::Distortion, Bus::Key);
    for bus in [Bus::Key, Bus::Bgm] {
        fx.settings.slots[0].target = bus;
        for _ in 0..2 {
            let mut buffer = [0.; 4096];
            let split = fx.begin(buffer.len());
            fx.process(&mut buffer, split);
        }
        assert!(fx.begin(2));
        fx.total.key[0] = 0.1;
        fx.total.bgm[1] = 0.1;
        let mut pcm = [0.; 2];
        fx.process(&mut pcm, true);
        let channel = usize::from(bus == Bus::Bgm);
        assert!(pcm[channel] > 0.1);
        assert_eq!(pcm[1 - channel], 0.1);
    }
    fx.settings.bypass = true;
    let mut out = [0.; 4096];
    let split = fx.begin(out.len());
    fx.process(&mut out, split);
    assert!(!fx.begin(2));
}
#[test]
fn equalizer_boosts_and_cuts_and_output_limiter_links_channels() {
    let mut fx = OutputEffects::new(48000, 0);
    fx.settings.eq_enabled = true;
    for gain in [6, -6, 0] {
        fx.settings.gains[3] = gain;
        master(&mut fx, &mut vec![0.; 12000]);
        let mut impulse = [0.; 2048];
        impulse[0] = 0.25;
        master(&mut fx, &mut impulse);
        let magnitude: f32 = impulse
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .map(|(i, p)| p[0] * (TAU * i as f32 / 48.).cos())
            .sum();
        assert!((magnitude - 0.25 * 10f32.powf(gain as f32 / 20.)).abs() < 0.001);
    }
    fx.settings.slots[0] = Slot { effect: Effect::Reverb, enabled: true, ..Default::default() };
    let mut out = [2., -1.];
    master(&mut fx, &mut out);
    assert!((out[0] - 0.98).abs() < 1e-6);
    assert_eq!(out[0], -2. * out[1]);
}
