use super::*;

/// The EMA belongs to a scene and a visualizer, never to a draw pass or a frame cache.
#[derive(Debug, Clone, Default)]
pub(super) struct HitErrorVisualizerRuntime {
    entries: HashMap<String, EmaEntry>,
    averages: HashMap<String, EventAverage>,
}

#[derive(Debug, Clone, Default)]
struct EmaEntry {
    index: Option<usize>,
    last_ms: i32,
    value: i64,
}

impl HitErrorVisualizerRuntime {
    pub(super) fn advance(&mut self, document: &SkinDocument, state: &mut SkinDrawState) {
        state.hit_error_ema.clear();
        state.timing_average.clear();
        for (id, effects, alpha) in document
            .timingvisualizer
            .iter()
            .map(|v| (&v.id, &v.effects, v.alpha))
            .chain(document.hiterror_visualizer.iter().map(|v| (&v.id, &v.effects, v.alpha)))
        {
            if effects.average_method != Some(AverageMethod::Ema) {
                continue;
            }
            let entry = self.averages.entry(id.clone()).or_default();
            if let Some(value) = entry.advance(state, alpha, effects.average_smoothing.unwrap_or(0))
            {
                state.timing_average.insert(id.clone(), value);
            }
        }
        if document.hiterror_visualizer.is_empty() {
            self.entries.clear();
            return;
        }
        let bad = timing_judge_areas(state)[3];
        let index = state.hit_error_ring_index % state.hit_error_ring.len();
        let sample = state.hit_error_ring[index];
        for visualizer in &document.hiterror_visualizer {
            if visualizer.effects.average_method.is_some()
                || (visualizer.ema_mode == 0
                    && visualizer.effects.marker_image.is_none()
                    && visualizer.effects.marker_shape != Some(MarkerShape::Triangle)
                    && visualizer.effects.average_line != Some(true))
                || state.hit_error_ema.contains_key(&visualizer.id)
            {
                continue;
            }
            let entry = self.entries.entry(visualizer.id.clone()).or_default();
            if state.elapsed_ms < entry.last_ms {
                *entry = EmaEntry::default();
            }
            // SkinHitErrorVisualizer updates once when the recent-judgement index
            // changes, using the latest sample even if several hits arrived together.
            if entry.index != Some(index) {
                if sample != bmz_gameplay::hit_error::HIT_ERROR_EMPTY
                    && sample as f32 > bad.late_ms
                    && (sample as f32) < bad.early_ms
                {
                    let alpha = if visualizer.alpha.is_finite() {
                        visualizer.alpha.clamp(0.0, 1.0)
                    } else {
                        0.1
                    };
                    entry.value = entry
                        .value
                        .saturating_add((alpha * sample.saturating_sub(entry.value) as f32) as i64);
                }
                entry.index = Some(index);
            }
            entry.last_ms = state.elapsed_ms;
            state.hit_error_ema.insert(visualizer.id.clone(), entry.value);
        }
        self.entries.retain(|id, _| state.hit_error_ema.contains_key(id));
    }
}

/// Interpolate only at event boundaries, so intermediate draws do not feed back into the EMA.
#[derive(Debug, Clone, Default)]
struct EventAverage {
    sequence: u64,
    clock: i64,
    updated: i64,
    from: f32,
    target: f32,
}
impl EventAverage {
    fn position(&self, now: i64, duration: u32) -> f32 {
        if duration == 0 {
            return self.target;
        }
        self.from
            + (self.target - self.from)
                * (now.saturating_sub(self.updated) as f32 / duration as f32).clamp(0., 1.)
    }
    fn advance(&mut self, state: &SkinDrawState, alpha: f32, duration: u32) -> Option<f32> {
        let end = state.hit_sequence;
        let now = state.hit_clock_ms;
        let len = state.hit_error_ring.len() as u64;
        if now < self.clock || end < self.sequence || end - self.sequence > len {
            *self = Self::default();
        }
        self.clock = now;
        let first = self.sequence.max(end.saturating_sub(len));
        for seq in first..end {
            let i = (state.hit_error_ring_index + len as usize - ((end - 1 - seq) as usize))
                % len as usize;
            let at = state.hit_times_ms[i];
            if at > now {
                break;
            }
            self.from = self.position(at, duration);
            self.target += alpha.clamp(0., 1.) * (state.hit_error_ring[i] as f32 - self.target);
            self.updated = at;
            self.sequence = seq + 1;
        }
        (self.sequence > 0).then(|| self.position(now, duration))
    }
}
