use bmz_core::judge::Judge;

/// beatoraja `JudgeManager.recentJudges` と同じ長さ。
pub const HIT_ERROR_RING_LEN: usize = 100;
/// beatoraja `Long.MIN_VALUE` — 未使用スロット。
pub const HIT_ERROR_EMPTY: i64 = i64::MIN;

/// Retain the actual judgement and sub-ms sign without changing legacy millisecond samples.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HitDetail {
    pub judge: Option<Judge>,
    pub remainder_us: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitErrorRing {
    pub values: [i64; HIT_ERROR_RING_LEN],
    pub times_ms: [i64; HIT_ERROR_RING_LEN],
    pub details: [HitDetail; HIT_ERROR_RING_LEN],
    pub sequence: u64,
    pub index: usize,
}

impl Default for HitErrorRing {
    fn default() -> Self {
        Self {
            values: [HIT_ERROR_EMPTY; HIT_ERROR_RING_LEN],
            times_ms: [0; HIT_ERROR_RING_LEN],
            details: [HitDetail::default(); HIT_ERROR_RING_LEN],
            sequence: 0,
            index: 0,
        }
    }
}

impl HitErrorRing {
    /// PG/GR/GD/BD のみ beatoraja と同様に記録する (`judge < 4`)。
    pub fn push_judgement(&mut self, judge: Judge, delta_us: i64) {
        self.push_at(judge, delta_us, 0);
    }

    pub fn push_at(&mut self, judge: Judge, delta_us: i64, time_us: i64) {
        if !matches!(judge, Judge::PGreat | Judge::Great | Judge::Good | Judge::Bad) {
            return;
        }
        self.index = (self.index + 1) % HIT_ERROR_RING_LEN;
        self.values[self.index] = delta_us / 1_000;
        self.details[self.index] =
            HitDetail { judge: Some(judge), remainder_us: (delta_us % 1000) as i16 };
        self.times_ms[self.index] = time_us / 1000;
        self.sequence += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timed_hits_keep_sequence_across_wrap_and_simultaneous_inputs() {
        let mut ring = HitErrorRing::default();
        for i in 1..=101 {
            ring.push_at(Judge::Good, i * 1000, (i / 2) * 1000);
            ring.push_at(Judge::Poor, 0, 0);
        }
        assert_eq!(ring.sequence, 101);
        assert_eq!(ring.index, 1);
        assert_eq!(ring.times_ms[..2], [50, 50]);
        assert_eq!(ring.values[..2], [100, 101]);
        ring.push_at(Judge::Bad, -700, 60_000);
        assert_eq!(ring.values[2], 0);
        assert_eq!(ring.details[2], HitDetail { judge: Some(Judge::Bad), remainder_us: -700 });
        ring.push_at(Judge::PGreat, 1234, 60_000);
        assert_eq!(ring.details[3], HitDetail { judge: Some(Judge::PGreat), remainder_us: 234 });
    }

    #[test]
    fn hit_error_ring_records_pg_and_skips_poor() {
        let mut ring = HitErrorRing::default();
        ring.push_judgement(Judge::PGreat, 12_000);
        ring.push_judgement(Judge::Poor, 5_000);
        assert_eq!(ring.values[ring.index], 12);
        assert_eq!(ring.index, 1);
    }
}
