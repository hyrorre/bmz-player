use bmz_audio::clock::AudioClock;
use bmz_core::input::{InputDeviceKind, InputEvent, InputKind, InputSource};
use bmz_core::lane::{LANE_COUNT, Lane};
use bmz_core::time::TimeUs;

use crate::session::PlayOffsets;

use super::backend::{DeviceId, DeviceInputEvent, DeviceTimestamp, PhysicalControl};
use super::binding::{BindingResolution, LaneBinding};

pub struct InputTimingContext<'a> {
    pub audio_clock: &'a AudioClock,
    pub offsets: PlayOffsets,
    pub timestamp_anchor: Option<InputTimestampAnchor>,
}

#[derive(Debug, Clone, Copy)]
pub struct InputTimestampAnchor {
    pub monotonic_ns: u128,
    pub audio_time: TimeUs,
}

pub trait InputTranslator: Send {
    fn translate(
        &mut self,
        event: DeviceInputEvent,
        ctx: &InputTimingContext<'_>,
    ) -> Option<InputEvent>;

    fn translate_batch(
        &mut self,
        events: Vec<DeviceInputEvent>,
        ctx: &InputTimingContext<'_>,
    ) -> Vec<InputEvent> {
        self.translate_with_origin(events, ctx).into_iter().map(|(input, _)| input).collect()
    }

    fn order_events(&self, _events: &mut [DeviceInputEvent]) {}

    /// Keep synthetic axis metadata attached to its edge across sorting and filtering.
    fn translate_with_origin(
        &mut self,
        mut events: Vec<DeviceInputEvent>,
        ctx: &InputTimingContext<'_>,
    ) -> Vec<(InputEvent, bool)> {
        self.order_events(&mut events);
        events
            .into_iter()
            .filter_map(|event| {
                let analog =
                    event.bounce_policy == super::backend::InputBouncePolicy::AnalogScratch;
                self.translate(event, ctx).map(|input| (input, analog))
            })
            .collect()
    }

    fn reset(&mut self) {}
}

/// Drops the events of some controls before `inner` sees them.
pub(crate) struct IgnoringTranslator {
    pub inner: Box<dyn InputTranslator>,
    pub ignored: Vec<PhysicalControl>,
}

impl InputTranslator for IgnoringTranslator {
    fn translate(
        &mut self,
        event: DeviceInputEvent,
        ctx: &InputTimingContext<'_>,
    ) -> Option<InputEvent> {
        (!self.ignored.contains(&event.control)).then(|| self.inner.translate(event, ctx)).flatten()
    }

    fn order_events(&self, events: &mut [DeviceInputEvent]) {
        self.inner.order_events(events);
    }

    fn translate_with_origin(
        &mut self,
        mut events: Vec<DeviceInputEvent>,
        ctx: &InputTimingContext<'_>,
    ) -> Vec<(InputEvent, bool)> {
        events.retain(|event| !self.ignored.contains(&event.control));
        self.inner.translate_with_origin(events, ctx)
    }

    fn reset(&mut self) {
        self.inner.reset();
    }
}

#[derive(Debug, Clone)]
pub struct DefaultInputTranslator {
    pub binding: LaneBinding,
}

impl DefaultInputTranslator {
    pub fn with_key_lane_merging(self) -> KeyLaneInputTranslator {
        KeyLaneInputTranslator {
            binding: self.binding,
            lanes: std::array::from_fn(|_| KeyLaneState::default()),
        }
    }
}

impl InputTranslator for DefaultInputTranslator {
    fn translate(
        &mut self,
        event: DeviceInputEvent,
        ctx: &InputTimingContext<'_>,
    ) -> Option<InputEvent> {
        let binding = self.binding.resolve_entry(event.device, &event.control)?;
        Some(translate_bound_event(&event, binding, ctx))
    }
}

#[derive(Debug, Clone)]
pub struct KeyLaneInputTranslator {
    binding: LaneBinding,
    lanes: [KeyLaneState; LANE_COUNT],
}

type PhysicalKey = (DeviceId, PhysicalControl);

#[derive(Debug, Clone, Default)]
struct KeyLaneState {
    held: Vec<PhysicalKey>,
    last_release: Option<(u128, PhysicalKey)>,
}

