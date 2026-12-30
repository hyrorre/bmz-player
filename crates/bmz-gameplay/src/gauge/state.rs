use super::*;

pub(super) const AUTO_SHIFT_RESULT_ORDER: &[GaugeType] = &[
    GaugeType::Hazard,
    GaugeType::ExHard,
    GaugeType::Hard,
    GaugeType::Normal,
    GaugeType::Easy,
    GaugeType::AssistEasy,
];

pub(super) const COURSE_AUTO_SHIFT_RESULT_ORDER: &[GaugeType] =
    &[GaugeType::ExHardClass, GaugeType::ExClass, GaugeType::Class];

const LR2_GRADE_AUTO_SHIFT_RESULT_ORDER: &[GaugeType] =
    &[GaugeType::Hazard, GaugeType::Hard, GaugeType::Normal];

const LR2_COURSE_AUTO_SHIFT_RESULT_ORDER: &[GaugeType] =
    &[GaugeType::Hazard, GaugeType::Hard, GaugeType::Normal, GaugeType::Easy];

pub(super) fn auto_shift_result_order(
    original: GaugeType,
    legacy_course: Option<LegacyCourseType>,
) -> &'static [GaugeType] {
    match legacy_course {
        Some(LegacyCourseType::Grade) => LR2_GRADE_AUTO_SHIFT_RESULT_ORDER,
        Some(LegacyCourseType::Other) => LR2_COURSE_AUTO_SHIFT_RESULT_ORDER,
        None if is_course_gauge(original) => COURSE_AUTO_SHIFT_RESULT_ORDER,
        None => AUTO_SHIFT_RESULT_ORDER,
    }
}

/// An LR2 course has no ASSIST EASY, and a dan course no EASY either.
pub(super) fn course_bottom_shiftable_gauge(
    gauge_type: GaugeType,
    legacy_course: Option<LegacyCourseType>,
) -> GaugeType {
    match legacy_course {
        Some(LegacyCourseType::Grade) => GaugeType::Normal,
        Some(LegacyCourseType::Other) if gauge_type != GaugeType::Normal => GaugeType::Easy,
        _ => gauge_type,
    }
}

pub(super) fn auto_shift_result_rank(gauge_type: GaugeType) -> u8 {
    match gauge_type {
        GaugeType::AssistEasy => 0,
        GaugeType::Easy => 1,
        GaugeType::Normal => 2,
        GaugeType::Hard => 3,
        GaugeType::ExHard => 4,
        GaugeType::Hazard => 5,
        GaugeType::Class => 6,
        GaugeType::ExClass => 7,
        GaugeType::ExHardClass => 8,
    }
}

pub(super) fn is_course_gauge(gauge_type: GaugeType) -> bool {
    matches!(gauge_type, GaugeType::Class | GaugeType::ExClass | GaugeType::ExHardClass)
}

pub(super) fn normalize_bottom_shiftable_gauge(gauge_type: GaugeType) -> GaugeType {
    match gauge_type {
        GaugeType::AssistEasy | GaugeType::Easy | GaugeType::Normal => gauge_type,
        _ => GaugeType::AssistEasy,
    }
}

pub(super) fn auto_shift_gauge_for_rank(rank: u8) -> GaugeType {
    match rank {
        0 => GaugeType::AssistEasy,
        1 => GaugeType::Easy,
        2 => GaugeType::Normal,
        3 => GaugeType::Hard,
        4 => GaugeType::ExHard,
        5 => GaugeType::Hazard,
        6 => GaugeType::Class,
        7 => GaugeType::ExClass,
        _ => GaugeType::ExHardClass,
    }
}

pub(super) fn lowest_auto_shift_gauge(
    order: &[GaugeType],
    start_rank: u8,
    top_rank: u8,
) -> GaugeType {
    order
        .iter()
        .copied()
        .rfind(|gauge_type| {
            let rank = auto_shift_result_rank(*gauge_type);
            rank >= start_rank && rank <= top_rank
        })
        .unwrap_or_else(|| auto_shift_gauge_for_rank(start_rank))
}

pub(super) fn gauge_closes_play_on_zero(gauge_type: GaugeType) -> bool {
    matches!(
        gauge_type,
        GaugeType::Hard
            | GaugeType::ExHard
            | GaugeType::Hazard
            | GaugeType::Class
            | GaugeType::ExClass
            | GaugeType::ExHardClass
    )
}

