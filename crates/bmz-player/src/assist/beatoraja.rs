//! beatoraja 0.9.0 ChartScoringPlan for imported recordings. Native BMZ
//! assists have different random draws, EXTRA NOTE depth and placement order.

use super::*;
use anyhow::{Result, ensure};
use bmz_chart::model::{BarLine, BgaEventKind, ChartMetadata};
use bmz_core::ids::SoundId;
use bmz_core::key_mode::SourceKeyMode;
use bmz_core::lane::LANE_COUNT;
use serde::{Deserialize, Deserializer, Serialize};

// ReplayData.ChartModifiers uses zero defaults. In particular an omitted
// longnoteRate is 0, even though PlayerConfig starts at 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RecordedChartModifiers {
    seed: i64,
    scroll_mode: i32,
    scroll_section: i32,
    #[serde(deserialize_with = "finite_rate")]
    scroll_rate: f64,
    longnote_mode: i32,
    #[serde(deserialize_with = "finite_rate")]
    longnote_rate: f64,
    mine_mode: i32,
    // The upstream modifier records this value but does not use it.
    extranote_type: i32,
    extranote_depth: i32,
    extranote_scratch: bool,
}

// Both floating-point fields are private and cannot contain NaN.
impl Eq for RecordedChartModifiers {}

fn finite_rate<'de, D: Deserializer<'de>>(de: D) -> Result<f64, D::Error> {
    let value = f64::deserialize(de)?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(serde::de::Error::custom("non-finite beatoraja chartModifiers rate"))
    }
}

impl RecordedChartModifiers {
    pub(crate) fn active(&self) -> bool {
        self.scroll_mode != 0
            || self.longnote_mode != 0
            || self.mine_mode != 0
            || self.extranote_depth != 0
    }

    pub(crate) fn validate(self) -> Result<()> {
        ensure!((0..=2).contains(&self.scroll_mode), "invalid chartModifiers.scrollMode");
        if self.scroll_mode == 2 {
            ensure!(
                (1..=1024).contains(&self.scroll_section),
                "invalid chartModifiers.scrollSection"
            );
            ensure!((0.0..=1.0).contains(&self.scroll_rate), "invalid chartModifiers.scrollRate");
        }
        ensure!((0..=5).contains(&self.longnote_mode), "invalid chartModifiers.longnoteMode");
        if self.longnote_mode != 0 {
            ensure!(
                (0.0..=1.0).contains(&self.longnote_rate),
                "invalid chartModifiers.longnoteRate"
            );
        }
        ensure!((0..=4).contains(&self.mine_mode), "invalid chartModifiers.mineMode");
        ensure!((0..=100).contains(&self.extranote_depth), "invalid chartModifiers.extranoteDepth");
        Ok(())
    }

    pub(crate) fn validate_source_mode(self, mode: SourceKeyMode) -> Result<()> {
        // The UE 6K projection omits lanes on which beatoraja can place
        // mines and EXTRA NOTE, changing both draw order and scored notes.
        ensure!(
            mode != SourceKeyMode::K6 || (self.mine_mode <= 1 && self.extranote_depth == 0),
            "beatoraja chartModifiers cannot add mines or EXTRA NOTE to a 6K projection"
        );
        Ok(())
    }

    pub(crate) fn validate_chart(self, chart: &PlayableChart) -> Result<()> {
        self.validate()?;
        self.validate_source_mode(chart.source_key_mode())?;
        Self::validate_chart_features(
            chart.metadata.has_conditional(),
            !chart.metadata.free_zones.is_empty(),
        )
    }

    pub(crate) fn validate_chart_features(conditional: bool, free_zone: bool) -> Result<()> {
        ensure!(
            !conditional && !free_zone,
            "beatoraja chartModifiers require a fixed chart without free zones"
        );
        Ok(())
    }

