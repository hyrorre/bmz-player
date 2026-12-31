//! Real-time schedule shared by the room and the local player API.
use std::time::{Duration, Instant};

/// How long a play of `chart_time_us` of the chart takes at `rate_percent` of its speed, rounded
/// up. Both scheduled READY and the arena results deadline count real time.
pub(in crate::app) fn real_duration_us(chart_time_us: i64, rate_percent: u16) -> i64 {
    let rate = if rate_percent == 0 { 100 } else { i64::from(rate_percent) };
    (chart_time_us.max(0).saturating_mul(100).saturating_add(rate - 1)) / rate
}

/// Real time to chart zero for both an arena release and a local release.
pub(in crate::app) fn ready_lead(skin_us: i64, cycle_us: i64, rate_percent: u16) -> Duration {
    let length = if cycle_us > 0 {
        crate::play_presentation::ready_wait_us(skin_us, cycle_us)
    } else {
        real_duration_us(skin_us, rate_percent)
    };
    Duration::from_micros(length.max(0) as u64)
}

/// A release fixes chart zero once. Late frames shorten READY instead of
/// moving the deadline or seeking into the chart.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::app) struct ScheduledStart {
    pub(in crate::app) chart_zero: Instant,
}

impl ScheduledStart {
    pub(in crate::app) fn new(received: Instant, delay_ms: u32) -> Self {
        Self { chart_zero: received + Duration::from_millis(delay_ms.into()) }
    }

    pub(in crate::app) fn ready_may_begin(self, now: Instant, lead: Duration) -> bool {
        self.chart_zero.saturating_duration_since(now) <= lead
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_play_takes_longer_at_a_lower_speed() {
        assert_eq!(real_duration_us(1_000_000, 100), 1_000_000);
        assert_eq!(real_duration_us(1_000_000, 0), 1_000_000);
        assert_eq!(real_duration_us(1_000_000, 50), 2_000_000);
        assert_eq!(real_duration_us(1_000_000, 200), 500_000);
        assert_eq!(real_duration_us(1_000_000, 75), 1_333_334, "rounded up");
    }

    #[test]
    fn lead_uses_the_clock_rate_only_for_non_animated_ready() {
        assert_eq!(ready_lead(2_000_000, 0, 200), Duration::from_secs(1));
        assert_eq!(ready_lead(2_000_000, 500_000, 200), Duration::from_secs(2));
        assert_eq!(ready_lead(500_000, 2_000_000, 200), Duration::from_secs(2));
        assert_eq!(ready_lead(1_500_000, 0, 100), Duration::from_millis(1500));
        assert_eq!(ready_lead(-1, 0, 100), Duration::ZERO);
    }
}