impl SingleGaugeState {
    pub fn apply(&mut self, index: GaugeJudgeIndex, rate: f32) {
        if self.latched_dead {
            return;
        }
        if let (Some(rule), Some(hp)) = (self.definition.legacy, self.legacy_hp) {
            // ApplyJudgeNote: the 0.6 scale and the death lock both use the HP
            // before this judgement, truncated and floored to an even integer.
            let judge = match index {
                GaugeJudgeIndex::Pg => 5,
                GaugeJudgeIndex::Gr => 4,
                GaugeJudgeIndex::Gd => 3,
                GaugeJudgeIndex::Bd => 2,
                GaugeJudgeIndex::Pr => 1,
                GaugeJudgeIndex::Epr => 0,
            };
            let even = (hp as i32) / 2 * 2;
            let mut damage = rule.damage[judge] * f64::from(rate);
            if even <= 30 && rule.guts && judge <= 2 {
                damage *= 0.6;
            }
            let mut next = hp + damage;
            if rule.floor_two && next <= 2.0 {
                next = 2.0;
            }
            // LR2: >= 100 becomes 100, then < 0 becomes 0.
            next = next.clamp(0.0, 100.0);
            if even <= 0 {
                next = 0.0;
            }
            self.set_legacy_hp(rule, next);
            return;
        }
        let mut inc = self.definition.values[index as usize] * rate;

        if inc < 0.0 {
            for &(threshold, scale) in self.definition.guts {
                if self.value < threshold {
                    inc *= scale;
                    break;
                }
            }
        }

        if self.value > 0.0 {
            self.value = (self.value + inc).clamp(self.definition.min, self.definition.max);
            self.apply_death_threshold();
        }
    }

    pub fn is_qualified(&self) -> bool {
        if let Some(hp) = self.legacy_hp {
            return self.value > 0.0 && hp >= f64::from(self.definition.border);
        }
        self.value > 0.0 && self.value >= self.definition.border
    }

    /// LR2: store the exact HP. A closing gauge below 2 is shown as 0,
    /// matching LR2, which stops play once HP < 2.
    pub(super) fn set_legacy_hp(&mut self, rule: LegacyGaugeRule, hp: f64) {
        self.legacy_hp = Some(hp);
        self.value = if !rule.floor_two && hp < 2.0 { self.definition.min } else { hp as f32 };
    }

    /// Mine 用の直接減算（beatoraja は `Gauge.addValue(-damage)` 相当）。
    /// 通常の `apply` と違って guts 補正を入れず、min..=max にだけクランプする。
    pub fn apply_mine(&mut self, damage: f64) {
        if self.latched_dead {
            return;
        }
        if let (Some(rule), Some(hp)) = (self.definition.legacy, self.legacy_hp) {
            // ApplyJudgeMine: no 0.6 scale and no death lock; GROOVE / EASY
            // stop at 2 even in a course.
            let mut next = hp - damage;
            if rule.mine_floor_two && next <= 2.0 {
                next = 2.0;
            }
            // LR2: >= 100 becomes 100, then < 0 becomes 0.
            next = next.clamp(0.0, 100.0);
            self.set_legacy_hp(rule, next);
            return;
        }
        if self.value <= 0.0 {
            return;
        }
        self.value = (self.value - damage as f32).clamp(self.definition.min, self.definition.max);
        self.apply_death_threshold();
    }

    pub fn apply_potion(&mut self, recovery: f64) {
        if !(self.value > 0.0 && recovery.is_finite() && recovery > 0.0) {
            return;
        }
        // LR2 judges from the exact HP, so a recovery must reach it too.
        if let (Some(rule), Some(hp)) = (self.definition.legacy, self.legacy_hp) {
            self.set_legacy_hp(rule, (hp + recovery).clamp(0.0, 100.0));
            return;
        }
        self.value = (self.value + recovery as f32).clamp(self.definition.min, self.definition.max);
    }

    fn apply_death_threshold(&mut self) {
        if self.value > self.definition.min && self.value < self.definition.death {
            self.value = self.definition.min;
        }
    }
}

impl From<Judge> for GaugeJudgeIndex {
    fn from(value: Judge) -> Self {
        match value {
            Judge::PGreat => Self::Pg,
            Judge::Great => Self::Gr,
            Judge::Good => Self::Gd,
            Judge::Bad => Self::Bd,
            Judge::Poor => Self::Pr,
            Judge::EmptyPoor => Self::Epr,
        }
    }
}