    pub(crate) fn apply(
        self,
        chart: &mut PlayableChart,
        options: AssistOptionConfig,
    ) -> AssistRuntime {
        // PlayerResource fixes TOTAL once the source LN policy is known.
        // GrooveGauge divides that value by the *modified* scoring count.
        if self.active() {
            chart.metadata.beatoraja_modifier_total =
                Some(bmz_gameplay::gauge::gauge_total_for_play(
                    &chart.metadata,
                    bmz_gameplay::score::scored_note_count(chart),
                    RuleMode::Beatoraja,
                ));
        }
        let mut runtime = AssistRuntime {
            configured_mask: configured_mask(options.replay_display_options()),
            judge_area: options.judge_area,
            mark_note: options.mark_note,
            scroll_mode: i64::from(self.scroll_mode),
            long_note_mode: i64::from(self.longnote_mode),
            mine_mode: i64::from(self.mine_mode),
            extra_note_depth: self.extranote_depth as u8,
            ..Default::default()
        };
        for (enabled, mask) in [
            (self.scroll_mode == 1, CONSTANT_MASK),
            (self.longnote_mode == 1, LEGACY_NOTE_MASK),
            (self.mine_mode == 1, NO_MINE_MASK),
            (self.extranote_depth > 0, EXTRA_NOTE_MASK),
        ] {
            if enabled {
                runtime.configured_mask |= mask;
            }
        }
        let before = scored_head_count(chart);
        let mut lanes = chart.layout_key_mode().active_lanes().to_vec();
        if chart.metadata.bmson_source.as_ref().is_some_and(|source| source.popn_5k) {
            // The PMS input and skin layout is 9K, but the model still visits five lanes.
            lanes.truncate(5);
        }
        // The model visits the scratch after the keys on each side.
        if lanes.first() == Some(&Lane::Scratch) {
            let per_side =
                if chart.layout_key_mode().is_double() { lanes.len() / 2 } else { lanes.len() };
            lanes[..per_side].rotate_left(1);
        }
        // Modifier passes retain the original time lines, even if an LN end,
        // a mine or a scroll change is removed by an earlier pass.
        let mut timeline =
            if self.longnote_mode != 0 || self.mine_mode > 1 || self.extranote_depth > 0 {
                source_timeline(chart)
            } else {
                Vec::new()
            };
        match self.scroll_mode {
            1 => {
                // CONSTANT reads the first TimeLine after the start margin
                // has been inserted. A BPM change at zero can override #BPM.
                for event in chart.timing_events.iter().take_while(|e| e.time == TimeUs(0)) {
                    if let TimingEventKind::BpmChange { bpm } = event.kind {
                        chart.metadata.initial_bpm = bpm;
                    }
                }
                if remove_scroll_changes(chart) {
                    mark_effect(&mut runtime, CONSTANT_MASK, AssistLevel::LightAssist);
                }
                let timing = TimingMap::from_chart_timing_events(chart.metadata.initial_bpm, &[]);
                for (time, position) in &mut timeline {
                    *position = constant_position(&timing, *time);
                }
            }
            2 => self.add_scroll(chart),
            _ => {}
        }
        if self.longnote_mode != 0 && self.long_notes(chart, &timeline, &lanes) {
            mark_effect(&mut runtime, LEGACY_NOTE_MASK, AssistLevel::Assist);
        }
        if self.mine_mode == 1 && remove_mines(chart) {
            mark_effect(&mut runtime, NO_MINE_MASK, AssistLevel::LightAssist);
        }
        if (self.mine_mode > 1 || self.extranote_depth > 0)
            && self.add_mines_and_extra(chart, &timeline, &lanes)
        {
            mark_effect(&mut runtime, EXTRA_NOTE_MASK, AssistLevel::Assist);
        }
        apply_scored_note_delta(chart, before);
        runtime
    }

    fn add_scroll(self, chart: &mut PlayableChart) {
        let base = initial_scroll_factor(chart);
        let mut rng = JavaRandom::new(self.seed ^ 0x5343_524f_4c4c);
        let interval = self.scroll_section as usize;
        let mut changes = source_sections(&chart.metadata, &chart.bar_lines)
            .skip(interval - 1)
            .step_by(interval)
            .peekable();
        chart.scroll_events.clear();
        // A BMSON origin need not be a section line, even with interval 1.
        if base != 1.0 && changes.peek().is_none_or(|line| line.scroll_tick() != 0.0) {
            chart.scroll_events.push(ScrollEvent {
                tick: ChartTick(0),
                sub_tick: 0,
                time: TimeUs(0),
                factor: base,
            });
        }
        for line in changes {
            let factor =
                base * (1.0 + rng.next_double() * self.scroll_rate * 2.0 - self.scroll_rate);
            chart.scroll_events.push(ScrollEvent {
                tick: line.tick,
                sub_tick: line.sub_tick,
                time: line.time,
                factor,
            });
        }
    }

