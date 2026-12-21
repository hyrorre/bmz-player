//! One bounded set of computations per live Lua VM. The press history belongs
//! to the renderer. Sources retain indices, never references to a play session.
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use bmz_skin_document::{KeyLogPress, SkinKeyLogFrame};

use super::density::{Density, Parameters};

// Bound allocations and catch-up work in native code even for a 1 us interval
// or a long seek. Allocate only on registration, not per graph point read.
const MAX_SERIES: usize = 256;
const MAX_POINTS: usize = 8192;
const TOTAL_POINTS: usize = 65_536;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Lanes {
    pub side: i32,
    pub offset: i32,
}

impl Lanes {
    fn contains(self, key: KeyLogPress) -> bool {
        key.side as i32 == self.side && (self.offset < 0 || key.offset as i32 == self.offset)
    }
}

#[derive(Clone)]
pub(super) struct Trend {
    source: usize,
    interval: i64,
    next: Option<i128>,
    catch_up: usize,
    samples: VecDeque<f64>,
    sum: f64,
    pub max: f64,
    pub updated: bool,
}

impl Trend {
    fn new(source: usize, interval: i64, size: usize) -> Self {
        Self {
            source,
            interval,
            next: None,
            catch_up: 0,
            samples: vec![0.0; size].into(),
            sum: 0.0,
            max: 0.0,
            updated: false,
        }
    }

    // Only samples that can survive in the ring and one preceding sample are
    // needed after a pause. Use a wider next time so i64::MAX is terminal.
    fn schedule(&mut self, index: usize, time: i64, end: i64, queue: &mut Vec<(i64, usize)>) {
        let time = i128::from(time);
        let interval = i128::from(self.interval);
        let size = self.size() as i128;
        let next = self.next.get_or_insert(time + interval);
        let skip = (time - *next) / interval - size;
        *next += skip.max(0) * interval;
        while *next <= time {
            // Charge only real samples, not time skipped between inputs. A
            // long pause after a burst must not erase the burst's maximum.
            // After the work budget is spent, preserve the final ring.
            if self.catch_up == 0 {
                let skip = (i128::from(end) - *next) / interval - size;
                if skip > 0 {
                    *next += skip * interval;
                    continue;
                }
            } else {
                self.catch_up -= 1;
            }
            queue.push((*next as i64, index));
            *next += interval;
        }
    }

    fn push(&mut self, value: f64) {
        self.sum += value - self.samples.pop_front().unwrap();
        self.samples.push_back(value);
        self.updated = value > self.max;
        self.max = self.max.max(value);
    }

    pub fn size(&self) -> usize {
        self.samples.len()
    }

    pub fn sample(&self, index: i32) -> f64 {
        self.samples.get(index.saturating_sub(1) as usize).copied().unwrap_or_default()
    }

    pub fn average(&self) -> f64 {
        self.sum / self.size() as f64
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Distribution {
    pub lanes: Lanes,
    pub min: i32,
    pub max: i32,
    pub fineness: i32,
}

#[derive(Clone)]
pub(super) struct Renda {
    params: Distribution,
    previous: BTreeMap<usize, i64>,
    bins: Vec<u64>,
    pub peak: u64,
}

impl Renda {
    fn new(params: Distribution, size: usize) -> Self {
        Self { params, previous: BTreeMap::new(), bins: vec![0; size], peak: 1 }
    }

    pub fn size(&self) -> usize {
        self.bins.len()
    }

    pub fn bin(&self, index: i32) -> u64 {
        self.bins.get(index.saturating_sub(1) as usize).copied().unwrap_or_default()
    }

    fn press(&mut self, lane: usize, time: i64) {
        let Some(last) = self.previous.insert(lane, time) else { return };
        let index = self.bin_index(time.saturating_sub(last));
        self.bins[index] += 1;
        self.peak = self.peak.max(self.bins[index]);
    }

    // The edge bins include speeds outside the selected range. The half-bin
    // boundaries and the interior shift follow ModernChic / KeyDensityRegistry.
    fn bin_index(&self, interval: i64) -> usize {
        let interval = interval.max(1) as f64;
        let min = f64::from(self.params.min);
        let max = f64::from(self.params.max);
        let fineness = f64::from(self.params.fineness);
        if interval < 1_000_000.0 / (max - 0.5 / fineness) {
            return self.size() - 1;
        }
        if interval >= 1_000_000.0 / (min + 0.5 / fineness) {
            return 0;
        }
        let index = ((1_000_000.0 / interval - min + 1.5 / fineness) * fineness).floor();
        (index as usize).saturating_sub(2).min(self.size() - 1)
    }
}

#[derive(Clone, Default)]
pub(super) struct Registry {
    pub bound_time: Option<i64>,
    pub densities: Vec<Density>,
    pub trends: Vec<Trend>,
    pub rendas: Vec<Renda>,
    points: usize,
    session: Option<Arc<()>>,
    cursor: u64,
    last: Option<i64>,
    queue: Vec<(i64, usize)>,
}

impl Registry {
    fn reserve(&mut self, size: usize) -> Result<(), &'static str> {
        if self.densities.len() + self.trends.len() + self.rendas.len() >= MAX_SERIES
            || size > MAX_POINTS
            || self.points + size > TOTAL_POINTS
        {
            return Err("key_log: graph size exceeds the skin limit");
        }
        self.points += size;
        Ok(())
    }

    pub fn density(&mut self, params: Parameters) -> Result<usize, &'static str> {
        if let Some(index) = self.densities.iter().position(|d| d.params == params) {
            return Ok(index);
        }
        self.reserve(0)?;
        self.densities.push(Density::new(params));
        Ok(self.densities.len() - 1)
    }

