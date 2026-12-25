use super::*;
use InputKind::{Press, Release};

fn active() -> (State, SharedInputBackend) {
    let input = SharedInputBackend::default();
    let mut state = State::default();
    state.configure(MidiInputConfig { enabled: true, ..Default::default() });
    state.ports.extend([1, 2]);
    state.route(Some(&input), true);
    (state, input)
}

fn bend(value: i32) -> [u8; 3] {
    let raw = value + 8192;
    [0xe0, (raw & 127) as u8, (raw >> 7) as u8]
}

fn events(input: &mut SharedInputBackend) -> Vec<(String, InputKind)> {
    input
        .drain_events()
        .into_iter()
        .map(|event| {
            assert_eq!(event.bounce_policy, InputBouncePolicy::Bypass);
            let PhysicalControl::Midi(name) = event.control else { panic!() };
            (name, event.kind)
        })
        .collect()
}

#[test]
fn all_notes_channels_and_both_note_off_forms() {
    let (mut state, mut input) = active();
    let now = state.boundary + 23;
    for channel in 0..16 {
        for note in 0..128 {
            for (status, velocity) in [(0x90, 1), (0x90, 0), (0x90, 127), (0x80, 42)] {
                state.receive(1, &[status | channel, note, velocity], now);
            }
            let batch = input.drain_events();
            assert_eq!(batch.len(), 4);
            for (i, event) in batch.iter().enumerate() {
                assert_eq!(event.control, PhysicalControl::Midi(format!("Note{note}")));
                assert_eq!(event.device, DeviceId(16 + u32::from(channel)));
                assert_eq!(event.timestamp, DeviceTimestamp::MonotonicNs(now));
                assert_eq!(event.kind, if i % 2 == 0 { Press } else { Release });
            }
        }
    }
    assert_eq!(state.ui.drain_events().len(), 8192);
    assert!(state.held.is_empty());
}

#[test]
fn pitch_is_edge_triggered_with_inclusive_dead_zone_and_ordered_reversals() {
    let (mut state, mut input) = active();
    for value in (-8192..8192).chain((-8192..8192).rev()).chain([8191, -8192, 0]) {
        state.receive(1, &bend(value), state.boundary);
    }
    let up = "PitchBend+".to_string();
    let down = "PitchBend-".to_string();
    assert_eq!(
        events(&mut input),
        [
            (down.clone(), Press),
            (down.clone(), Release),
            (up.clone(), Press),
            (up.clone(), Release),
            (down.clone(), Press),
            (down.clone(), Release),
            (up.clone(), Press),
            (up, Release),
            (down.clone(), Press),
            (down, Release),
        ]
    );
    for value in [-256, 0, 256] {
        state.receive(1, &bend(value), state.boundary);
    }
    assert!(events(&mut input).is_empty());
    for value in [257, 256, -257, -256] {
        state.receive(1, &bend(value), state.boundary);
    }
    assert_eq!(events(&mut input).len(), 4);
}

#[test]
fn ignores_malformed_messages_other_controls_and_filtered_channels() {
    let (mut state, mut input) = active();
    state.config.channel = 16;
    for message in [
        &[0x9f, 60][..],
        &[0x9f, 128, 127],
        &[0x9f, 60, 128],
        &[0x90, 60, 1],
        &[0xbf, 64, 127],
        &[0xaf, 60, 1],
        &[0xdf, 1],
        &[0xf8],
        &[],
    ] {
        state.receive(1, message, state.boundary);
    }
    state.receive(3, &[0x9f, 60, 1], state.boundary);
    assert!(events(&mut input).is_empty());
    state.receive(1, &[0x9f, 60, 1], state.boundary);
    assert_eq!(events(&mut input), [("Note60".to_string(), Press)]);
}