    fn long_notes(self, chart: &mut PlayableChart, timeline: &[Position], lanes: &[Lane]) -> bool {
        let mut rng = JavaRandom::new(self.seed);
        let mut next_id = next_note_id(chart);
        let mut added = Vec::new();
        let mut removed = BTreeSet::new();
        let mut assist = false;
        for (index, &(time, _)) in timeline.iter().enumerate() {
            for &lane in lanes {
                let notes = &mut chart.lane_notes[lane.index()];
                let Some(i) = visible_index(notes, time) else { continue };
                if self.longnote_mode == 1 {
                    // Ends also consume a draw but follow the head's result.
                    if matches!(notes[i].kind, NoteKind::LongStart | NoteKind::LongEnd)
                        && rng.next_double() < self.longnote_rate
                        && notes[i].kind == NoteKind::LongStart
                    {
                        removed.insert(notes[i].id);
                        notes[i].kind = NoteKind::Tap;
                        notes[i].layered_sounds.clear();
                        assist = true;
                    }
                    continue;
                }
                let Some(&(end_time, (tick, sub))) = timeline.get(index + 1) else { continue };
                if notes[i].kind != NoteKind::Tap
                    || visible_index(notes, end_time).is_some()
                    || rng.next_double() >= self.longnote_rate
                {
                    continue;
                }
                let kind = if self.longnote_mode == 5 {
                    (rng.next_double() * 3.0) as i32 + 2
                } else {
                    self.longnote_mode
                };
                let mode = match kind {
                    2 => LongNoteMode::Ln,
                    3 => LongNoteMode::Cn,
                    _ => LongNoteMode::Hcn,
                };
                assist |= mode != LongNoteMode::Ln;
                notes[i].layered_sounds.clear();
                let (end, pair) = make_long_note(&mut notes[i], mode, next_id, end_time, tick, sub);
                next_id.0 = next_id.0.saturating_add(1);
                added.push(end);
                chart.long_notes.push(pair);
            }
        }
        if !removed.is_empty() {
            let mut ends = BTreeSet::new();
            chart.long_notes.retain(|pair| {
                if removed.contains(&pair.start_note_id) {
                    ends.insert(pair.end_note_id);
                    false
                } else {
                    true
                }
            });
            for lane in &mut chart.lane_notes {
                lane.retain(|note| !ends.contains(&note.id));
            }
            reset_removed_ln_slices(chart, &removed);
        }
        if !added.is_empty() {
            chart.metadata.long_note_mode_defined = true;
            append_notes(chart, added);
        }
        assist
    }

    fn add_mines_and_extra(
        self,
        chart: &mut PlayableChart,
        timeline: &[Position],
        lanes: &[Lane],
    ) -> bool {
        let mut rng = JavaRandom::new(self.seed ^ 0x4d49_4e45);
        let mut held = [false; LANE_COUNT];
        let mut next_id = next_note_id(chart);
        let mut added = Vec::new();
        let mut last_sound = [None; LANE_COUNT];
        let mut offset = 0;
        let mut sounds = if self.extranote_depth > 0 {
            std::mem::take(&mut chart.bgm_events)
        } else {
            Vec::new()
        }
        .into_iter()
        .peekable();
        let mut extra = false;
        for &(time, (tick, sub_tick)) in timeline {
            let mut blank = [false; LANE_COUNT];
            for (key, &lane) in lanes.iter().enumerate() {
                let notes = &chart.lane_notes[lane.index()];
                if let Some(i) = visible_index(notes, time) {
                    match notes[i].kind {
                        NoteKind::LongStart => held[key] = true,
                        NoteKind::LongEnd => held[key] = false,
                        _ => {}
                    }
                } else {
                    blank[key] = !held[key];
                }
            }
            let mut mines = [false; LANE_COUNT];
            for key in 0..lanes.len() {
                mines[key] = blank[key]
                    && match self.mine_mode {
                        2 => rng.next_double() > 0.9,
                        3 => {
                            (key > 0 && !blank[key - 1])
                                || (key + 1 < lanes.len() && !blank[key + 1])
                        }
                        4 => true,
                        _ => false,
                    };
            }
            // ExtraNoteModifier computes blanks once per time line. A later
            // BGM sound may replace an earlier addition at the same position.
            let mut placed: [Option<SoundId>; LANE_COUNT] = [None; LANE_COUNT];
            for _ in 0..self.extranote_depth {
                let Some(sound) = sounds.peek().filter(|event| event.time == time).map(|e| e.sound)
                else {
                    break;
                };
                for _ in 1..lanes.len() {
                    if last_sound[offset].is_some_and(|last| same_wav(&chart.metadata, last, sound))
                    {
                        break;
                    }
                    offset = (offset + 1) % lanes.len();
                }
                if let Some(key) =
                    (0..lanes.len()).map(|n| (offset + n) % lanes.len()).find(|&key| {
                        blank[key]
                            && !mines[key]
                            && (self.extranote_scratch || !lanes[key].is_scratch_or_wheel())
                    })
                {
                    placed[key] = Some(sound);
                    last_sound[key] = Some(sound);
                    sounds.next();
                    extra = true;
                }
            }
            while let Some(event) = sounds.next_if(|event| event.time == time) {
                chart.bgm_events.push(event);
            }
            for (key, &lane) in lanes.iter().enumerate() {
                if mines[key] || placed[key].is_some() {
                    added.push(NoteEvent {
                        id: next_id,
                        lane,
                        kind: if mines[key] { NoteKind::Mine } else { NoteKind::Tap },
                        tick,
                        sub_tick,
                        time,
                        sound: placed[key],
                        layered_sounds: Vec::new(),
                        damage: mines[key].then_some(10.0),
                    });
                    next_id.0 = next_id.0.saturating_add(1);
                }
            }
        }
        chart.bgm_events.extend(sounds);
        append_notes(chart, added);
        extra
    }
}

