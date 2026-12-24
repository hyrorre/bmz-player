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
fn quiet_filter_history_is_cleared_per_channel_after_two_frames() {
    let mut filter = Filter::default();
    filter.peak(1000., 48_000., 6.);
    let mut impulse = [1e-26, 0.1, 0., 0., 0., 0.];
    filter.process(&mut impulse);
    assert_ne!(impulse[2], 0.);
    assert_ne!(impulse[4], 0.);
    let mut next = [0.; 2];
    filter.process(&mut next);
    assert_eq!(next[0], 0.);
    assert_ne!(next[1], 0.);
}

#[test]
fn cutoff_edits_keep_the_dc_response_of_each_filter() {
    for (mode, expected) in [(Effect::LowPass, 0.05), (Effect::HighPass, 0.)] {
        let mut fx = OutputEffects::new(48_000, 0);
        fx.settings.slots[0] = slot(mode, Bus::Master);
        master(&mut fx, &mut vec![0.05; 48_000]);
        for cutoff in [100, 0, 100, 0] {
            fx.settings.slots[0].params = [cutoff, 80];
            let mut input = [0.05; 8192];
            master(&mut fx, &mut input);
            assert!(input.iter().all(|v| (v - expected).abs() < 1e-6), "{mode:?}");
        }
    }
}

#[test]
fn reverb_preserves_dry_audio_and_scales_the_first_reflections_to_the_device() {
    for rate in [44_100, 48_000, 96_000] {
        // The native backend can reserve for a higher rate than the device.
        let mut fx = OutputEffects::new(192_000, 0);
        let mut settings = MixerSettings::default();
        settings.slots[0] = slot(Effect::Reverb, Bus::Master);
        settings.slots[0].params = [50, 100];
        MixerUpdate::new(rate, fx.settings, settings).apply(&mut fx);
        let mut silence = vec![0.; rate as usize];
        master(&mut fx, &mut silence);
        assert!(silence.iter().all(|&v| v == 0.));
        let mut impulse = vec![0.; rate as usize / 10];
        impulse[0] = 0.25;
        master(&mut fx, &mut impulse);
        assert_eq!(&impulse[..2], &[0.25, 0.]);
        for (channel, length) in [1116, 1139].into_iter().enumerate() {
            let index = length * rate as usize / 44_100;
            let first =
                impulse.as_chunks::<2>().0.iter().skip(1).position(|p| p[channel] != 0.).unwrap()
                    + 1;
            assert_eq!(first, index);
            assert!((impulse[index * 2 + channel] - 0.25 * 0.015).abs() < 1e-7);
        }
    }
}

#[test]
fn reverb_rejects_extreme_input_and_wet_reaches_exact_zero() {
    let mut fx = OutputEffects::new(48_000, 0);
    let mut settings = MixerSettings::default();
    settings.slots[0] = slot(Effect::Reverb, Bus::Master);
    MixerUpdate::new(48_000, fx.settings, settings).apply(&mut fx);
    master(&mut fx, &mut [f32::MAX; 2]);
    let mut out = vec![0.; 48_000];
    master(&mut fx, &mut out);
    assert!(out.iter().all(|s| s.is_finite() && s.abs() < 1.));
    settings.slots[0].params = [0, 0];
    MixerUpdate::new(48_000, fx.settings, settings).apply(&mut fx);
    master(&mut fx, &mut vec![0.; 96_000]);
    assert_eq!(fx.slots[0].params, [0., 0.]);
    let mut silence = [0.; 1024];
    master(&mut fx, &mut silence);
    assert_eq!(silence, [0.; 1024]);
}

#[test]
fn reverb_edits_coalesce_and_bus_changes_or_bypass_discard_old_tails() {
    let mut fx = OutputEffects::new(48_000, 0);
    let mut queue = MixerUpdate::default();
    let mut settings = MixerSettings::default();
    settings.slots[0] = slot(Effect::Reverb, Bus::Key);
    let publish = |q: &mut MixerUpdate, s| q.publish(&mut MixerUpdate::new(48_000, q.settings, s));
    publish(&mut queue, settings);
    settings.slots[0].params = [100, 100];
    publish(&mut queue, settings);
    queue.apply(&mut fx);
    let render = |fx: &mut OutputEffects, input: f32| {
        let mut out = [0.; 4096];
        let split = fx.begin(out.len());
        if split {
            fx.total.samples(&mut out, fx.slots[0].bus)[0] = input;
        } else {
            out[0] = input;
        }
        fx.process(&mut out, split);
        out
    };
    for target in [Bus::Bgm, Bus::Master] {
        let out = render(&mut fx, 0.2);
        assert!(out[2..].iter().any(|s| s.abs() > 1e-4));
        settings.slots[0].target = target;
        publish(&mut queue, settings);
        queue.apply(&mut fx);
        render(&mut fx, 0.); // previous bus fades out
        assert_eq!(render(&mut fx, 0.), [0.; 4096]);
        assert_eq!(fx.slots[0].bus, target);
    }
    render(&mut fx, 0.2);
    settings.bypass = true;
    publish(&mut queue, settings);
    queue.apply(&mut fx);
    render(&mut fx, 0.);
    settings.bypass = false;
    publish(&mut queue, settings);
    queue.apply(&mut fx);
    assert_eq!(render(&mut fx, 0.), [0.; 4096]);
    assert!(render(&mut fx, 0.2)[2..].iter().any(|s| s.abs() > 1e-4));
}

#[test]
fn all_effects_change_the_signal_and_stay_bounded() {
    for rate in [44100, 48000, 96000] {
        let mut fx = OutputEffects::new(rate, 0);
        fx.rate = rate;
        for kind in Effect::ALL.into_iter().skip(1) {
            let settings =
                MixerSettings { slots: [slot(kind, Bus::Master); 3], ..Default::default() };
            MixerUpdate::new(rate, fx.settings, settings).apply(&mut fx);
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
    let mut settings = fx.settings;
    settings.slots[0] = Slot { effect: Effect::Reverb, enabled: true, ..Default::default() };
    MixerUpdate::new(48_000, fx.settings, settings).apply(&mut fx);
    let mut out = [2., -1.];
    master(&mut fx, &mut out);
    assert!((out[0] - 0.98).abs() < 1e-6);
    assert_eq!(out[0], -2. * out[1]);
}
