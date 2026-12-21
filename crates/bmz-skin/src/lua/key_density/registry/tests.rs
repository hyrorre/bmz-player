use super::*;
use crate::lua::key_density::density::Kind;

const ALL: Lanes = Lanes { side: 0, offset: -1 };
const SECOND: i64 = 1_000_000;

fn density(reg: &mut Registry, kind: Kind, lanes: Lanes) -> usize {
    reg.density(Parameters { lanes, kind, tau: SECOND, delay: SECOND * 2 }).unwrap()
}

fn distribution(lanes: Lanes) -> Distribution {
    Distribution { lanes, min: 1, max: 10, fineness: 5 }
}

fn press(time_us: i64, offset: usize) -> KeyLogPress {
    KeyLogPress { time_us, side: 0, offset }
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
}

#[test]
fn key_log_instant_peak_history_lane_selection_and_clock() {
    let mut reg = Registry::default();
    let all = density(&mut reg, Kind::Instant, ALL);
    let one = density(&mut reg, Kind::Instant, Lanes { side: 0, offset: 1 });
    let other = density(&mut reg, Kind::Instant, Lanes { side: 1, offset: 1 });
    let events =
        [press(0, 0), press(SECOND / 2, 1), KeyLogPress { side: 1, ..press(SECOND / 2, 1) }];
    reg.advance(events.into_iter(), SECOND);
    let half = (-0.5_f64).exp();
    let d = &reg.densities[all];
    close(d.current, (-1.0_f64).exp() + half);
    close(d.peak, 1.0 + half);
    close(d.after[0].unwrap(), 1.0 + half);
    close(d.after[1].unwrap(), 1.0);
    close(reg.densities[one].current, half);
    close(reg.densities[other].current, half);
    reg.advance([press(250_000, 1)].into_iter(), SECOND);
    close(reg.densities[one].current, half + 1.0);
    reg.reset();
    assert!(
        reg.densities.iter().all(|d| d.current == 0.0 && d.peak == 0.0 && d.after == [None; 2])
    );
}

#[test]
fn key_log_smooth_clamps_each_key_and_corrected_delays_the_interval() {
    let mut reg = Registry::default();
    let smooth = density(&mut reg, Kind::Smooth, ALL);
    let corrected = density(&mut reg, Kind::Corrected, ALL);
    reg.advance([press(0, 1), press(SECOND, 2)].into_iter(), SECOND);
    close(reg.densities[smooth].current, 1.0 + 2.0 / std::f64::consts::E);
    reg.advance([press(SECOND, 1)].into_iter(), 2 * SECOND);
    close(reg.densities[corrected].current, 0.0);
    let e = (-1.0_f64).exp();
    close(reg.densities[smooth].current, (4.0 + 2.0 * e) * e);
    reg.advance(std::iter::empty(), 3 * SECOND);
    close(reg.densities[corrected].current, 1.0 - e);
    reg.advance(std::iter::empty(), 4 * SECOND);
    close(reg.densities[corrected].current, (1.0 - e) * e);
}

#[test]
fn key_log_corrected_converges_at_ten_presses_per_second() {
    let mut reg = Registry::default();
    let c = density(&mut reg, Kind::Corrected, ALL);
    reg.advance((0..=19).map(|i| press(100_000 * i, 0)), 2 * SECOND - 1);
    close(reg.densities[c].current, 0.0);
    reg.advance((20..=150).map(|i| press(100_000 * i, 0)), 15 * SECOND);
    close(reg.densities[c].current, 10.0 * (1.0 - (-13.0_f64).exp()));
}

#[test]
fn key_log_graphs_sampling_the_same_source_are_frame_independent() {
    fn run(step: i64) -> Vec<f64> {
        let mut reg = Registry::default();
        let d = density(&mut reg, Kind::Instant, ALL);
        let s = density(&mut reg, Kind::Smooth, Lanes { side: 0, offset: 0 });
        let c = density(&mut reg, Kind::Corrected, ALL);
        let t1 = reg.trend(c, 50_000, 50).unwrap();
        let t2 = reg.trend(c, 16_666, 100).unwrap();
        let t3 = reg.trend(s, 9_999, 40).unwrap();
        let mut time = 10_000;
        let events: Vec<_> = (0..120)
            .map(|i| {
                let p = press(time, i % 2);
                time += match i {
                    0..40 => 125_000,
                    40..80 => 55_000,
                    _ => 260_000,
                };
                p
            })
            .collect();
        let mut first = 0;
        let mut now = 0;
        loop {
            let last = events.partition_point(|e| e.time_us <= now);
            reg.advance(events[first..last].iter().copied(), now);
            first = last;
            if now == 25 * SECOND {
                break;
            }
            now = (now + step).min(25 * SECOND);
        }
        vec![
            reg.densities[d].current,
            reg.densities[s].current,
            reg.densities[c].current,
            reg.densities[d].peak,
            reg.trends[t1].sample(50),
            reg.trends[t2].average(),
            reg.trends[t3].average(),
            reg.trends[t1].max,
            reg.trends[t2].max,
        ]
    }
    let reference = run(1_000);
    for step in [4_167, 37_000, 210_000] {
        for (actual, expected) in run(step).into_iter().zip(&reference) {
            close(actual, *expected);
        }
    }
}