    pub fn trend(
        &mut self,
        source: usize,
        interval: i64,
        size: usize,
    ) -> Result<usize, &'static str> {
        let size = size.max(1);
        if let Some(index) = self
            .trends
            .iter()
            .position(|t| t.source == source && t.interval == interval && t.size() == size)
        {
            return Ok(index);
        }
        self.reserve(size)?;
        self.trends.push(Trend::new(source, interval, size));
        Ok(self.trends.len() - 1)
    }

    pub fn renda(&mut self, params: Distribution) -> Result<usize, &'static str> {
        if let Some(index) = self.rendas.iter().position(|r| r.params == params) {
            return Ok(index);
        }
        let range = (i64::from(params.max) - i64::from(params.min)).max(1);
        let size = usize::try_from(range * i64::from(params.fineness) + 1)
            .map_err(|_| "key_log: invalid distribution size")?;
        self.reserve(size)?;
        self.rendas.push(Renda::new(params, size));
        Ok(self.rendas.len() - 1)
    }

    fn reset(&mut self) {
        for d in &mut self.densities {
            *d = Density::new(d.params);
        }
        for t in &mut self.trends {
            *t = Trend::new(t.source, t.interval, t.size());
        }
        for r in &mut self.rendas {
            r.bins.fill(0);
            r.previous.clear();
            r.peak = 1;
        }
        self.cursor = 0;
        self.last = None;
    }

    fn same_session(&self, frame: &SkinKeyLogFrame) -> bool {
        self.session.as_ref().is_some_and(|old| Arc::ptr_eq(old, frame.log.session()))
    }

    // A different nested play snapshot may be inspected by another skin
    // callback. Only save a copy if it would actually advance this registry.
    pub fn needs_update(&self, frame: &SkinKeyLogFrame) -> bool {
        let count = frame.log.total();
        !self.same_session(frame)
            || count > self.cursor
            || (count == self.cursor && self.last.is_none_or(|t| t < frame.now_us))
    }

    pub fn restore(&mut self, mut outer: Self) {
        // Lua closures created inside the scope can outlive it. Retain any
        // new handles in registration order, with empty play histories.
        for d in &self.densities[outer.densities.len()..] {
            outer.densities.push(Density::new(d.params));
        }
        for t in &self.trends[outer.trends.len()..] {
            outer.trends.push(Trend::new(t.source, t.interval, t.size()));
        }
        for r in &self.rendas[outer.rendas.len()..] {
            outer.rendas.push(Renda::new(r.params, r.size()));
        }
        outer.points = self.points;
        *self = outer;
    }

    pub fn update(&mut self, frame: &SkinKeyLogFrame) {
        if !self.needs_update(frame) {
            return;
        }
        let log = &frame.log;
        if !self.same_session(frame) {
            self.reset();
            self.session = Some(log.session().clone());
        }
        let pending = (log.total().saturating_sub(self.cursor) as usize).min(log.history().len());
        let events = log.history().range(log.history().len() - pending..).copied();
        self.advance(events, frame.now_us);
        self.cursor = log.total();
    }

    fn sample_until(&mut self, time: i64, end: i64) {
        for (index, trend) in self.trends.iter_mut().enumerate() {
            trend.schedule(index, time, end, &mut self.queue);
        }
        // Multiple graphs of a smooth or delayed source must be evaluated
        // chronologically, including when one frame covers many sample ticks.
        self.queue.sort_unstable();
        for (at, index) in self.queue.drain(..) {
            let trend = &mut self.trends[index];
            let density = &mut self.densities[trend.source];
            density.advance(at);
            trend.push(density.current);
        }
    }

    fn advance(&mut self, events: impl Iterator<Item = KeyLogPress> + Clone, now: i64) {
        let mut last = self.last.unwrap_or(i64::MIN);
        let end = events.clone().fold(now.max(last), |t, e| t.max(e.time_us));
        for trend in &mut self.trends {
            trend.catch_up = (trend.size() + 1).max(256);
        }
        for press in events {
            last = last.max(press.time_us);
            self.sample_until(last, end);
            for d in &mut self.densities {
                if d.params.lanes.contains(press) {
                    d.press(press.offset, last);
                }
            }
            for r in &mut self.rendas {
                if r.params.lanes.contains(press) {
                    r.press(press.offset, last);
                }
            }
        }
        self.sample_until(end, end);
        for d in &mut self.densities {
            d.advance(end);
        }
        self.last = Some(end);
    }
}