#[test]
fn disconnect_and_reconfigure_release_only_the_matching_sources() {
    let (mut state, mut input) = active();
    for (port, channel) in [(1, 0), (1, 1), (2, 1)] {
        state.receive(port, &[0x90 | channel, 60, 1], state.boundary);
    }
    assert_eq!(events(&mut input).len(), 3);
    assert_eq!(events(&mut state.ui).len(), 3);
    state.disconnect(1);
    state.receive(1, &[0x90, 61, 127], state.boundary);
    let released = input.drain_events();
    assert_eq!(released.len(), 2);
    assert!(released.iter().all(|e| e.device.0 >> 4 == 1 && e.kind == Release));
    state.configure(MidiInputConfig::default());
    state.receive(2, &[0x91, 62, 127], state.boundary);
    assert_eq!(events(&mut input), [("Note60".to_string(), Release)]);
    assert_eq!(events(&mut state.ui).len(), 3);
}

#[test]
fn midi_disconnect_keeps_a_gamepad_with_the_same_device_id_held_in_gameplay() {
    use crate::config::key_config::{KeyBindingSlot, restore_key_mode_defaults};
    use crate::config::play::lane_binding_for_chart_with_slots;
    use crate::config::profile_config::ProfileConfig;
    use crate::input::gamepad::{
        GamepadButtonEvent, GamepadSlotMap, gamepad_device_id_from_stable_id, to_device_input_event,
    };
    use bmz_audio::clock::AudioClock;
    use bmz_core::input::InputDeviceKind::{Controller, Midi};
    use bmz_core::key_mode::InputKeyMode;
    use bmz_core::lane::{KeyMode, Lane};
    use bmz_gameplay::input::system::InputSystem;
    use bmz_gameplay::input::translator::{DefaultInputTranslator, InputTimingContext};
    use bmz_gameplay::session::PlayOffsets;

    // A MIDI port occupies the high 28 bits. Choose its channel so both sources collide.
    let device = gamepad_device_id_from_stable_id("same-id-pad");
    let port = device.0 >> 4;
    let channel = (device.0 & 15) as u8;
    let (mut state, backend) = active();
    state.ports.insert(port);
    let mut input = ProfileConfig::new_default("midi", "MIDI", 0).input;
    restore_key_mode_defaults(&mut input, KeyMode::K14, KeyBindingSlot::Midi).unwrap();
    let slots = GamepadSlotMap::from_device_ids([Some(device), None]);
    let binding = lane_binding_for_chart_with_slots(&input, InputKeyMode::K14, slots);
    let mut system = InputSystem {
        backend: Box::new(backend.clone()),
        translator: Box::new(DefaultInputTranslator { binding }.with_key_lane_merging()),
        bounce_filter: Default::default(),
    };
    let ctx = InputTimingContext {
        audio_clock: &AudioClock::stopped(48_000),
        offsets: PlayOffsets { input_offset_us: 0, visual_offset_us: 0 },
        timestamp_anchor: None,
    };
    let mut drain = || {
        system
            .collect_game_inputs(&ctx)
            .into_iter()
            .map(|event| (event.device_kind, event.lane, event.kind))
            .collect::<Vec<_>>()
    };
    backend.push_shared_event(to_device_input_event(&GamepadButtonEvent {
        name: "Button1".into(),
        device_id: device,
        pressed: true,
        timestamp: DeviceTimestamp::MonotonicNs(state.boundary),
        synthesized_analog_axis: false,
    }));
    assert_eq!(drain(), [(Controller, Lane::Key1, Press)]);
    state.receive(port, &[0x90 | channel, 65, 127], state.boundary);
    assert_eq!(state.ui.drain_events()[0].device, device);
    assert_eq!(drain(), [(Midi, Lane::Key8, Press)]);
    state.disconnect(port);
    assert_eq!(drain(), [(Midi, Lane::Key8, Release)]);
    // Changing routes must still release the pad. Only previously delivered holds are flushed.
    backend.discard_pending_and_release();
    assert_eq!(drain(), [(Controller, Lane::Key1, Release)]);
}