type Position = (TimeUs, (ChartTick, u32));

// LongNoteModifier constructs NormalNote(wav), dropping the BMSON slice.
// BGM and other notes can share the old SoundId, so only remap the new taps.
fn reset_removed_ln_slices(chart: &mut PlayableChart, heads: &BTreeSet<NoteId>) {
    let Some(source) = &mut chart.metadata.bmson_source else { return };
    let is_sliced = |sound: &bmz_chart::model::SoundAssetRef| {
        sound.slice.is_some_and(|slice| slice.start_us != 0 || slice.duration_us.is_some())
    };
    let mut whole = BTreeMap::new();
    for (sound, &channel) in chart.sounds.iter().zip(&source.sound_channels) {
        if let Some(channel) = channel
            && !is_sliced(sound)
        {
            whole.entry(channel).or_insert(sound.id);
        }
    }
    for note in chart.lane_notes.iter_mut().flatten() {
        if !heads.contains(&note.id) {
            continue;
        }
        let Some(id) = note.sound else { continue };
        // HLN and release gates can append private copies after channel indexing.
        let original = chart.metadata.isolated_sound_sources.get(&id.0).copied().unwrap_or(id.0);
        let Some(&Some(channel)) = source.sound_channels.get(original as usize) else { continue };
        let sound = &chart.sounds[original as usize];
        if is_sliced(sound) {
            note.sound = Some(*whole.entry(channel).or_insert_with(|| {
                let mut asset = chart.sounds[original as usize].clone();
                let id = SoundId(chart.sounds.len() as u32);
                asset.id = id;
                asset.slice = None;
                chart.sounds.push(asset);
                let channels = &mut std::sync::Arc::make_mut(source).sound_channels;
                channels.resize(id.0 as usize, None);
                channels.push(Some(channel));
                id
            }));
        }
    }
}

fn same_wav(metadata: &ChartMetadata, left: SoundId, right: SoundId) -> bool {
    if left == right {
        return true;
    }
    let Some(source) = &metadata.bmson_source else { return false };
    let channel = |id: SoundId| source.sound_channels.get(id.0 as usize).copied().flatten();
    channel(left).is_some_and(|id| channel(right) == Some(id))
}

fn source_sections<'a>(
    metadata: &'a ChartMetadata,
    bars: &'a [BarLine],
) -> impl Iterator<Item = &'a BarLine> {
    // BMZ numbers the artificial leading bar as measure 0. The original
    // section numbers all shift by one, including BMSON's explicit lines.
    let shift = u32::from(metadata.start_note_margin.0 > 0);
    bars.iter().filter(move |bar| {
        bar.measure.checked_sub(shift).is_some_and(|measure| {
            metadata
                .bmson_source
                .as_ref()
                .is_none_or(|source| source.section_measures.contains(&measure))
        })
    })
}