#[test]
fn key_log_trend_uses_pre_press_samples_and_retains_the_record_peak() {
    let mut reg = Registry::default();
    let d = density(&mut reg, Kind::Instant, ALL);
    let trend = reg.trend(d, 10_000, 5).unwrap();
    reg.advance([press(0, 1)].into_iter(), 55_000);
    let t = &reg.trends[trend];
    let mut total = 0.0;
    for i in 1..=5 {
        let expected = (-0.01 * f64::from(i)).exp();
        close(t.sample(i), expected);
        total += expected;
    }
    close(t.average(), total / 5.0);
    close(t.max, (-0.01_f64).exp());
    assert!(!t.updated);
    assert_eq!((t.sample(0), t.sample(6), t.sample(i32::MIN)), (0.0, 0.0, 0.0));
    reg.advance([press(58_000, 0), press(60_000, 1)].into_iter(), 60_000);
    let peak = reg.trends[trend].max;
    assert!(reg.trends[trend].updated);
    close(peak, (-0.06_f64).exp() + (-0.002_f64).exp());
    reg.advance(std::iter::empty(), i64::MAX);
    close(reg.trends[trend].max, peak);
    close(reg.trends[trend].average(), 0.0);
    assert!(!reg.trends[trend].updated);
}

#[test]
fn key_log_trend_preserves_an_early_burst_during_a_long_frame() {
    let mut reg = Registry::default();
    let d = reg
        .density(Parameters { kind: Kind::Instant, lanes: ALL, tau: 10_000, delay: SECOND })
        .unwrap();
    let t = reg.trend(d, 1_000, 4).unwrap();
    reg.advance(std::iter::empty(), 0);
    reg.advance([press(1_000, 1), press(4_000, 1)].into_iter(), 300_000);
    // beatoraja samples 1, 2, 3, 4, 296 ... 300 ms. The peak at 2 ms
    // survives even though the last four graph points are nearly zero.
    close(reg.trends[t].max, (-0.1_f64).exp());
    close(reg.trends[t].average(), 0.0);
    assert!(!reg.trends[t].updated);
    // Exhaust the budget with thousands of real samples. The newest
    // samples must still describe the presses at the end of the batch.
    reg.advance((1..=4096).map(|i| press(300_000 + i * 1_000, 1)), 4_397_000);
    let steady = 1.0 / 0.1_f64.exp_m1();
    for i in 1..=4 {
        close(reg.trends[t].sample(i), steady);
    }
}

#[test]
fn key_log_renda_counts_intervals_per_lane_including_extreme_bins() {
    let mut reg = Registry::default();
    let id = reg.renda(distribution(ALL)).unwrap();
    let r = &reg.rendas[id];
    assert_eq!((r.size(), r.peak), (46, 1));
    for (interval, index) in
        [(0, 45), (50_000, 45), (100_000, 45), (500_000, 4), (1_000_000, 0), (3_000_000, 0)]
    {
        assert_eq!(r.bin_index(interval), index);
    }
    reg.advance(
        [press(0, 0), press(250_000, 1), press(500_000, 0), press(SECOND, 0), press(1_100_000, 0)]
            .into_iter(),
        2 * SECOND,
    );
    let r = &reg.rendas[id];
    assert_eq!((r.bin(0), r.bin(5), r.bin(46), r.bin(47), r.peak), (0, 2, 1, 0, 2));
    assert_eq!((1..=46).map(|i| r.bin(i)).sum::<u64>(), 3);
    reg.reset();
    assert_eq!((reg.rendas[id].bin(5), reg.rendas[id].peak), (0, 1));
}

#[test]
fn key_log_registry_bounds_native_allocations_and_reuses_identical_series() {
    let mut reg = Registry::default();
    let d = density(&mut reg, Kind::Instant, ALL);
    assert!(reg.trend(d, 10, usize::MAX).is_err());
    let huge =
        Distribution { min: i32::MIN, max: i32::MAX, fineness: i32::MAX, ..distribution(ALL) };
    assert!(reg.renda(huge).is_err());
    for i in 1..=TOTAL_POINTS / MAX_POINTS {
        let t = reg.trend(d, i as i64, MAX_POINTS).unwrap();
        assert_eq!(reg.trend(d, i as i64, MAX_POINTS).unwrap(), t);
    }
    assert!(reg.trend(d, 2, 1).is_err());
    for i in reg.trends.len() + 1..MAX_SERIES {
        density(&mut reg, Kind::Smooth, Lanes { side: 0, offset: i as i32 });
    }
    assert!(
        reg.density(Parameters { kind: Kind::Corrected, lanes: ALL, tau: 1, delay: 1 }).is_err()
    );
}