impl InputTranslator for KeyLaneInputTranslator {
    fn translate(
        &mut self,
        event: DeviceInputEvent,
        ctx: &InputTimingContext<'_>,
    ) -> Option<InputEvent> {
        let binding = self.binding.resolve_entry(event.device, &event.control)?;
        let input = translate_bound_event(&event, binding, ctx);
        if matches!(binding.lane, Lane::Scratch | Lane::Scratch2) {
            return Some(input);
        }

        let lane = &mut self.lanes[binding.lane.index()];
        let key = (event.device, event.control);
        let position = lane.held.iter().position(|held| *held == key);
        let timestamp = match event.timestamp {
            DeviceTimestamp::MonotonicNs(ns) => Some(ns),
            DeviceTimestamp::Unknown | DeviceTimestamp::BackendTicks(_) => None,
        };
        // LR2 gives a release priority over holds and new presses from other keys.
        // Keep the timestamp even when the same set of events spans two drains.
        let other_key_released_at_same_time = lane
            .last_release
            .as_ref()
            .is_some_and(|(time, released)| Some(*time) == timestamp && *released != key);
        match event.kind {
            InputKind::Press => {
                let another_key_held = lane.held.len() > usize::from(position.is_some());
                if position.is_none() {
                    lane.held.push(key);
                }
                if another_key_held || other_key_released_at_same_time {
                    return None;
                }
            }
            InputKind::Release => {
                if let Some(position) = position {
                    lane.held.swap_remove(position);
                } else if !lane.held.is_empty() {
                    return None;
                }
                if other_key_released_at_same_time {
                    return None;
                }
                lane.last_release = timestamp.map(|time| (time, key));
            }
        }
        Some(input)
    }

    fn order_events(&self, events: &mut [DeviceInputEvent]) {
        // Events can arrive out of order from different devices. Compare only
        // successive events whose original timestamps share the monotonic clock.
        for run in events.chunk_by_mut(|first, second| {
            matches!(first.timestamp, DeviceTimestamp::MonotonicNs(_))
                && matches!(second.timestamp, DeviceTimestamp::MonotonicNs(_))
        }) {
            run.sort_by_key(|event| match event.timestamp {
                DeviceTimestamp::MonotonicNs(ns) => ns,
                _ => 0,
            });
        }
    }

    fn reset(&mut self) {
        for lane in &mut self.lanes {
            lane.held.clear();
            lane.last_release = None;
        }
    }
}

fn translate_bound_event(
    event: &DeviceInputEvent,
    binding: BindingResolution,
    ctx: &InputTimingContext<'_>,
) -> InputEvent {
    InputEvent {
        lane: binding.lane,
        kind: event.kind,
        time: estimate_audio_time(&event.timestamp, ctx),
        source: InputSource::Human,
        device_kind: device_kind_for_control(&event.control),
        scratch_direction: binding.scratch_direction,
    }
}

fn device_kind_for_control(control: &PhysicalControl) -> InputDeviceKind {
    match control {
        PhysicalControl::KeyboardKey(_) => InputDeviceKind::Keyboard,
        PhysicalControl::Midi(_) => InputDeviceKind::Midi,
        PhysicalControl::GamepadButton(_) | PhysicalControl::HidButton(_) => {
            InputDeviceKind::Controller
        }
    }
}

fn estimate_audio_time(timestamp: &DeviceTimestamp, ctx: &InputTimingContext<'_>) -> TimeUs {
    let base = match (*timestamp, ctx.timestamp_anchor) {
        (DeviceTimestamp::MonotonicNs(event_ns), Some(anchor)) => {
            let wall_delta_us = if event_ns >= anchor.monotonic_ns {
                u128_to_i64_saturating((event_ns - anchor.monotonic_ns) / 1_000)
            } else {
                -u128_to_i64_saturating((anchor.monotonic_ns - event_ns) / 1_000)
            };
            let chart_delta_us = scale_wall_delta_to_chart_time(
                wall_delta_us,
                ctx.audio_clock.playback_rate_percent(),
            );
            TimeUs(anchor.audio_time.0.saturating_add(chart_delta_us))
        }
        _ => ctx.audio_clock.now(),
    };
    TimeUs(base.0.saturating_add(ctx.offsets.input_offset_us))
}

fn u128_to_i64_saturating(value: u128) -> i64 {
    value.min(i64::MAX as u128) as i64
}

