use bmz_core::course::{CourseConstraints, CourseLnConstraint};

use super::*;
use crate::ir::course_payload::{IrCourseIdentity, course_identity_from_stored};
use crate::ln_policy::ChartLnProfile;
use crate::storage::library_db::StoredCourse;

pub(super) struct BeatorajaCourseIndex {
    courses: HashMap<String, Vec<(StoredCourse, IrCourseIdentity)>>,
}

impl BeatorajaCourseIndex {
    pub(super) fn load(library: &LibraryDatabase) -> Result<Self> {
        let mut courses = HashMap::<_, Vec<_>>::new();
        for course in library.list_courses()? {
            if let Some(identity) = course_identity_from_stored(library, &course) {
                let key = identity.definition.charts.concat().to_ascii_lowercase();
                courses.entry(key).or_default().push((course, identity));
            }
        }
        Ok(Self { courses })
    }

    fn candidates(
        &self,
        key: &str,
        mode: i64,
    ) -> Result<&[(StoredCourse, IrCourseIdentity)], String> {
        let courses = self
            .courses
            .get(&key.to_ascii_lowercase())
            .ok_or_else(|| "no course with this chart sequence".to_owned())?;
        // The LN declaration may itself be stale. Skip metadata checks only
        // when neither possible LN profile can match any registered course.
        if !courses.iter().any(|(course, _)| {
            let constraints = &course.definition.constraints;
            matches_mode(constraints, mode, false) || matches_mode(constraints, mode, true)
        }) {
            return Err(format!("no course matches mode {mode}"));
        }
        Ok(courses)
    }

    pub(super) fn stages(&self, key: &str, mode: i64) -> Option<&[[u8; 32]]> {
        let (_, identity) = self.candidates(key, mode).ok()?.first()?;
        Some(&identity.chart_sha256s)
    }

