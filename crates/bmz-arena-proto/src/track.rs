use crate::chart::JudgeEvent;

/// One play's judge sequence with O(1) score queries. Used for the opponent (and for self).
///
/// Codes are `ScoreState.ghost` style: 0 PGREAT, 1 GREAT, 2 GOOD, 3 BAD, 4 POOR. Empty POOR
/// (5) is only counted. At most `total_notes` codes are stored; further codes are ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayTrack {
    total_notes: u32,
    codes: Vec<u8>,
    /// `prefix_ex[n]` = EX score of the first `n` codes. Length is `codes.len() + 1`.
    prefix_ex: Vec<u32>,
    combo: u32,
    max_combo: u32,
    counts: [u32; 6],
}

fn ex_of(code: u8) -> u32 {
    match code {
        0 => 2,
        1 => 1,
        _ => 0,
    }
}

impl PlayTrack {
    pub fn new(total_notes: u32) -> Self {
        Self {
            total_notes,
            codes: Vec::new(),
            prefix_ex: vec![0],
            combo: 0,
            max_combo: 0,
            counts: [0; 6],
        }
    }

    pub fn total_notes(&self) -> u32 {
        self.total_notes
    }

    /// Appends a judgement with code `0..=4` (an `advances == true` judgement).
    /// Codes above 4, and codes beyond `total_notes`, are ignored.
    pub fn push_code(&mut self, code: u8) {
        if code > 4 || self.codes.len() >= self.total_notes as usize {
            return;
        }
        if self.prefix_ex.is_empty() {
            self.prefix_ex.push(0);
        }
        let last = self.prefix_ex.last().copied().unwrap_or(0);
        self.codes.push(code);
        self.prefix_ex.push(last + ex_of(code));
        self.counts[usize::from(code)] += 1;
        if code <= 2 {
            self.combo += 1;
            self.max_combo = self.max_combo.max(self.combo);
        } else {
            self.combo = 0;
        }
    }

    /// Applies a `JudgeEvent`: `judge == 5` only increments the empty-POOR count; otherwise an
    /// `advances` event is pushed via [`push_code`](Self::push_code).
    pub fn apply(&mut self, event: &JudgeEvent) {
        if event.judge == 5 {
            self.counts[5] += 1;
        } else if event.advances {
            self.push_code(event.judge);
        }
    }

    /// Writes `codes` starting at index `start_index`. Already held indices are not
    /// overwritten. Returns `false` and does nothing if `start_index` leaves a gap
    /// (`start_index > past_notes()`) or any code is above 4.
    pub fn append_at(&mut self, start_index: u32, codes: &[u8]) -> bool {
        let have = self.codes.len();
        let start = start_index as usize;
        if start > have || codes.iter().any(|&c| c > 4) {
            return false;
        }
        for &code in &codes[(have - start).min(codes.len())..] {
            self.push_code(code);
        }
        true
    }

    pub fn past_notes(&self) -> u32 {
        self.codes.len() as u32
    }

    /// PGREAT * 2 + GREAT.
    pub fn ex_score(&self) -> u32 {
        self.prefix_ex.last().copied().unwrap_or(0)
    }

    /// EX score of the first `n` codes; `n > past_notes()` gives the value at `past_notes()`.
    pub fn ex_score_at(&self, n: u32) -> u32 {
        let idx = (n as usize).min(self.codes.len());
        self.prefix_ex.get(idx).copied().unwrap_or(0)
    }

    /// `total_notes * 2`.
    pub fn max_ex_score(&self) -> u32 {
        self.total_notes.saturating_mul(2)
    }

    /// +1 on PG/GR/GD, reset on BAD/POOR; empty POOR does not break it.
    pub fn combo(&self) -> u32 {
        self.combo
    }

    pub fn max_combo(&self) -> u32 {
        self.max_combo
    }

    /// BAD + POOR + empty POOR.
    pub fn bp(&self) -> u32 {
        self.counts[3] + self.counts[4] + self.counts[5]
    }

    /// Counts per code `0..=5`.
    pub fn counts(&self) -> [u32; 6] {
        self.counts
    }

    pub fn codes(&self) -> &[u8] {
        &self.codes
    }
}