fn scale_wall_delta_to_chart_time(delta_us: i64, playback_rate_percent: u16) -> i64 {
    ((i128::from(delta_us) * i128::from(playback_rate_percent)) / 100)
        .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

pub fn keyboard_control(name: impl Into<String>) -> PhysicalControl {
    PhysicalControl::KeyboardKey(name.into())
}

#[cfg(test)]
mod tests {
    use bmz_audio::clock::AudioClock;
    use bmz_core::input::ScratchDirection;

    use super::super::binding::{BindingEntry, LaneBinding};
    use super::*;

    #[test]
    fn translator_uses_monotonic_timestamp_anchor() {
        let clock = AudioClock::stopped(48_000);
        let ctx = InputTimingContext {
            audio_clock: &clock,
            offsets: PlayOffsets { input_offset_us: 500, visual_offset_us: 0 },
            timestamp_anchor: Some(InputTimestampAnchor {
                monotonic_ns: 1_000_000,
                audio_time: TimeUs(10_000),
            }),
        };
        let mut translator = DefaultInputTranslator {
            binding: LaneBinding {
                entries: vec![BindingEntry {
                    device: None,
                    control: keyboard_control("Z"),
                    lane: Lane::Key1,
                    scratch_direction: None,
                }],
            },
        };

        let input = translator
            .translate(
                DeviceInputEvent {
                    device: DeviceId(1),
                    control: keyboard_control("Z"),
                    kind: InputKind::Press,
                    timestamp: DeviceTimestamp::MonotonicNs(1_250_000),
                    bounce_policy: Default::default(),
                },
                &ctx,
            )
            .unwrap();

        assert_eq!(input.time, TimeUs(10_750));
        assert_eq!(input.device_kind, InputDeviceKind::Keyboard);
    }

    #[test]
    fn timestamp_anchor_scales_wall_time_at_practice_playback_rates() {
        for (rate, expected_after, expected_before) in [
            (50, TimeUs(11_000), TimeUs(9_000)),
            (100, TimeUs(12_000), TimeUs(8_000)),
            (200, TimeUs(14_000), TimeUs(6_000)),
        ] {
            let mut clock = AudioClock::stopped(48_000);
            let _ = clock.set_playback_rate_percent(rate);
            let ctx = InputTimingContext {
                audio_clock: &clock,
                offsets: PlayOffsets { input_offset_us: 0, visual_offset_us: 0 },
                timestamp_anchor: Some(InputTimestampAnchor {
                    monotonic_ns: 10_000_000,
                    audio_time: TimeUs(10_000),
                }),
            };

            assert_eq!(
                estimate_audio_time(&DeviceTimestamp::MonotonicNs(12_000_000), &ctx),
                expected_after,
                "rate={rate}"
            );
            assert_eq!(
                estimate_audio_time(&DeviceTimestamp::MonotonicNs(8_000_000), &ctx),
                expected_before,
                "rate={rate}"
            );
        }
    }

    #[test]
    fn midi_keeps_source_and_capture_clock_for_replay() {
        let clock = AudioClock::stopped(48_000);
        let ctx = InputTimingContext {
            audio_clock: &clock,
            offsets: PlayOffsets { input_offset_us: 0, visual_offset_us: 0 },
            timestamp_anchor: Some(InputTimestampAnchor {
                monotonic_ns: 1_000_000,
                audio_time: TimeUs(12_000),
            }),
        };
        let control = PhysicalControl::Midi("Note60".into());
        let mut translator = DefaultInputTranslator {
            binding: LaneBinding {
                entries: vec![BindingEntry {
                    device: None,
                    control: control.clone(),
                    lane: Lane::Key1,
                    scratch_direction: None,
                }],
            },
        };
        let input = translator
            .translate(
                DeviceInputEvent {
                    device: DeviceId(1),
                    control,
                    kind: InputKind::Press,
                    timestamp: DeviceTimestamp::MonotonicNs(3_000_000),
                    bounce_policy: Default::default(),
                },
                &ctx,
            )
            .unwrap();
        assert_eq!(input.device_kind, InputDeviceKind::Midi);
        assert_eq!(input.time, TimeUs(14_000));
    }

    #[test]
    fn translator_marks_gamepad_controls_as_controller() {
        let clock = AudioClock::stopped(48_000);
        let ctx = InputTimingContext {
            audio_clock: &clock,
            offsets: PlayOffsets { input_offset_us: 0, visual_offset_us: 0 },
            timestamp_anchor: None,
        };
        let mut translator = DefaultInputTranslator {
            binding: LaneBinding {
                entries: vec![BindingEntry {
                    device: None,
                    control: PhysicalControl::GamepadButton("South".to_string()),
                    lane: Lane::Key1,
                    scratch_direction: None,
                }],
            },
        };

        let input = translator
            .translate(
                DeviceInputEvent {
                    device: DeviceId(1),
                    control: PhysicalControl::GamepadButton("South".to_string()),
                    kind: InputKind::Press,
                    timestamp: DeviceTimestamp::Unknown,
                    bounce_policy: Default::default(),
                },
                &ctx,
            )
            .unwrap();

        assert_eq!(input.device_kind, InputDeviceKind::Controller);
    }

    fn press(device: u32, control: PhysicalControl, at: u128) -> DeviceInputEvent {
        DeviceInputEvent {
            device: DeviceId(device),
            control,
            kind: InputKind::Press,
            timestamp: DeviceTimestamp::MonotonicNs(at * 1_000),
            bounce_policy: Default::default(),
        }
    }

    fn merge_key_lanes(entries: Vec<BindingEntry>) -> KeyLaneInputTranslator {
        DefaultInputTranslator { binding: LaneBinding { entries } }.with_key_lane_merging()
    }

    #[test]
    fn key_lane_release_wins_over_another_devices_press_at_the_same_time() {
        let clock = AudioClock::stopped(48_000);
        let ctx = InputTimingContext {
            audio_clock: &clock,
            offsets: PlayOffsets { input_offset_us: 0, visual_offset_us: 0 },
            timestamp_anchor: Some(InputTimestampAnchor { monotonic_ns: 0, audio_time: TimeUs(0) }),
        };
        let button = PhysicalControl::GamepadButton("Button1".into());
        let translator = merge_key_lanes(vec![BindingEntry {
            device: None,
            control: button.clone(),
            lane: Lane::Key1,
            scratch_direction: None,
        }]);
        let release = DeviceInputEvent { kind: InputKind::Release, ..press(1, button.clone(), 20) };
        let simultaneous = press(2, button.clone(), 20);
        for separate_drains in [false, true] {
            for events in [
                vec![release.clone(), simultaneous.clone()],
                vec![simultaneous.clone(), release.clone()],
            ] {
                let mut translator = translator.clone();
                assert!(translator.translate(press(1, button.clone(), 10), &ctx).is_some());
                let inputs = if separate_drains {
                    events
                        .into_iter()
                        .flat_map(|event| translator.translate_batch(vec![event], &ctx))
                        .collect()
                } else {
                    translator.translate_batch(events, &ctx)
                };
                assert_eq!(inputs.len(), 1);
                assert_eq!(inputs[0].kind, InputKind::Release);
                assert_eq!(inputs[0].time, TimeUs(20));
                assert_eq!(inputs[0].device_kind, InputDeviceKind::Controller);
                // The suppressed physical press still becomes held.
                assert!(translator.translate(press(1, button.clone(), 30), &ctx).is_none());
                translator.reset();
                assert!(translator.translate(press(1, button.clone(), 40), &ctx).is_some());
            }
        }
    }

    #[test]
    fn key_lane_merges_distinct_releases_across_drains_at_the_same_time() {
        let clock = AudioClock::stopped(48_000);
        let ctx = InputTimingContext {
            audio_clock: &clock,
            offsets: PlayOffsets { input_offset_us: 0, visual_offset_us: 0 },
            timestamp_anchor: None,
        };
        let z = || keyboard_control("Z");
        let x = || keyboard_control("X");
        let mut translator = merge_key_lanes(
            [z(), x()]
                .into_iter()
                .map(|control| BindingEntry {
                    device: None,
                    control,
                    lane: Lane::Key1,
                    scratch_direction: None,
                })
                .collect(),
        );
        for (control, should_emit) in [(z(), true), (x(), false)] {
            assert_eq!(translator.translate(press(1, control, 10), &ctx).is_some(), should_emit);
        }
        for (control, should_emit) in [(z(), true), (x(), false)] {
            let release = DeviceInputEvent { kind: InputKind::Release, ..press(1, control, 20) };
            assert_eq!(translator.translate(release, &ctx).is_some(), should_emit);
        }
        assert!(translator.translate(press(1, x(), 30), &ctx).is_some());
    }

    #[test]
    fn scratch_axis_metadata_follows_sorted_edges_without_changing_game_inputs() {
        let clock = AudioClock::stopped(48_000);
        let ctx = InputTimingContext {
            audio_clock: &clock,
            offsets: PlayOffsets { input_offset_us: 0, visual_offset_us: 0 },
            timestamp_anchor: Some(InputTimestampAnchor { monotonic_ns: 0, audio_time: TimeUs(0) }),
        };
        let control = PhysicalControl::GamepadButton("Axis2+".into());
        let up = Some(ScratchDirection::Up);
        let mut translator = merge_key_lanes(vec![BindingEntry {
            device: None,
            control: control.clone(),
            lane: Lane::Scratch,
            scratch_direction: up,
        }]);
        let mut event = press(1, control, 10);
        let digital = translator.translate(event.clone(), &ctx).unwrap();
        event.bounce_policy = crate::input::backend::InputBouncePolicy::AnalogScratch;
        let mut earlier = event.clone();
        earlier.bounce_policy = Default::default();
        earlier.timestamp = DeviceTimestamp::MonotonicNs(0);
        let edges = translator.translate_with_origin(vec![event, earlier], &ctx);
        assert_eq!(edges[0], (InputEvent { time: TimeUs(0), ..digital }, false));
        assert_eq!(edges[1], (digital, true));
    }

    #[test]
    fn key_lane_keeps_distinct_timestamps_other_lanes_and_scratch_directions() {
        let clock = AudioClock::stopped(48_000);
        let ctx = InputTimingContext {
            audio_clock: &clock,
            offsets: PlayOffsets { input_offset_us: 0, visual_offset_us: 0 },
            timestamp_anchor: Some(InputTimestampAnchor { monotonic_ns: 0, audio_time: TimeUs(0) }),
        };
        let mut translator = merge_key_lanes(
            [
                ("Z", Lane::Key1, None),
                ("X", Lane::Key1, None),
                ("S", Lane::Key2, None),
                ("Up", Lane::Scratch, Some(ScratchDirection::Up)),
                ("Down", Lane::Scratch, Some(ScratchDirection::Down)),
            ]
            .into_iter()
            .map(|(control, lane, scratch_direction)| BindingEntry {
                device: None,
                control: keyboard_control(control),
                lane,
                scratch_direction,
            })
            .collect(),
        );
        let key_press = |control, at| press(1, keyboard_control(control), at);
        let inputs = translator.translate_batch(
            vec![
                key_press("Z", 10),
                key_press("S", 10),
                key_press("X", 10),
                key_press("Up", 10),
                key_press("Down", 10),
                DeviceInputEvent { kind: InputKind::Release, ..key_press("Z", 15) },
                key_press("Z", 22),
                DeviceInputEvent { kind: InputKind::Release, ..key_press("X", 17) },
            ],
            &ctx,
        );
        assert_eq!(
            inputs
                .iter()
                .map(|input| (input.lane, input.kind, input.time, input.scratch_direction))
                .collect::<Vec<_>>(),
            [
                (Lane::Key1, InputKind::Press, TimeUs(10), None),
                (Lane::Key2, InputKind::Press, TimeUs(10), None),
                (Lane::Scratch, InputKind::Press, TimeUs(10), Some(ScratchDirection::Up)),
                (Lane::Scratch, InputKind::Press, TimeUs(10), Some(ScratchDirection::Down)),
                (Lane::Key1, InputKind::Release, TimeUs(15), None),
                (Lane::Key1, InputKind::Release, TimeUs(17), None),
                (Lane::Key1, InputKind::Press, TimeUs(22), None),
            ]
        );
    }

    #[test]
    fn key_lane_keeps_each_single_control_edge_at_the_same_or_unknown_time() {
        let clock = AudioClock::stopped(48_000);
        let ctx = InputTimingContext {
            audio_clock: &clock,
            offsets: PlayOffsets { input_offset_us: 0, visual_offset_us: 0 },
            timestamp_anchor: None,
        };
        let translator = merge_key_lanes(vec![BindingEntry {
            device: None,
            control: keyboard_control("Z"),
            lane: Lane::Key1,
            scratch_direction: None,
        }]);
        let kinds = [InputKind::Press, InputKind::Press, InputKind::Release, InputKind::Press];
        for timestamp in [DeviceTimestamp::Unknown, DeviceTimestamp::MonotonicNs(0)] {
            let events = kinds
                .into_iter()
                .map(|kind| DeviceInputEvent {
                    kind,
                    timestamp,
                    ..press(1, keyboard_control("Z"), 0)
                })
                .collect();
            let inputs = translator.clone().translate_batch(events, &ctx);
            assert_eq!(inputs.iter().map(|input| input.kind).collect::<Vec<_>>(), kinds);
        }
    }
}
