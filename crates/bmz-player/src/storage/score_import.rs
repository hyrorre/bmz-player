use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use bmz_core::clear::{ClearType, GaugeType};
use bmz_core::course::{
    CourseClassConstraint, CourseGaugeConstraint, CourseJudgeConstraint, CourseSpeedConstraint,
};
use bmz_core::input::InputDeviceKind;
use bmz_gameplay::rule::RuleMode;
use bmz_gameplay::score::{JudgeCounts, ScoreState};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row};

use super::common::hex_to_hash;
use super::import_counts::{
    ChartImportCounts, CourseDetails, CourseImportOutcome, ExternalDetails, ImportCounts,
};
use super::library_db::{CHART_IMPORT_VERSION, ChartListItem, ChartSource, LibraryDatabase};
use super::score_db::{
    CourseScoreInsert, DeviceCorrection, ImportedScoreReconciliation, PlayerStats, ScoreDatabase,
    ScoreRecord, ScoreSourceKind, decode_beatoraja_ghost, player_stats_from_row,
};
use crate::ln_policy::{LnPolicySetting, LnScorePolicy, score_ln_policy};
use crate::select_options::{ArrangeOption, DoubleOption};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScoreImportKind {
    /// Legacy default for an LR2 file, stored under LR2oraja.
    #[default]
    Lr2,
    Lr2Native,
    Beatoraja,
    Lr2Oraja,
    Lr2OrajaDx,
}