#[test]
fn focus_and_retry_do_not_leak_holds_or_old_callbacks() {
    let (mut state, mut first) = active();
    let mut next = SharedInputBackend::default();
    state.receive(1, &bend(8191), state.boundary);
    state.route(Some(&next), true);
    assert_eq!(events(&mut first).len(), 2);
    assert!(events(&mut state.ui).is_empty());
    state.receive(1, &bend(6000), state.boundary);
    state.receive(1, &bend(0), state.boundary);
    state.receive(1, &[0x90, 62, 1], state.boundary - 1);
    assert!(events(&mut next).is_empty());
    state.receive(1, &bend(6000), state.boundary);
    state.route(Some(&next), false);
    state.receive(1, &[0x90, 62, 1], state.boundary);
    state.route(Some(&next), true);
    state.receive(1, &[0x80, 62, 0], state.boundary);
    assert_eq!(
        events(&mut next),
        [("PitchBend+".to_string(), Press), ("PitchBend+".to_string(), Release)]
    );
}

#[test]
fn delayed_note_off_unblocks_the_next_press_after_a_focus_change() {
    let (mut state, mut input) = active();
    state.receive(1, &[0x90, 51, 32], state.boundary);
    state.route(Some(&input), false);
    state.route(Some(&input), true);
    state.receive(1, &[0x80, 51, 0], state.boundary - 1);
    state.receive(1, &[0x90, 51, 1], state.boundary);
    state.receive(1, &[0x80, 51, 0], state.boundary - 1);
    assert_eq!(events(&mut input).len(), 3);
    let capture = MidiCapture {
        shared: Arc::new(Mutex::new(state)),
        worker: None,
        configured: Default::default(),
    };
    assert_eq!(capture.status().pressed, ["Ch1 Note51"]);
}

#[test]
fn selected_port_cycles_by_stable_id_including_the_all_ports_choice() {
    let status = MidiStatus {
        ports: ["a", "b"]
            .map(|id| MidiPort {
                choice: MidiPortChoice { id: id.into(), name: "same name".into() },
                connected: true,
            })
            .into(),
        ..MidiStatus::default()
    };
    let mut port = None;
    assert!(status.cycle_port(&mut port, -1));
    assert_eq!(port.as_ref().unwrap().id, "b");
    assert!(status.cycle_port(&mut port, 1));
    assert_eq!(port, None);
    assert!(status.cycle_port(&mut port, 1));
    assert_eq!(port.as_ref().unwrap().id, "a");
}

#[test]
#[ignore = "requires the platform MIDI service"]
fn enumerate_midi_input_ports_without_opening_devices() {
    let input = MidiInput::new("BMZ MIDI test").unwrap();
    let ports = input.ports();
    eprintln!("MIDI input ports: {}", ports.len());
    for port in ports {
        assert!(!port.id().is_empty());
        assert!(!input.port_name(&port).unwrap().is_empty());
    }
}

#[test]
#[ignore = "opens an available MIDI input briefly; requires an idle hardware or virtual port"]
fn midi_capture_opens_selected_port_and_reconnects() {
    let mut capture = MidiCapture::default();
    let input = MidiInput::new("BMZ MIDI input probe").unwrap();
    let port = input.ports().into_iter().next().expect("at least one MIDI input");
    let choice = MidiPortChoice { id: port.id(), name: input.port_name(&port).unwrap() };
    capture.configure(&MidiInputConfig { enabled: true, port: Some(choice.clone()), channel: 1 });
    for attempt in 1..=2 {
        if attempt == 2 {
            capture.reconnect();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let status = capture.status();
            if status.ports.iter().any(|p| p.connected && p.choice == choice) {
                assert_eq!(status.ports.iter().filter(|p| p.connected).count(), 1);
                break;
            }
            assert!(std::time::Instant::now() < deadline, "open failed: {:?}", status.error);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    capture.configure(&MidiInputConfig::default());
    assert!(lock(&capture.shared).ports.is_empty());
}

#[test]
fn slow_ui_cannot_starve_gameplay() {
    let (mut state, mut input) = active();
    for _ in 0..=SharedInputBackend::CAPACITY / 2 {
        state.receive(1, &[0x90, 60, 1], state.boundary);
        state.receive(1, &[0x90, 60, 0], state.boundary);
        assert_eq!(input.drain_events().len(), 2);
    }
    assert_eq!(input.overflow_count(), 0);
    assert_eq!(state.ui.overflow_count(), 1);
}