fn source_timeline(chart: &PlayableChart) -> Vec<Position> {
    let mut rows = chart_object_rows(chart);
    for line in source_sections(&chart.metadata, &chart.bar_lines) {
        rows.entry(line.time).or_insert((line.tick, line.sub_tick));
    }
    // BMSONDecoder always creates a row at pulse zero, even for lines: [].
    // setStartNoteTime keeps that row and inserts a new, empty row at zero.
    rows.entry(TimeUs(0)).or_insert((ChartTick(0), 0));
    let margin = chart.metadata.start_note_margin;
    if margin.0 > 0 {
        let tick = bmz_chart::start_margin::margin_ticks_for(margin.0, chart.metadata.initial_bpm);
        rows.entry(margin).or_insert((ChartTick(tick), 0));
    }
    for event in &chart.speed_events {
        rows.entry(event.time).or_insert((event.tick, event.sub_tick));
    }
    for event in &chart.scroll_events {
        rows.entry(event.time).or_insert((event.tick, event.sub_tick));
    }
    for event in &chart.bga_events {
        // BMS #06 is a single animation on the section's first row.
        // jbms-parser ignores #0A. BMSON poor_events are timed individually.
        if chart.metadata.bmson_source.is_none()
            && matches!(event.kind, BgaEventKind::Poor | BgaEventKind::Layer2)
        {
            continue;
        }
        rows.entry(event.time).or_insert((event.tick, 0));
    }
    rows.into_iter().collect()
}

/// jbms-parser accumulates fractional measures and unrounded microseconds as
/// doubles. Truncating the result can put a row just before a millisecond
/// boundary that BMZ rounds up to. Keep those corrections local to shuffling.
pub(crate) fn shuffle_time_corrections(chart: &PlayableChart) -> BTreeMap<TimeUs, TimeUs> {
    use bmz_chart::model::{ChartSourceFormat, TimingEventKind};
    use bmz_chart::timing::{IMPORT_TICK_SCALE, TICKS_PER_MEASURE};
    let mut corrections = BTreeMap::new();
    if !matches!(chart.metadata.source_format, ChartSourceFormat::Bms | ChartSourceFormat::Pms)
        || chart.metadata.retimed_to_constant_bpm
    {
        return corrections;
    }
    let tick = |tick: ChartTick, sub| tick.0 as f64 * IMPORT_TICK_SCALE as f64 + f64::from(sub);
    let measure = f64::from(TICKS_PER_MEASURE) * IMPORT_TICK_SCALE as f64;
    let mut bars = source_sections(&chart.metadata, &chart.bar_lines)
        .map(|bar| tick(bar.tick, bar.sub_tick))
        .peekable();
    let Some(mut start) = bars.next() else { return corrections };
    let mut section_start = 0.0;
    let mut events = chart.timing_events.iter().peekable();
    let mut bpm = chart.metadata.initial_bpm;
    let mut micros = 0.0;
    let mut previous = 0.0;
    let margin = chart.metadata.start_note_margin;
    for (time, (whole, sub)) in source_timeline(chart) {
        let position = tick(whole, sub);
        if position < start {
            continue;
        }
        while let Some(next) = bars.next_if(|&bar| bar <= position) {
            section_start += (next - start) / measure;
            start = next;
        }
        let length = bars.peek().map_or(measure, |next| next - start);
        let section = section_start + (length / measure) * ((position - start) / length);
        micros += 240_000_000.0 * (section - previous) / bpm;
        previous = section;
        let truncated = (micros as i64).saturating_add(margin.0);
        // Position precision may have been lost in a transform. Never retime
        // an unrelated row or change the actual gameplay clock.
        if truncated.abs_diff(time.0) == 1 && truncated / 1_000 != time.0 / 1_000 {
            corrections.insert(time, TimeUs(truncated));
        }
        while let Some(event) = events.next_if(|event| event.time <= time) {
            match event.kind {
                TimingEventKind::BpmChange { bpm: new } => bpm = new,
                TimingEventKind::Stop { duration_us } => micros += duration_us as f64,
                TimingEventKind::BpmReflection => {}
            }
        }
    }
    corrections
}

fn visible_index(notes: &[NoteEvent], time: TimeUs) -> Option<usize> {
    let start = notes.partition_point(|note| note.time < time);
    (start..notes.len())
        .take_while(|&i| notes[i].time == time)
        .find(|&i| notes[i].kind != NoteKind::Invisible)
}

fn append_notes(chart: &mut PlayableChart, additions: Vec<NoteEvent>) {
    if additions.is_empty() {
        return;
    }
    for note in additions {
        chart.lane_notes[note.lane.index()].push(note);
    }
    for notes in &mut chart.lane_notes {
        notes.sort_by_key(|note| (note.time, note.id));
    }
}

#[cfg(test)]
mod tests;
