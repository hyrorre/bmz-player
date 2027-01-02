//! BMSON `lines` を BMS 小節長 / `ObjTime` へ変換する。

use std::collections::HashMap;

use bms_rs::bms::command::StringValue;
use bms_rs::bms::command::time::ObjTime;
use bms_rs::bms::model::Bms;
use bms_rs::bms::model::obj::SectionLenChangeObj;
use bms_rs::bms::prelude::{BgaLayer, BgaObj, BpmChangeObj, ObjId, ScrollingFactorObj, Track};
use bms_rs::bmson::bmson_to_bms::BmsonToBmsWarning;
use bms_rs::bmson::prelude::FinF64;
use bms_rs::bmson::{BarLine, BgaId, Bmson, SoundChannel};

use super::error::ImportError;
use crate::model::SoundSlice;
use bmz_core::lane::KeyMode;

pub(super) const MAX_BMSON_MEASURES: u64 = 10_000;

/// BMSON 小節境界 (pulse)。
#[derive(Debug, Clone)]
pub struct MeasureBoundaries {
    pub starts: Vec<u64>,
    pub default_step: u64,
    /// Sorted, distinct lines before filling in the origin and the tail.
    pub section_measures: std::ops::Range<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BmsonLaneLayout {
    Beat5,
    Beat7,
    Beat10,
    Beat14,
    Pms5,
    Pms9,
    Keyboard(KeyMode),
    /// `generic-nkeys`: keys from left to right, without a scratch.
    Generic(KeyMode),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct BmsonObjectPosition {
    pub measure: u32,
    pub numerator: u32,
    pub denominator: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum BmsonBgaKind {
    Base,
    Layer,
    Poor,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct BmsonBgaExtension {
    pub position: BmsonObjectPosition,
    pub bmp_key: u16,
    pub kind: BmsonBgaKind,
}

impl MeasureBoundaries {
    pub fn measure_index_for_pulse(&self, pulse: u64) -> usize {
        self.starts.partition_point(|&start| start <= pulse).saturating_sub(1)
    }

    pub fn measure_pulse_len(&self, index: usize) -> u64 {
        let start = self.starts.get(index).copied().unwrap_or(0);
        let end = self
            .starts
            .get(index + 1)
            .copied()
            .unwrap_or_else(|| start.saturating_add(self.default_step));
        end.saturating_sub(start).max(1)
    }
}

pub fn max_pulse_in_bmson(bmson: &Bmson<'_>) -> u64 {
    let mut max = 0_u64;

    let mut consider = |y: u64, length: u64| {
        max = max.max(y.saturating_add(length));
    };

    for channel in &bmson.sound_channels {
        for note in &channel.notes {
            consider(note.y.0, note.l);
        }
    }
    for channel in &bmson.mine_channels {
        for note in &channel.notes {
            consider(note.y.0, 0);
        }
    }
    for channel in &bmson.key_channels {
        for note in &channel.notes {
            consider(note.y.0, 0);
        }
    }
    for event in &bmson.bpm_events {
        consider(event.y.0, 0);
    }
    for event in &bmson.stop_events {
        consider(event.y.0, 0);
    }
    for event in &bmson.scroll_events {
        consider(event.y.0, 0);
    }
    for event in &bmson.bga.bga_events {
        consider(event.y.0, 0);
    }
    for event in &bmson.bga.layer_events {
        consider(event.y.0, 0);
    }
    for event in &bmson.bga.poor_events {
        consider(event.y.0, 0);
    }
    if let Some(lines) = &bmson.lines {
        for line in lines {
            max = max.max(line.y.0);
        }
    }

    max
}

pub fn build_measure_boundaries(
    lines: Option<&[BarLine]>,
    resolution: u64,
    max_pulse: u64,
) -> Result<MeasureBoundaries, String> {
    let default_step = 4_u64.saturating_mul(resolution);
    let lines = lines.unwrap_or_default();
    let limit_error = || format!("BMSON exceeds the {MAX_BMSON_MEASURES} measure limit");
    if lines.len() as u64 > MAX_BMSON_MEASURES
        || max_pulse.checked_div(default_step).is_some_and(|index| index >= MAX_BMSON_MEASURES)
    {
        return Err(limit_error());
    }

    let mut starts: Vec<_> = lines.iter().map(|line| line.y.0).collect();
    starts.sort_unstable();
    starts.dedup();
    let add_origin = starts.first().copied() != Some(0);
    if add_origin {
        starts.insert(0, 0);
    }
    let section_measures = u32::from(add_origin)..starts.len() as u32;
    let mut last = starts.last().copied().unwrap_or(0);
    // Count both explicit measures and the generated tail before extending the vector.
    let tail = if last <= max_pulse {
        max_pulse
            .saturating_sub(last)
            .checked_div(default_step)
            .map_or(0, |index| index.saturating_add(1))
    } else {
        0
    };
    if (starts.len() as u64 - 1).saturating_add(tail) > MAX_BMSON_MEASURES {
        return Err(limit_error());
    }
    for _ in 0..tail {
        let next = last.saturating_add(default_step);
        if next == last {
            break;
        }
        starts.push(next);
        last = next;
    }
    Ok(MeasureBoundaries { starts, default_step, section_measures })
}

pub fn pulse_to_obj_time(pulse: u64, boundaries: &MeasureBoundaries) -> ObjTime {
    let index = boundaries.measure_index_for_pulse(pulse);
    let start = boundaries.starts.get(index).copied().unwrap_or(0);
    let end = boundaries
        .starts
        .get(index + 1)
        .copied()
        .unwrap_or_else(|| start.saturating_add(boundaries.default_step));
    let num = pulse.saturating_sub(start);
    let den = end.saturating_sub(start).max(1);
    ObjTime::new(index as u64, num, den).expect("measure pulse length should be non-zero")
}

pub fn apply_section_lengths(bms: &mut Bms, boundaries: &MeasureBoundaries, resolution: u64) {
    bms.section_len.section_len_changes.clear();
    let quarter = 4_u64.saturating_mul(resolution).max(1);
    for index in 0..boundaries.starts.len().saturating_sub(1) {
        let pulse_len = boundaries.measure_pulse_len(index);
        let section_len = pulse_len as f64 / quarter as f64;
        let length = FinF64::new(section_len).unwrap_or(FinF64::ONE);
        bms.section_len.section_len_changes.insert(
            Track(index as u64),
            SectionLenChangeObj { track: Track(index as u64), length },
        );
    }
}

pub(crate) fn rebuild_bms_timing_from_bmson(
    bms: &mut Bms,
    bmson: &Bmson<'_>,
    boundaries: &MeasureBoundaries,
    warnings: &mut Vec<BmsonToBmsWarning>,
) -> Result<Vec<BmsonBgaExtension>, ImportError> {
    let bga_id_to_obj_id = bmson
        .bga
        .bga_header
        .iter()
        .zip(ObjId::all_values())
        .map(|(header, obj_id)| (header.id, obj_id))
        .collect::<HashMap<_, _>>();

    let mut bpm_def_obj_id_issuer = ObjId::all_values();
    let mut scroll_def_obj_id_issuer = ObjId::all_values();

    bms.bpm.bpm_changes.clear();
    bms.bpm.bpm_defs.clear();
    bms.stop.stops.clear();
    bms.stop.stop_defs.clear();
    bms.scroll.scrolling_factor_changes.clear();
    bms.scroll.scroll_defs.clear();
    bms.bmp.bga_changes.clear();

    apply_section_lengths(bms, boundaries, bmson.info.resolution.get());

    for bpm_event in &bmson.bpm_events {
        let time = pulse_to_obj_time(bpm_event.y.0, boundaries);
        // The shared BMS adapter stores BPM and scroll positions in u32 fields.
        bmson_object_position(time)?;
        let bpm = bpm_event.bpm;
        let bpm_def_id = bpm_def_obj_id_issuer.next().unwrap_or_else(|| {
            warnings.push(BmsonToBmsWarning::BpmDefOutOfRange);
            ObjId::null()
        });
        bms.bpm.bpm_defs.insert(bpm_def_id, StringValue::from_value(bpm));
        bms.bpm.bpm_changes.insert(time, BpmChangeObj { time, bpm });
    }

    for scroll_event in &bmson.scroll_events {
        let time = pulse_to_obj_time(scroll_event.y.0, boundaries);
        bmson_object_position(time)?;
        let factor = scroll_event.rate;
        let scroll_def_id = scroll_def_obj_id_issuer.next().unwrap_or_else(|| {
            warnings.push(BmsonToBmsWarning::ScrollDefOutOfRange);
            ObjId::null()
        });
        bms.scroll.scroll_defs.insert(scroll_def_id, StringValue::from_value(factor));
        bms.scroll.scrolling_factor_changes.insert(time, ScrollingFactorObj { time, factor });
    }

    let mut bga_events = Vec::new();
    let mut get_bga_obj_id = |bga_id: &BgaId| -> ObjId {
        bga_id_to_obj_id.get(bga_id).copied().unwrap_or_else(|| {
            warnings.push(BmsonToBmsWarning::BgaEventObjIdOutOfRange);
            ObjId::null()
        })
    };

    for bga_event in &bmson.bga.bga_events {
        let time = pulse_to_obj_time(bga_event.y.0, boundaries);
        let obj_id = get_bga_obj_id(&bga_event.id);
        bga_events.push(BmsonBgaExtension {
            position: bmson_object_position(time)?,
            bmp_key: obj_id.as_u16(),
            kind: BmsonBgaKind::Base,
        });
        bms.bmp.bga_changes.insert(time, BgaObj { time, id: obj_id, layer: BgaLayer::Base });
    }
    for bga_event in &bmson.bga.layer_events {
        let time = pulse_to_obj_time(bga_event.y.0, boundaries);
        let obj_id = get_bga_obj_id(&bga_event.id);
        bga_events.push(BmsonBgaExtension {
            position: bmson_object_position(time)?,
            bmp_key: obj_id.as_u16(),
            kind: BmsonBgaKind::Layer,
        });
        bms.bmp.bga_changes.insert(time, BgaObj { time, id: obj_id, layer: BgaLayer::Overlay });
    }
    for bga_event in &bmson.bga.poor_events {
        let time = pulse_to_obj_time(bga_event.y.0, boundaries);
        let obj_id = get_bga_obj_id(&bga_event.id);
        bga_events.push(BmsonBgaExtension {
            position: bmson_object_position(time)?,
            bmp_key: obj_id.as_u16(),
            kind: BmsonBgaKind::Poor,
        });
        bms.bmp.bga_changes.insert(time, BgaObj { time, id: obj_id, layer: BgaLayer::Poor });
    }

    Ok(bga_events)
}

/// ObjTime reduces the fraction first, so even a high resolution can fit.
pub(super) fn bmson_object_position(time: ObjTime) -> Result<BmsonObjectPosition, ImportError> {
    let narrow = |value| {
        u32::try_from(value).map_err(|_| ImportError::InvalidTiming {
            message: format!(
                "BMSON position {} + {}/{} exceeds the 32-bit position range",
                time.track().0,
                time.numerator(),
                time.denominator().get()
            ),
        })
    };
    Ok(BmsonObjectPosition {
        measure: narrow(time.track().0)?,
        numerator: narrow(time.numerator())?,
        denominator: narrow(time.denominator().get())?,
    })
}

pub(super) fn bmson_sound_slice_plan(
    channel: &SoundChannel<'_>,
    metric_times_us: &HashMap<u64, u64>,
) -> Vec<(u64, SoundSlice, u64, Option<u64>)> {
    let mut positions = channel.notes.iter().map(|note| (note.y.0, note.c)).collect::<Vec<_>>();
    positions.sort_by_key(|(pulse, _)| *pulse);
    positions.dedup_by_key(|(pulse, _)| *pulse);

    let mut start_us = 0_u64;
    let mut origin = positions.first().map_or(0, |(pulse, _)| *pulse);
    let mut slices = Vec::with_capacity(positions.len());
    for (index, &(pulse, continues)) in positions.iter().enumerate() {
        if !continues {
            start_us = 0;
            origin = pulse;
        }
        let duration_us = positions.get(index + 1).and_then(|&(next_pulse, next_continues)| {
            next_continues
                .then(|| metric_times_us[&next_pulse].saturating_sub(metric_times_us[&pulse]))
        });
        let end = positions.get(index + 1).and_then(|&(next, continues)| continues.then_some(next));
        slices.push((pulse, SoundSlice { start_us, duration_us }, origin, end));
        if let Some(duration_us) = duration_us {
            start_us = start_us.saturating_add(duration_us);
        }
    }
    slices
}

pub(super) fn bmson_metric_times_us(
    bmson: &Bmson<'_>,
    target_pulses: impl IntoIterator<Item = u64>,
) -> HashMap<u64, u64> {
    let resolution = bmson.info.resolution.get().max(1);
    let mut targets = target_pulses.into_iter().collect::<Vec<_>>();
    targets.sort_unstable();
    targets.dedup();

    let mut bpm_by_pulse = HashMap::new();
    let mut stop_durations_by_pulse = HashMap::<u64, Vec<u64>>::new();
    for event in &bmson.bpm_events {
        // 同一 pulse の BPM は source order の最後の定義が有効。
        bpm_by_pulse.insert(event.y.0, event.bpm.get().max(1.0));
    }
    for event in &bmson.stop_events {
        stop_durations_by_pulse.entry(event.y.0).or_default().push(event.duration);
    }

    let mut event_pulses =
        bpm_by_pulse.keys().chain(stop_durations_by_pulse.keys()).copied().collect::<Vec<_>>();
    event_pulses.sort_unstable();
    event_pulses.dedup();

    let mut current_pulse = 0_u64;
    let mut current_time = 0_u64;
    let mut current_bpm = bmson.info.init_bpm.get().max(1.0);
    let mut event_index = 0;
    let mut times = HashMap::with_capacity(targets.len());

    for target_pulse in targets {
        while event_pulses.get(event_index).is_some_and(|pulse| *pulse < target_pulse) {
            let pulse = event_pulses[event_index];
            current_time = current_time.saturating_add(bmson_pulse_span_us(
                pulse.saturating_sub(current_pulse),
                resolution,
                current_bpm,
            ));
            current_pulse = pulse;
            if let Some(bpm) = bpm_by_pulse.get(&pulse) {
                current_bpm = *bpm;
            }
            if let Some(durations) = stop_durations_by_pulse.get(&pulse) {
                for &duration in durations {
                    current_time = current_time.saturating_add(bmson_pulse_span_us(
                        duration,
                        resolution,
                        current_bpm,
                    ));
                }
            }
            event_index += 1;
        }

        times.insert(
            target_pulse,
            current_time.saturating_add(bmson_pulse_span_us(
                target_pulse.saturating_sub(current_pulse),
                resolution,
                current_bpm,
            )),
        );
    }

    times
}

fn bmson_pulse_span_us(pulses: u64, resolution: u64, bpm: f64) -> u64 {
    let us = pulses as f64 * 60_000_000.0 / resolution.max(1) as f64 / bpm.max(1.0);
    us.round().clamp(0.0, u64::MAX as f64) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulse_to_obj_time_uses_irregular_measure_lengths() {
        let boundaries = MeasureBoundaries {
            starts: vec![0, 960, 1_680, 2_640],
            default_step: 960,
            section_measures: 0..4,
        };
        let time = pulse_to_obj_time(1_680, &boundaries);
        assert_eq!(time.track().0, 2);
        assert_eq!(time.numerator(), 0);
    }

    #[test]
    fn pulse_to_obj_time_supports_three_four_meter() {
        let boundaries = build_measure_boundaries(
            Some(&[
                BarLine { y: bms_rs::bmson::pulse::PulseNumber(720) },
                BarLine { y: bms_rs::bmson::pulse::PulseNumber(1_440) },
            ]),
            240,
            1_000,
        )
        .unwrap();
        assert_eq!(boundaries.section_measures, 1..3);
        let time = pulse_to_obj_time(720, &boundaries);
        assert_eq!(time.track().0, 1);
        assert_eq!(time.numerator(), 0);
    }

    #[test]
    fn build_measure_boundaries_defaults_to_common_time() {
        let boundaries = build_measure_boundaries(None, 240, 2_000).unwrap();
        assert_eq!(boundaries.starts, vec![0, 960, 1_920, 2_880]);
        assert!(boundaries.section_measures.is_empty());
    }

    #[test]
    fn explicit_section_range_excludes_duplicates_and_generated_tail() {
        use bms_rs::bmson::pulse::PulseNumber;

        let lines = [720, 0, 720].map(|y| BarLine { y: PulseNumber(y) });
        let boundaries = build_measure_boundaries(Some(&lines), 240, 2_000).unwrap();
        assert_eq!(boundaries.starts, [0, 720, 1_680, 2_640]);
        assert_eq!(boundaries.section_measures, 0..2);
    }

    #[test]
    fn build_measure_boundaries_limits_explicit_lines_and_generated_tail() {
        use bms_rs::bmson::pulse::PulseNumber;

        let mut lines: Vec<_> =
            (0..=MAX_BMSON_MEASURES).map(|pulse| BarLine { y: PulseNumber(pulse) }).collect();
        assert!(build_measure_boundaries(Some(&lines), 240, MAX_BMSON_MEASURES).is_err());
        lines.pop();
        assert!(build_measure_boundaries(Some(&lines), 240, MAX_BMSON_MEASURES).is_ok());
        assert!(build_measure_boundaries(Some(&lines), 240, MAX_BMSON_MEASURES + 960).is_err());
    }

    #[test]
    fn build_measure_boundaries_does_not_extend_zero_resolution() {
        let boundaries = build_measure_boundaries(None, 0, u64::MAX).unwrap();
        assert_eq!(boundaries.starts, vec![0]);
    }

    #[test]
    fn metric_time_cache_matches_bpm_and_stop_segment_rounding() {
        let json = r#"{
            "version":"1.0.0",
            "info":{"title":"t","artist":"a","genre":"g","level":1,"init_bpm":120,"resolution":240},
            "bpm_events":[{"y":240,"bpm":240}],
            "stop_events":[{"y":480,"duration":240},{"y":480,"duration":120}],
            "sound_channels":[]
        }"#;
        let bmson = bms_rs::bmson::parse_bmson(json).bmson.unwrap();

        let times = bmson_metric_times_us(&bmson, [0, 240, 480, 720]);

        assert_eq!(times[&0], 0);
        assert_eq!(times[&240], 500_000);
        assert_eq!(times[&480], 750_000);
        assert_eq!(times[&720], 1_375_000);
    }
}
