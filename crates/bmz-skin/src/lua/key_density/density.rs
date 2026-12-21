//! Continuous-time filters for the beatoraja 0.9.0 input graph.
//! All internal times and time constants use microseconds.
use std::collections::BTreeMap;

use super::registry::Lanes;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Instant,
    Smooth,
    Corrected,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Parameters {
    pub lanes: Lanes,
    pub kind: Kind,
    pub tau: i64,
    pub delay: i64,
}

#[derive(Clone)]
pub(super) struct Density {
    pub params: Parameters,
    pub current: f64,
    pub peak: f64,
    pub after: [Option<f64>; 2],
    time: Option<i64>,
    smooth: BTreeMap<usize, Smooth>,
    delayed: Delayed,
}

#[derive(Clone, Default)]
struct Smooth {
    value: f64,
    drive: f64,
}

#[derive(Clone, Default)]
struct Delayed {
    previous: BTreeMap<usize, i64>,
    // An interval contributes a constant rate between two endpoints. Coalesce
    // coincident changes instead of scanning every interval at every sample.
    changes: BTreeMap<i64, f64>,
    rate: f64,
}

impl Delayed {
    fn press(&mut self, lane: usize, time: i64, delay: i64) {
        let Some(prev) = self.previous.insert(lane, time) else { return };
        // The Rust allocations are outside Lua's memory quota. Retain at most
        // two endpoints for each of the 4096 presses in a full input history.
        if self.changes.len() > 8192 - 2 {
            return;
        }
        let length = time.saturating_sub(prev).clamp(1, delay);
        let end = time.saturating_add(delay);
        let start = end.saturating_sub(length).max(time);
        if start < end {
            let rate = 1.0 / length as f64;
            *self.changes.entry(start).or_default() += rate;
            *self.changes.entry(end).or_default() -= rate;
        }
    }

    fn advance(&mut self, mut value: f64, tau: f64, mut from: i64, to: i64) -> f64 {
        while let Some((&at, _)) = self.changes.first_key_value()
            && at <= to
        {
            let (_, delta) = self.changes.pop_first().unwrap();
            value = self.integrate(value, tau, from, at);
            self.rate += delta;
            from = at;
        }
        if self.changes.is_empty() {
            self.rate = 0.0;
        }
        self.integrate(value, tau, from, to)
    }

    fn integrate(&self, value: f64, tau: f64, from: i64, to: i64) -> f64 {
        let x = -(to.saturating_sub(from) as f64) / tau;
        (value * x.exp() - self.rate * tau * x.exp_m1()).max(0.0)
    }
}

impl Density {
    pub fn new(params: Parameters) -> Self {
        Self {
            params,
            current: 0.0,
            peak: 0.0,
            after: [None; 2],
            time: None,
            smooth: BTreeMap::new(),
            delayed: Delayed::default(),
        }
    }

    pub fn press(&mut self, lane: usize, time: i64) {
        self.decay_to(time);
        match self.params.kind {
            Kind::Instant => self.current += 1.0,
            Kind::Smooth => {
                // Clamp each lane independently before summing the response.
                let lane = self.smooth.entry(lane).or_default();
                lane.drive += 1.0;
                if lane.value < lane.drive {
                    self.current += lane.drive - lane.value;
                    lane.value = lane.drive;
                }
            }
            Kind::Corrected => self.delayed.press(lane, time, self.params.delay),
        }
        self.peak = self.peak.max(self.current);
        self.after = [Some(self.current), self.after[0]];
    }

    pub fn advance(&mut self, time: i64) {
        self.decay_to(time);
        self.peak = self.peak.max(self.current);
    }

    fn decay_to(&mut self, time: i64) {
        let Some(from) = self.time.replace(time) else { return };
        if time == from {
            return;
        }
        let tau = self.params.tau as f64;
        let x = time.saturating_sub(from) as f64 / tau;
        match self.params.kind {
            // All selected lanes have the same decay constant.
            Kind::Instant => self.current *= (-x).exp(),
            Kind::Smooth => {
                let e = (-x).exp();
                self.current = 0.0;
                for lane in self.smooth.values_mut() {
                    lane.value = (lane.value + lane.drive * x) * e;
                    lane.drive *= e;
                    self.current += lane.value;
                }
            }
            Kind::Corrected => {
                self.current = self.delayed.advance(self.current, tau, from, time);
            }
        }
    }
}
