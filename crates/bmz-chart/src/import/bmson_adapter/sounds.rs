//! BMSON has one independent sound region per channel and pulse. BMS ObjId
//! cannot represent all of them, so emit the intermediate audio objects directly.
use std::collections::{HashMap, HashSet};

use super::*;
use crate::import::bmson_timing::{
    MeasureBoundaries, bmson_metric_times_us, bmson_sound_slice_plan,
};
use crate::import::intermediate::{IntermediateLayeredSound, MetricSoundSlice, WavDef};

#[derive(Default)]
pub(super) struct BmsonSounds {
    pub objects: Vec<IntermediateObject>,
    pub layered: Vec<IntermediateLayeredSound>,
    pub wavs: Vec<WavDef>,
    pub metric: Vec<MetricSoundSlice>,
}

fn wav_keys() -> impl Iterator<Item = u16> {
    // Keep the old base36-first allocation and sorted SoundId order for
    // existing charts. EXTRA NOTE breaks ties with those IDs.
    ObjId::all_values().map(ObjId::as_u16).chain(62 * 62..=u16::MAX)
}

pub(super) fn build(
    bmson: &Bmson<'_>,
    boundaries: &MeasureBoundaries,
    layout: BmsonLaneLayout,
    hln_notes: &HashSet<(usize, usize)>,
) -> Result<BmsonSounds, ImportError> {
    let mut sounds = BmsonSounds::default();
    let mut keys = wav_keys();
    let mut add_sound = |path: &str, slice| {
        let key = keys.next().ok_or(ImportError::TooManyBmsonSounds)?;
        sounds.wavs.push(WavDef { key, path: PathBuf::from(path), slice });
        Ok::<_, ImportError>(key)
    };
    let metric_times = bmson_metric_times_us(
        bmson,
        bmson.sound_channels.iter().flat_map(|channel| channel.notes.iter().map(|note| note.y.0)),
    );
    let mut channel_keys = Vec::with_capacity(bmson.sound_channels.len());
    let mut up_keys = HashMap::new();
    for (index, channel) in bmson.sound_channels.iter().enumerate() {
        let mut by_pulse = HashMap::new();
        for (pulse, slice, origin, end) in bmson_sound_slice_plan(channel, &metric_times) {
            let wav_key = add_sound(&channel.name, Some(slice))?;
            by_pulse.insert(pulse, wav_key);
            sounds.metric.push(MetricSoundSlice {
                wav_key,
                channel: index as u32,
                resolution: bmson.info.resolution.get(),
                pulse,
                origin,
                end,
            });
        }
        // End sounds can precede or follow the start channel in the file.
        for note in &channel.notes {
            if note.up == Some(true) {
                up_keys.insert((note.x, note.y.0), by_pulse[&note.y.0]);
            }
        }
        channel_keys.push(by_pulse);
    }

    let mut seen = HashMap::new();
    let mut push = |pulse, kind| {
        let time = pulse_to_obj_time(pulse, boundaries);
        sounds.objects.push(IntermediateObject {
            measure: time.track().0 as u32,
            position_num: time.numerator() as u32,
            position_den: time.denominator().get() as u32,
            kind,
        });
    };
    for (channel_index, (channel, by_pulse)) in
        bmson.sound_channels.iter().zip(channel_keys).enumerate()
    {
        for (note_index, note) in channel.notes.iter().enumerate() {
            if note.up == Some(true) {
                continue;
            }
            let pulse = note.y.0;
            let wav_key = by_pulse[&pulse];
            let Some(x) = note.x else {
                push(pulse, IntermediateObjectKind::Bgm { wav_key });
                continue;
            };
            let Some(lane) = bmson_lane(x.get(), layout) else {
                // jbms-parser plays out-of-range keyboard notes as background sounds.
                // Only sound_channels has this fallback, not mines or invisible keys.
                if matches!(layout, BmsonLaneLayout::Keyboard(_)) {
                    push(pulse, IntermediateObjectKind::Bgm { wav_key });
                }
                continue;
            };
            if let Some(&first_channel) = seen.get(&(lane, pulse)) {
                if first_channel != channel_index {
                    let time = pulse_to_obj_time(pulse, boundaries);
                    sounds.layered.push(IntermediateLayeredSound {
                        lane,
                        measure: time.track().0 as u32,
                        position_num: time.numerator() as u32,
                        position_den: time.denominator().get() as u32,
                        wav_key,
                    });
                }
                continue;
            }
            seen.insert((lane, pulse), channel_index);
            if note.l == 0 {
                push(pulse, IntermediateObjectKind::VisibleNote { lane, wav_key: Some(wav_key) });
                continue;
            }
            let mode = if hln_notes.contains(&(channel_index, note_index)) {
                Some(LongNoteMode::Hln)
            } else {
                note.t.map(map_ln_mode)
            };
            push(
                pulse,
                IntermediateObjectKind::LongChannelNote {
                    lane,
                    wav_key: Some(wav_key),
                    mode,
                    explicit_end_sound: false,
                },
            );
            let end = pulse.saturating_add(note.l);
            let up = up_keys.get(&(note.x, end)).copied();
            push(
                end,
                IntermediateObjectKind::LongChannelNote {
                    lane,
                    wav_key: Some(up.unwrap_or(wav_key)),
                    mode: None,
                    explicit_end_sound: up.is_some(),
                },
            );
        }
    }
    for channel in &bmson.mine_channels {
        let key = add_sound(&channel.name, None)?;
        let wav_key = (!channel.name.trim().is_empty()).then_some(key);
        for event in &channel.notes {
            if let Some(lane) = event.x.and_then(|x| bmson_lane(x.get(), layout)) {
                push(
                    event.y.0,
                    IntermediateObjectKind::MineNote { lane, wav_key, damage: event.damage.get() },
                );
            }
        }
    }
    for channel in &bmson.key_channels {
        let wav_key = add_sound(&channel.name, None)?;
        for event in &channel.notes {
            let kind = match event.x {
                Some(x) => {
                    let Some(lane) = bmson_lane(x.get(), layout) else { continue };
                    IntermediateObjectKind::InvisibleNote { lane, wav_key: Some(wav_key) }
                }
                None if matches!(layout, BmsonLaneLayout::Keyboard(_)) => continue,
                None => IntermediateObjectKind::Bgm { wav_key },
            };
            push(event.y.0, kind);
        }
    }
    sounds.wavs.sort_unstable_by_key(|wav| wav.key);
    Ok(sounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bmson_sound_keys_are_unique_nonzero_and_bounded() {
        let mut keys = wav_keys();
        let mut assigned: Vec<_> = keys.by_ref().collect();
        assigned.sort_unstable();
        assert!(assigned.into_iter().eq(1..=u16::MAX));
        assert_eq!(keys.next(), None);
    }
}