    pub(super) fn resolve<'a>(
        &'a self,
        sha: &str,
        mode: i64,
        library: &LibraryDatabase,
        chart_cache: &mut HashMap<[u8; 32], ChartSource>,
        report: &mut ScoreImportReport,
    ) -> Result<Option<(&'a StoredCourse, &'a IrCourseIdentity, LnScorePolicy, u64)>> {
        let candidates = match self.candidates(sha, mode) {
            Ok(candidates) => candidates,
            Err(reason) => {
                report.skipped += 1;
                report.issue(ScoreImportIssueKind::MissingChart, reason);
                return Ok(None);
            }
        };
        // All candidates have the same stages, including their LN declarations.
        let mut stages = Vec::with_capacity(candidates[0].1.chart_sha256s.len());
        for &stage_sha in &candidates[0].1.chart_sha256s {
            match import_chart_metadata(library, stage_sha, chart_cache) {
                Ok(chart) => stages.push(chart),
                Err(error) => {
                    report.failed += 1;
                    report.issue(ScoreImportIssueKind::Metadata, format!("{sha}: {error:#}"));
                    return Ok(None);
                }
            }
        }
        let profile =
            stages.iter().fold(ChartLnProfile::default(), |p, chart| p.merge(chart.ln_profile));
        let mut matching = candidates.iter().filter(|(course, _)| {
            matches_mode(&course.definition.constraints, mode, profile.has_undefined_ln)
        });
        let Some((course, identity)) = matching.next() else {
            report.skipped += 1;
            report.issue(
                ScoreImportIssueKind::MissingChart,
                format!("no course matches mode {}", mode),
            );
            return Ok(None);
        };
        if let Some((other, _)) =
            matching.find(|(_, other)| other.course_hash != identity.course_hash)
        {
            report.skipped += 1;
            report.issue(
                ScoreImportIssueKind::Unsupported,
                format!(
                    "ambiguous course (mode {}): {} / {}",
                    mode, course.definition.title, other.definition.title
                ),
            );
            return Ok(None);
        }
        let ln_policy = score_ln_policy(beatoraja_mode_to_ln_setting(mode % 10), profile);
        let expected: u64 =
            stages.iter().map(|chart| u64::from(chart.scored_total_notes(ln_policy))).sum();
        Ok(Some((course, identity, ln_policy, expected)))
    }

    pub(super) fn import(
        &self,
        row: &BeatorajaScoreRow,
        kind: ScoreImportKind,
        library: &LibraryDatabase,
        chart_cache: &mut HashMap<[u8; 32], ChartSource>,
        scores: &mut ScoreDatabase,
        report: &mut ScoreImportReport,
    ) -> Result<()> {
        let Some((course, identity, ln_policy, expected)) =
            self.resolve(&row.sha256, row.mode, library, chart_cache, report)?
        else {
            return Ok(());
        };
        report.matched += 1;
        if expected != u64::from(row.total_notes) {
            report.failed += 1;
            report.issue(
                ScoreImportIssueKind::NoteCountMismatch,
                format!(
                    "{}: mode={}, source={}, expected {}={expected}",
                    course.definition.title,
                    row.mode,
                    row.total_notes,
                    ln_policy.as_str()
                ),
            );
            return Ok(());
        }
        let ex_score = beatoraja_ex_score(row);
        let Some(max_ex_score) = row.total_notes.checked_mul(2).filter(|_| {
            score_summary_is_sane(row.total_notes, row.max_combo, ex_score)
                && (0..=10).contains(&row.clear)
        }) else {
            report.failed += 1;
            report.issue(
                ScoreImportIssueKind::InvalidScore,
                format!("invalid course summary: {}", course.definition.title),
            );
            return Ok(());
        };
        let Some(bp) = imported_source_min_bp(row.min_bp, kind) else {
            report.skipped += 1;
            report.issue(ScoreImportIssueKind::Unsupported, "beatoraja course minbp is unknown");
            return Ok(());
        };
        let clear = beatoraja_clear_type(row.clear);
        let failed = matches!(clear, ClearType::NoPlay | ClearType::Failed);
        let arrange = match row.mode / 10 % 10 {
            1 => ArrangeOption::Mirror.to_persistent_str(),
            2 => "Random (unspecified)",
            _ => ArrangeOption::Normal.to_persistent_str(),
        };
        let record = CourseScoreInsert {
            freq_semitones: None,
            course_hash: identity.course_hash.clone(),
            ln_policy,
            rule_mode: kind.rule_mode_enum(),
            source: course.source.clone(),
            course_key: course.definition.key.clone(),
            title: course.definition.title.clone(),
            kind: identity.definition.kind.clone(),
            constraints_json: identity.constraints_json.clone(),
            folder_ir_disabled: false,
            chart_sha256s_json: identity.chart_sha256s_json.clone(),
            ex_score: ex_score as u32,
            max_ex_score,
            clear_type: clear.as_str().to_owned(),
            gauge_type: String::new(),
            gauge_value: gauge_value_for_clear(clear),
            max_combo: row.max_combo,
            bp,
            course_failed: failed,
            course_clear: !failed
                && !matches!(clear, ClearType::AssistEasy | ClearType::LightAssistEasy),
            arrange: arrange.to_owned(),
            trophies_json: "[]".into(),
            played_at: normalize_imported_played_at(row.date).unwrap_or(0),
            charts: Vec::new(),
            replays: Vec::new(),
            achieved_trophies: Vec::new(),
        };
        let counts = row.import_counts();
        let details = CourseDetails {
            judges: [
                row.epg, row.lpg, row.egr, row.lgr, row.egd, row.lgd, row.ebd, row.lbd, row.epr,
                row.lpr, row.ems, row.lms,
            ],
            split: true,
            options: row.details(),
        };
        match scores.insert_imported_course_score(&record, kind.source_kind(), counts, details)? {
            CourseImportOutcome::Inserted => report.imported += 1,
            CourseImportOutcome::Corrected => report.corrected += 1,
            CourseImportOutcome::Unchanged => {
                report.skipped += 1;
                report.issue(ScoreImportIssueKind::Duplicate, record.title);
            }
        }
        Ok(())
    }
}

fn matches_mode(constraints: &CourseConstraints, mode: i64, undefined_ln: bool) -> bool {
    let speed = i64::from(constraints.speed == CourseSpeedConstraint::NoSpeed);
    let judge = match constraints.judge {
        CourseJudgeConstraint::Normal => 0,
        CourseJudgeConstraint::NoGood => 1,
        CourseJudgeConstraint::NoGreat => 2,
    };
    let gauge = match constraints.gauge {
        CourseGaugeConstraint::Default => 0,
        CourseGaugeConstraint::Lr2 => 1,
        CourseGaugeConstraint::Keys5 => 2,
        CourseGaugeConstraint::Keys7 => 3,
        CourseGaugeConstraint::Keys9 => 4,
        CourseGaugeConstraint::Keys24 => 5,
    };
    let max_arrange = match constraints.class {
        CourseClassConstraint::Grade => 0,
        CourseClassConstraint::GradeMirrorAllowed => 1,
        CourseClassConstraint::GradeRandomAllowed | CourseClassConstraint::None => 2,
    };
    let ln = mode % 10;
    let matches_ln = match (undefined_ln, constraints.ln) {
        (false, _) | (true, CourseLnConstraint::Ln) => ln == 0,
        (true, CourseLnConstraint::Cn) => ln == 1,
        (true, CourseLnConstraint::Hcn) => ln == 2,
        (true, CourseLnConstraint::Default) => (0..=2).contains(&ln),
    };
    mode >= 0
        && mode / 100 == gauge * 100 + judge * 10 + speed
        && mode / 10 % 10 <= max_arrange
        && matches_ln
}