impl ScoreImportKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Lr2 | Self::Lr2Native => "LR2",
            Self::Beatoraja => "beatoraja",
            Self::Lr2Oraja => "LR2oraja",
            Self::Lr2OrajaDx => "LR2oraja (DX Mode)",
        }
    }

    pub(crate) const fn rule_mode_enum(self) -> RuleMode {
        match self {
            Self::Lr2Native => RuleMode::Lr2,
            Self::Beatoraja => RuleMode::Beatoraja,
            Self::Lr2 | Self::Lr2Oraja => RuleMode::Lr2Oraja,
            Self::Lr2OrajaDx => RuleMode::Dx,
        }
    }

    const fn rule_mode(self) -> &'static str {
        self.rule_mode_enum().as_str()
    }

    pub(crate) const fn uses_lr2_schema(self) -> bool {
        matches!(self, Self::Lr2 | Self::Lr2Native)
    }

    const fn source_kind(self) -> ScoreSourceKind {
        match self {
            Self::Lr2 | Self::Lr2Native => ScoreSourceKind::Lr2,
            Self::Beatoraja => ScoreSourceKind::Beatoraja,
            Self::Lr2Oraja => ScoreSourceKind::Lr2Oraja,
            Self::Lr2OrajaDx => ScoreSourceKind::Lr2OrajaDx,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScoreImportRequest {
    pub path: PathBuf,
    pub kind: ScoreImportKind,
    /// 履歴に入力機器が記録されていない場合の初期値。
    pub device_type: InputDeviceKind,
    /// 記録済みの機器も含めて指定機器に変更する。
    pub replace_device_kind: bool,
}

#[derive(Clone, Copy)]
enum ImportDevice {
    Fallback(InputDeviceKind),
    Companion { fallback: InputDeviceKind, previous_id: i64 },
    Replace(InputDeviceKind),
}

impl ImportDevice {
    fn resolve(
        self,
        recorded: Option<InputDeviceKind>,
        matched: &mut std::collections::HashSet<i64>,
    ) -> (InputDeviceKind, DeviceCorrection<'_>) {
        match (self, recorded) {
            (Self::Replace(kind), _) => (kind, DeviceCorrection::Replace),
            (Self::Companion { previous_id, .. }, Some(kind)) => {
                (kind, DeviceCorrection::RecordedPlay { previous_id, matched })
            }
            (Self::Fallback(_), Some(kind)) => {
                (kind, DeviceCorrection::RecordedPlay { previous_id: i64::MAX, matched })
            }
            (Self::Fallback(kind) | Self::Companion { fallback: kind, .. }, None) => {
                (kind, DeviceCorrection::Preserve)
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ScoreImportReport {
    pub scanned: u32,
    pub matched: u32,
    pub imported: u32,
    pub corrected: u32,
    pub skipped: u32,
    pub failed: u32,
    pub issues: Vec<ScoreImportIssue>,
    pub player_stats_imported: bool,
    pub player_stats_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScoreImportIssueKind {
    MissingChart,
    Duplicate,
    NoteCountMismatch,
    ReadFailure,
    Metadata,
    InvalidScore,
    Unsupported,
}

impl ScoreImportIssueKind {
    fn message_key(self) -> &'static str {
        match self {
            Self::MissingChart => "score-import-reason-missing",
            Self::Duplicate => "score-import-reason-duplicate",
            Self::NoteCountMismatch => "score-import-reason-notes",
            Self::ReadFailure => "score-import-reason-read",
            Self::Metadata => "score-import-reason-metadata",
            Self::InvalidScore => "score-import-reason-invalid",
            Self::Unsupported => "score-import-reason-unsupported",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::MissingChart => "missing chart",
            Self::Duplicate => "duplicate",
            Self::NoteCountMismatch => "note-count mismatch",
            Self::ReadFailure => "read failure",
            Self::Metadata => "library metadata",
            Self::InvalidScore => "invalid score",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScoreImportIssue {
    pub kind: ScoreImportIssueKind,
    pub count: u32,
    pub example: String,
}

impl ScoreImportReport {
    fn merge(&mut self, other: Self) {
        self.scanned += other.scanned;
        self.matched += other.matched;
        self.imported += other.imported;
        self.corrected += other.corrected;
        self.skipped += other.skipped;
        self.failed += other.failed;
        self.player_stats_imported |= other.player_stats_imported;
        if other.player_stats_error.is_some() {
            self.player_stats_error = other.player_stats_error;
        }
        for issue in other.issues {
            if let Some(current) = self.issues.iter_mut().find(|i| i.kind == issue.kind) {
                current.count += issue.count;
            } else {
                self.issues.push(issue);
            }
        }
    }
    pub fn has_errors(&self) -> bool {
        self.failed > 0 || self.player_stats_error.is_some()
    }

    pub fn summary_for_locale(&self, locale: crate::i18n::AppLocale) -> String {
        use crate::i18n::{FluentArgs, Localizer};
        let text = Localizer::new(locale);
        let mut args = FluentArgs::new();
        for (name, count) in [
            ("scanned", self.scanned),
            ("matched", self.matched),
            ("imported", self.imported),
            ("corrected", self.corrected),
            ("skipped", self.skipped),
            ("failed", self.failed),
        ] {
            args.set(name, i64::from(count));
        }
        let mut summary = text.format("score-import-summary", &args);
        for issue in &self.issues {
            summary.push_str(&format!(
                "\n{} {}: {}",
                text.text(issue.kind.message_key()),
                issue.count,
                issue.example
            ));
        }
        if self.player_stats_imported {
            summary.push('\n');
            summary.push_str(&text.text("score-import-player-stats-imported"));
        }
        if let Some(error) = &self.player_stats_error {
            let mut args = FluentArgs::new();
            args.set("error", error.as_str());
            summary.push('\n');
            summary.push_str(&text.format("score-import-player-stats-failed", &args));
        }
        summary
    }

    fn issue(&mut self, kind: ScoreImportIssueKind, example: impl Into<String>) {
        if let Some(issue) = self.issues.iter_mut().find(|issue| issue.kind == kind) {
            issue.count += 1;
        } else {
            self.issues.push(ScoreImportIssue { kind, count: 1, example: example.into() });
        }
    }

    pub fn summary(&self) -> String {
        let mut summary = format!(
            "scanned {}, matched {}, imported {}, corrected {}, skipped {}, failed {}",
            self.scanned, self.matched, self.imported, self.corrected, self.skipped, self.failed
        );
        for issue in &self.issues {
            summary.push_str(&format!(
                "\n{} {}: {}",
                issue.kind.label(),
                issue.count,
                issue.example
            ));
        }
        if self.player_stats_imported {
            summary.push_str("\nimported cumulative player statistics");
        }
        if let Some(error) = &self.player_stats_error {
            summary.push_str(&format!("\nfailed to import cumulative player statistics: {error}"));
        }
        summary
    }
}

pub fn import_scores(
    request: &ScoreImportRequest,
    library_db: &mut LibraryDatabase,
    score_db: &mut ScoreDatabase,
    imported_at: i64,
) -> Result<ScoreImportReport> {
    import_files(request, library_db, score_db, None, imported_at)
}

pub fn import_profile_data(
    request: &ScoreImportRequest,
    library: &mut LibraryDatabase,
    scores: &mut ScoreDatabase,
    collection: &super::collection_db::CollectionDatabase,
    now: i64,
) -> Result<ScoreImportReport> {
    import_files(request, library, scores, Some(collection), now)
}

fn open_source(path: &Path) -> Result<Connection> {
    let source = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("failed to open source database: {}", path.display()))?;
    // The preflight and the actual import must see the same read-only snapshot.
    source.execute_batch("BEGIN")?;
    Ok(source)
}

// RuleScoreStore uses the same table layouts in separate files. In
// particular, scorelog has no per-row discriminator at all.
fn is_alternate_rule_database(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    name == "score-lunaticrave2.db"
        || matches!(
            name.strip_suffix(".db").and_then(|stem| stem.split_once('_')),
            Some((
                "score" | "scoredatalog" | "scorelog",
                "lr2" | "pulsus" | "raindrop" | "bemuse" | "angolmois"
            ))
        )
}

// ScoreDataLogDatabaseAccessor writes BMSPlayerRule.name(), not the
// requested primary rule. Legacy rows have no scoring_rule.
fn standard_rule(rule: Option<&str>) -> bool {
    let Some(rule) = rule else { return true };
    matches!(
        rule,
        "Beatoraja_5"
            | "Beatoraja_7"
            | "Beatoraja_9"
            | "Beatoraja_24"
            | "Beatoraja_Other"
            | "Default"
            | "beatoraja"
    )
}

fn skip_alternate_rule(report: &mut ScoreImportReport, rule: Option<&str>) -> bool {
    if standard_rule(rule) {
        return false;
    }
    report.skipped += 1;
    report.issue(
        ScoreImportIssueKind::Unsupported,
        format!("unsupported scoring_rule: {:?}", rule.unwrap_or_default()),
    );
    true
}

fn import_files(
    request: &ScoreImportRequest,
    library_db: &mut LibraryDatabase,
    score_db: &mut ScoreDatabase,
    collection: Option<&super::collection_db::CollectionDatabase>,
    imported_at: i64,
) -> Result<ScoreImportReport> {
    if !request.path.is_file() {
        bail!("score database file does not exist: {}", request.path.display());
    }
    if !request.kind.uses_lr2_schema() && is_alternate_rule_database(&request.path) {
        bail!("unsupported beatoraja scoring rule database: {}", request.path.display());
    }

    let source = open_source(&request.path)?;
    let mut check = preflight::Check::default();

    if request.kind.uses_lr2_schema() {
        check.lr2(&source, library_db)?;
        import_lr2_scores_with_device_type(
            &source,
            request.kind,
            library_db,
            score_db,
            imported_at,
            request.device_type,
        )
    } else if table_exists(&source, "scorelog")? {
        check.inspect(&source, "scorelog", library_db, false)?;
        if request.path.file_name().is_some_and(|s| s.eq_ignore_ascii_case("scorelog.db")) {
            for table in ["score", "scoredatalog"] {
                let sibling = request.path.with_file_name(format!("{table}.db"));
                if sibling.is_file() {
                    check.sibling(&sibling, table, library_db, true)?;
                }
            }
        }
        let mut report =
            updates::import(&source, request.kind, library_db, score_db, &check.rejected)?;
        report.merge(check.warnings);
        Ok(report)
    } else if table_exists(&source, "review")? || table_exists(&source, "song")? {
        let table = if table_exists(&source, "review")? { "review" } else { "song" };
        favorites::import(
            &source,
            table,
            library_db,
            collection.context("favorites require a collection database")?,
            imported_at,
            &Default::default(),
        )
    } else {
        let table = if table_exists(&source, "score")? { "score" } else { "scoredatalog" };
        check.inspect(&source, table, library_db, false)?;
        let bundled = request.path.file_name().is_some_and(|s| s.eq_ignore_ascii_case("score.db"));
        let mut files = Vec::new();
        if bundled {
            for name in ["scoredatalog", "scorelog"] {
                let path = request.path.with_file_name(format!("{name}.db"));
                if path.is_file()
                    && let Some(log) = check.sibling(&path, name, library_db, false)?
                {
                    files.push((path, name, Some(log)));
                }
            }
        }
        let preflight::Check { rejected, warnings, .. } = check;
        let device = if request.replace_device_kind {
            ImportDevice::Replace(request.device_type)
        } else if bundled {
            let previous_id = score_db.conn().query_row(
                "SELECT COALESCE(MAX(id),0) FROM score_history",
                [],
                |row| row.get(0),
            )?;
            ImportDevice::Companion { fallback: request.device_type, previous_id }
        } else {
            ImportDevice::Fallback(request.device_type)
        };
        let mut report = import_beatoraja_scores_with_device_type(
            &source,
            request.kind,
            library_db,
            score_db,
            imported_at,
            device,
        )?;
        report.merge(warnings);
        if bundled {
            let parent = request.path.parent().context("score.db parent")?;
            let mut reviewed = std::collections::HashSet::new();
            if collection.is_some() {
                let review = parent.join("songreview.db");
                let root = parent
                    .parent()
                    .filter(|p| p.file_name().is_some_and(|s| s.eq_ignore_ascii_case("player")))
                    .and_then(Path::parent);
                if review.is_file() {
                    files.push((review, "review", None));
                } else if let Some(root) = root {
                    files.push((root.join("songreview.db"), "review", None));
                }
                if let Some(root) = root {
                    files.push((root.join("songdata.db"), "song", None));
                }
            }
            for (path, table, log) in
                files.into_iter().filter(|(p, _, log)| log.is_some() || p.is_file())
            {
                let result = (|| {
                    let source = match log {
                        Some(log) => log,
                        None => open_source(&path)?,
                    };
                    match table {
                        "scoredatalog" => import_beatoraja_scores_with_device_type(
                            &source,
                            request.kind,
                            library_db,
                            score_db,
                            imported_at,
                            device,
                        ),
                        "scorelog" => {
                            updates::import(&source, request.kind, library_db, score_db, &rejected)
                        }
                        _ => {
                            let report = favorites::import(
                                &source,
                                table,
                                library_db,
                                collection.context("missing collection")?,
                                imported_at,
                                &reviewed,
                            )?;
                            if table == "review" {
                                // Like beatoraja's own migration, only fill zero/missing reviews from songdata.
                                reviewed = source.prepare(
                                    "SELECT lower(sha256) FROM review WHERE favorite<>0 AND sha256 IS NOT NULL",
                                )?.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
                            }
                            Ok(report)
                        }
                    }
                })();
                match result {
                    Ok(other) => report.merge(other),
                    Err(e) => {
                        report.failed += 1;
                        report.issue(
                            ScoreImportIssueKind::ReadFailure,
                            format!("{}: {e:#}", path.display()),
                        );
                    }
                }
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
fn import_lr2_scores(
    source: &Connection,
    kind: ScoreImportKind,
    library_db: &mut LibraryDatabase,
    score_db: &mut ScoreDatabase,
    imported_at: i64,
) -> Result<ScoreImportReport> {
    import_lr2_scores_with_device_type(
        source,
        kind,
        library_db,
        score_db,
        imported_at,
        InputDeviceKind::Keyboard,
    )
}

fn import_lr2_scores_with_device_type(
    source: &Connection,
    kind: ScoreImportKind,
    library_db: &mut LibraryDatabase,
    score_db: &mut ScoreDatabase,
    imported_at: i64,
    device_type: InputDeviceKind,
) -> Result<ScoreImportReport> {
    ensure_table(source, "score")?;
    // Owned index of canonical LR2-dan courses (md5 stage sequence -> score-db
    // course identity snapshot), built once before the row loop so the immutable
    // borrow of `library_db` is released before we start inserting course scores.
    let course_index = build_lr2_course_index(library_db)?;
    let mut report = ScoreImportReport::default();
    let mut chart_cache: HashMap<[u8; 32], ChartSource> = HashMap::new();
    let extra =
        optional_columns(source, "score", &["op_history", "clear_db", "clear_sd", "clear_ex"])?;
    let mut stmt = source.prepare(&format!(
        "SELECT hash, clear, perfect, great, good, bad, poor,
                totalnotes, maxcombo, minbp, playcount, clearcount, ghost, rseed, op_best
                , {extra} FROM score"
    ))?;
    let rows = stmt.query_map([], lr2_row)?;
    for row in rows {
        report.scanned += 1;
        let row = match row {
            Ok(row) => row,
            Err(error) => {
                report.failed += 1;
                report.issue(ScoreImportIssueKind::ReadFailure, format!("{error:#}"));
                tracing::warn!(%error, "failed to read LR2 score row");
                continue;
            }
        };
        // `op_best` describes the arrangement that produced LR2's best EX
        // score.  LR2's SCATTER / CONVERGE layouts cannot be represented by
        // BMZ, so reject the whole aggregate row rather than recording a
        // misleading option.  This happens before course handling as course
        // rows use the same source table and field.
        let options = match lr2_import_options(row.op_best) {
            Ok(options) => options,
            Err(error) => {
                report.skipped += 1;
                report.issue(
                    ScoreImportIssueKind::Unsupported,
                    format!("{}: op_best={} {error:?}", row.md5, row.op_best),
                );
                tracing::warn!(
                    hash = %row.md5,
                    op_best = row.op_best,
                    ?error,
                    "skipped LR2 score with unsupported best-play option"
                );
                continue;
            }
        };
        // LR2 stores course (dan) results in the same `score` table, keyed by a
        // 32-char marker segment followed by the constituent chart md5s (e.g. a
        // 160-char key for a 4-song course).  Resolve these to bmz courses and
        // import a course score for each canonical match (see import_lr2_course).
        if is_course_hash(&row.md5, 32) {
            // Keep the existing course contract: it requires a concrete u32 BP.
            // Unknown source BP is supported only for single-chart imports here.
            let Some(min_bp) = row.min_bp.and_then(|value| u32::try_from(value).ok()) else {
                report.failed += 1;
                report.issue(ScoreImportIssueKind::ReadFailure, "LR2 course minbp is unknown");
                continue;
            };
            import_lr2_course(
                &row,
                min_bp,
                &course_index,
                score_db,
                kind.rule_mode_enum(),
                imported_at,
                &mut report,
            )?;
            continue;
        }
        let md5 = match hex_to_hash::<16>(&row.md5) {
            Ok(md5) => md5,
            Err(error) => {
                report.failed += 1;
                report.issue(ScoreImportIssueKind::InvalidScore, format!("{}: {error:#}", row.md5));
                tracing::warn!(md5 = %row.md5, %error, "invalid LR2 score md5");
                continue;
            }
        };
        let Some(chart_sha256) = library_db.chart_sha256_by_md5(md5)? else {
            report.skipped += 1;
            report.issue(ScoreImportIssueKind::MissingChart, row.md5.clone());
            continue;
        };
        report.matched += 1;

        let ex_score = lr2_ex_score(&row);
        if !score_summary_is_sane(row.total_notes, row.max_combo, ex_score) {
            report.failed += 1;
            report.issue(
                ScoreImportIssueKind::InvalidScore,
                format!(
                    "{}: notes={}, combo={}, EX={ex_score}",
                    row.md5, row.total_notes, row.max_combo
                ),
            );
            tracing::warn!(
                md5 = %row.md5,
                source_notes = row.total_notes,
                max_combo = row.max_combo,
                ex_score,
                "LR2 score summary exceeds source note count"
            );
            continue;
        }
        let resolved = match resolve_import_ln_policy(
            library_db,
            chart_sha256,
            LnScorePolicy::ForceLn,
            row.total_notes,
            &mut chart_cache,
        ) {
            Ok(Some(resolved)) => resolved,
            Ok(None) => {
                report.failed += 1;
                let detail = note_count_mismatch_details(
                    &chart_cache[&chart_sha256].chart,
                    LnScorePolicy::ForceLn,
                    row.total_notes,
                );
                report.issue(ScoreImportIssueKind::NoteCountMismatch, detail.clone());
                tracing::warn!(
                    md5 = %row.md5,
                    detail,
                    source_notes = row.total_notes,
                    "LR2 score source note count does not match expected note count"
                );
                continue;
            }
            Err(error) => {
                report.failed += 1;
                report.issue(ScoreImportIssueKind::Metadata, format!("{}: {error:#}", row.md5));
                tracing::warn!(md5 = %row.md5, error = %format!("{error:#}"), "failed to resolve LR2 import chart");
                continue;
            }
        };

        let clear_type = lr2_clear_type(row.clear);
        let mut record = imported_score_record(
            chart_sha256,
            imported_at,
            clear_type,
            resolved.expected_notes,
            score_state_from_lr2(&row, resolved.expected_notes),
            row.random_seed,
            kind.rule_mode(),
            resolved.ln_policy,
        );
        record.source_kind = kind.source_kind();
        if record.source_kind == ScoreSourceKind::Beatoraja {
            record.seed_scheme = crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1.to_string();
        }
        record.arrange = options.arrange.to_persistent_str().to_string();
        record.arrange_2p = options.arrange_2p.to_persistent_str().to_string();
        record.applied_double_option = options.applied_double_option;
        record.double_option = options.applied_double_option.score_bucket();
        record.device_type = device_type;
        record.source_min_bp = imported_source_min_bp(row.min_bp, kind);
        let counts = ChartImportCounts {
            source_mode: Some(0),
            snapshot: row.import_counts(),
            details: row.details(),
            log_date: None,
        };
        match score_db.import_chart_score(&record, false, counts, DeviceCorrection::Replace)? {
            ImportedScoreReconciliation::Missing => {}
            ImportedScoreReconciliation::Unchanged => {
                report.skipped += 1;
                report.issue(ScoreImportIssueKind::Duplicate, row.md5.clone());
                continue;
            }
            ImportedScoreReconciliation::Corrected => {
                report.corrected += 1;
                continue;
            }
            ImportedScoreReconciliation::Ambiguous => {
                report.skipped += 1;
                report.issue(ScoreImportIssueKind::Unsupported, row.md5.clone());
                continue;
            }
        }
        report.imported += 1;
    }
    if table_exists(source, "player")? {
        match profiles::lr2_player(source, score_db) {
            Ok(saved) => report.player_stats_imported = saved,
            Err(error) => report.player_stats_error = Some(error.to_string()),
        }
    }
    Ok(report)
}

#[cfg(test)]
fn import_beatoraja_scores(
    source: &Connection,
    kind: ScoreImportKind,
    library_db: &LibraryDatabase,
    score_db: &mut ScoreDatabase,
    imported_at: i64,
) -> Result<ScoreImportReport> {
    import_beatoraja_scores_with_device_type(
        source,
        kind,
        library_db,
        score_db,
        imported_at,
        ImportDevice::Fallback(InputDeviceKind::Keyboard),
    )
}

fn import_beatoraja_scores_with_device_type(
    source: &Connection,
    kind: ScoreImportKind,
    library_db: &LibraryDatabase,
    score_db: &mut ScoreDatabase,
    imported_at: i64,
    device: ImportDevice,
) -> Result<ScoreImportReport> {
    // Use the same source snapshot for the per-chart scores and the cumulative
    // totals, even if the original client is still writing to the database.
    let _snapshot = source.is_autocommit().then(|| source.unchecked_transaction()).transpose()?;
    let table = if table_exists(source, "score")? {
        "score"
    } else if table_exists(source, "scoredatalog")? {
        "scoredatalog"
    } else {
        bail!("beatoraja score database must contain score or scoredatalog table");
    };

    // These markers are specific to RuleScoreStore and its attempt log,
    // even when the source was renamed or found next to score.db.
    if table_exists(source, "native_score")?
        || (table == "scoredatalog" && source.column_exists(None, table, "native_score")?)
    {
        bail!("unsupported beatoraja scoring rule database (native_score)");
    }
    let player_stats =
        if table == "score" { read_beatoraja_player_stats(source) } else { Ok(None) };
    let mut report = ScoreImportReport::default();
    let mut chart_cache: HashMap<[u8; 32], ChartSource> = HashMap::new();
    let mut course_index = None;
    let optional = optional_columns(
        source,
        table,
        &["playcount", "clearcount", "avgjudge", "trophy", "scoring_rule", "device_type"],
    )?;
    let sql = format!(
        "SELECT sha256, mode, clear, epg, lpg, egr, lgr, egd, lgd, ebd, lbd,
                epr, lpr, ems, lms, notes, combo, minbp, ghost, seed, date, option, {optional}
         FROM {table}"
    );
    let mut stmt = source.prepare(&sql)?;
    let rows = stmt.query_map([], beatoraja_row)?;
    let mut matched_aggregates = std::collections::HashSet::new();
    for row in rows {
        report.scanned += 1;
        let row = match row {
            Ok(row) => row,
            Err(error) => {
                report.failed += 1;
                report.issue(ScoreImportIssueKind::ReadFailure, format!("{error:#}"));
                tracing::warn!(%error, "failed to read beatoraja score row");
                continue;
            }
        };
        if skip_alternate_rule(&mut report, row.scoring_rule.as_deref()) {
            continue;
        }
        if is_course_hash(&row.sha256, 64) || (row.sha256.len() == 64 && row.mode >= 10) {
            if table == "score" {
                let index = match &course_index {
                    Some(index) => index,
                    None => course_index.insert(BeatorajaCourseIndex::load(library_db)?),
                };
                index.import(&row, kind, library_db, &mut chart_cache, score_db, &mut report)?;
            } else {
                report.skipped += 1;
                report.issue(ScoreImportIssueKind::Unsupported, "beatoraja course history row");
            }
            continue;
        }
        let chart_sha256 = match hex_to_hash::<32>(&row.sha256) {
            Ok(sha256) => sha256,
            Err(error) => {
                report.failed += 1;
                report.issue(
                    ScoreImportIssueKind::InvalidScore,
                    format!("{}: {error:#}", row.sha256),
                );
                tracing::warn!(sha256 = %row.sha256, %error, "invalid beatoraja score sha256");
                continue;
            }
        };
        if library_db.chart_id_by_sha256(chart_sha256)?.is_none() {
            report.skipped += 1;
            report.issue(ScoreImportIssueKind::MissingChart, row.sha256.clone());
            continue;
        }
        report.matched += 1;

        let setting = beatoraja_mode_to_ln_setting(row.mode);
        let chart_item = match import_chart_metadata(library_db, chart_sha256, &mut chart_cache) {
            Ok(chart) => chart,
            Err(error) => {
                report.failed += 1;
                report.issue(ScoreImportIssueKind::Metadata, format!("{}: {error:#}", row.sha256));
                tracing::warn!(sha256 = %row.sha256, error = %format!("{error:#}"), "failed to resolve beatoraja import metadata");
                continue;
            }
        };
        let ln_policy = score_ln_policy(setting, chart_item.ln_profile);
        let ex_score = beatoraja_ex_score(&row);
        if !score_summary_is_sane(row.total_notes, row.max_combo, ex_score) {
            report.failed += 1;
            report.issue(
                ScoreImportIssueKind::InvalidScore,
                format!(
                    "{}: notes={}, combo={}, EX={ex_score}",
                    row.sha256, row.total_notes, row.max_combo
                ),
            );
            tracing::warn!(
                sha256 = %row.sha256,
                source_notes = row.total_notes,
                max_combo = row.max_combo,
                ex_score,
                "beatoraja score summary exceeds source note count"
            );
            continue;
        }
        let resolved = match resolve_import_ln_policy(
            library_db,
            chart_sha256,
            ln_policy,
            row.total_notes,
            &mut chart_cache,
        ) {
            Ok(Some(resolved)) => resolved,
            Ok(None) => {
                report.failed += 1;
                let detail = format!(
                    "mode={} {}",
                    row.mode,
                    note_count_mismatch_details(&chart_item, ln_policy, row.total_notes)
                );
                report.issue(ScoreImportIssueKind::NoteCountMismatch, detail.clone());
                tracing::warn!(
                    sha256 = %row.sha256,
                    detail,
                    mode = row.mode,
                    source_notes = row.total_notes,
                    policy = ln_policy.as_str(),
                    "beatoraja score source note count does not match expected note count"
                );
                continue;
            }
            Err(error) => {
                report.failed += 1;
                report.issue(ScoreImportIssueKind::Metadata, format!("{}: {error:#}", row.sha256));
                tracing::warn!(
                    sha256 = %row.sha256,
                    error = %format!("{error:#}"),
                    "failed to resolve beatoraja import chart"
                );
                continue;
            }
        };

        let clear_type = beatoraja_clear_type(row.clear);
        let (arrange, arrange_2p) = beatoraja_arrange_options(row.option, &chart_item.mode);
        let mut record = imported_score_record(
            chart_sha256,
            normalize_imported_played_at(row.date).unwrap_or(imported_at),
            clear_type,
            resolved.expected_notes,
            score_state_from_beatoraja(&row, resolved.expected_notes),
            row.random_seed,
            kind.rule_mode(),
            resolved.ln_policy,
        );
        record.arrange = arrange.to_persistent_str().to_string();
        record.arrange_2p = arrange_2p.to_persistent_str().to_string();
        record.applied_double_option = beatoraja_double_option(row.option);
        record.double_option = record.applied_double_option.score_bucket();
        record.source_kind = kind.source_kind();
        if record.source_kind == ScoreSourceKind::Beatoraja {
            record.seed_scheme = crate::storage::replay::SEED_SCHEME_BEATORAJA_24BIT_V1.to_string();
        }
        // score.db combines best values from potentially different plays.
        // Only a per-play log can identify the actual input device.
        let recorded = if table == "scoredatalog" { row.device_type } else { None };
        let (device_type, correction) = device.resolve(recorded, &mut matched_aggregates);
        record.device_type = device_type;
        record.source_min_bp = imported_source_min_bp(row.min_bp, kind);
        let counts = ChartImportCounts {
            source_mode: Some(row.mode),
            snapshot: row.import_counts(),
            details: row.details(),
            log_date: (table == "scoredatalog")
                .then(|| normalize_imported_played_at(row.date).unwrap_or(0)),
        };
        let reconciliation =
            score_db.import_chart_score(&record, table == "score", counts, correction)?;
        match reconciliation {
            ImportedScoreReconciliation::Missing => {}
            ImportedScoreReconciliation::Unchanged => {
                report.skipped += 1;
                report.issue(ScoreImportIssueKind::Duplicate, row.sha256.clone());
                continue;
            }
            ImportedScoreReconciliation::Corrected => {
                report.corrected += 1;
                continue;
            }
            ImportedScoreReconciliation::Ambiguous => {
                report.skipped += 1;
                report.issue(
                    ScoreImportIssueKind::Unsupported,
                    format!(
                        "ambiguous aggregate history (multiple candidates or unknown origin): {}",
                        row.sha256
                    ),
                );
                continue;
            }
        }
        report.imported += 1;
    }
    let stats_result = player_stats.and_then(|stats| {
        if table == "score" && (stats.is_some() || table_exists(source, "keypress")?) {
            let tx = score_db.conn_mut().transaction()?;
            if let Some(stats) = stats {
                profiles::daily_snapshots(source, &tx)?;
                ScoreDatabase::store_imported_player_stats(&tx, &stats)?;
            }
            keypress::replace(source, &tx)?;
            tx.commit()?;
            report.player_stats_imported = true;
        }
        Ok(())
    });
    if let Err(error) = stats_result {
        tracing::warn!(%error, "failed to import cumulative player statistics");
        report.player_stats_error = Some(error.to_string());
    }
    Ok(report)
}

fn read_beatoraja_player_stats(source: &Connection) -> Result<Option<PlayerStats>> {
    if !table_exists(source, "player")? {
        return Ok(None);
    }
    // beatoraja reads the latest cumulative row. NULL numeric fields map to
    // zero in its PlayerData Java bean.
    let stats = source
        .query_row(
            "SELECT COALESCE(playcount, 0), COALESCE(clear, 0), COALESCE(playtime, 0),
                COALESCE(maxcombo, 0),
                COALESCE(epg, 0), COALESCE(lpg, 0), COALESCE(egr, 0), COALESCE(lgr, 0),
                COALESCE(egd, 0), COALESCE(lgd, 0), COALESCE(ebd, 0), COALESCE(lbd, 0),
                COALESCE(epr, 0), COALESCE(lpr, 0), COALESCE(ems, 0), COALESCE(lms, 0),
                COALESCE(date, 0)
         FROM player ORDER BY date DESC LIMIT 1",
            [],
            player_stats_from_row,
        )
        .optional()?;
    if stats.as_ref().is_some_and(|stats| stats.clear_count > stats.play_count) {
        bail!("player.clear exceeds player.playcount");
    }
    Ok(stats)
}

mod beatoraja_course;
mod course;
mod favorites;
mod ghost;
mod keypress;
mod options;
mod preflight;
pub(crate) use preflight::RescanRequired;
mod profiles;
mod rows;
mod updates;

fn optional_columns(source: &Connection, table: &str, names: &[&str]) -> Result<String> {
    let columns = source
        .prepare("SELECT lower(name) FROM pragma_table_info(?1)")?
        .query_map([table], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<std::collections::HashSet<_>>>()?;
    Ok(names
        .iter()
        .map(|name| if columns.contains(*name) { *name } else { "NULL" })
        .collect::<Vec<_>>()
        .join(","))
}

fn valid_avg(value: Option<i64>) -> Option<i64> {
    value.filter(|v| (0..i64::from(i32::MAX)).contains(v))
}

use beatoraja_course::BeatorajaCourseIndex;
use course::*;
pub(crate) use ghost::decode_lr2_battle_ghost;
use ghost::*;
use options::*;
use rows::*;

#[cfg(test)]
#[path = "score_import/tests.rs"]
mod tests;
