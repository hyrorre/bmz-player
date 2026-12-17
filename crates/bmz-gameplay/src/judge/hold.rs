use bmz_core::time::TimeUs;

pub(crate) const INTERVAL_US: i64 = 200_000;

/// Integrate one constant key state and return its first crossing. Further
/// crossings are spaced by INTERVAL_US. Exactly ±200ms is still inside.
pub(crate) fn integrate(
    counter: &mut i64,
    held: bool,
    start: TimeUs,
    end: TimeUs,
) -> Option<TimeUs> {
    if end <= start {
        return None;
    }
    let sign = if held { 1 } else { -1 };
    let progress = *counter * sign;
    let needed = INTERVAL_US + 1 - progress;
    let elapsed = end.0.abs_diff(start.0);
    if elapsed < needed as u64 {
        *counter += sign * elapsed as i64;
        return None;
    }
    *counter = sign * (1 + ((elapsed - needed as u64) % INTERVAL_US as u64) as i64);
    Some(TimeUs(start.0 + needed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossings_cancel_and_keep_the_strict_boundary_remainder() {
        for held in [true, false] {
            let sign = if held { 1 } else { -1 };
            let mut count = 0;
            assert_eq!(integrate(&mut count, !held, TimeUs(0), TimeUs(200_000)), None);
            assert_eq!(count, -sign * 200_000);
            assert_eq!(integrate(&mut count, held, TimeUs(200_000), TimeUs(600_000)), None);
            assert_eq!(count, sign * 200_000);
            assert_eq!(
                integrate(&mut count, held, TimeUs(600_000), TimeUs(1_000_003)),
                Some(TimeUs(600_001))
            );
            assert_eq!(count, sign * 3);
        }
    }
}
