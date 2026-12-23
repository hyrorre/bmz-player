use super::*;
use rusqlite::params;

pub(super) fn import(
    source: &Connection,
    kind: ScoreImportKind,
    library: &LibraryDatabase,
    scores: &mut ScoreDatabase,
    rejected: &preflight::RejectedPlays,
) -> Result<ScoreImportReport> {
    let optional =
        optional_columns(source, "scorelog", &["oldavgjudge", "avgjudge", "scoring_rule"])?;
    let mut stmt = source.prepare(&format!(
        "SELECT sha256, mode, date, oldclear, clear, oldscore, score, oldcombo, combo,
                oldminbp, minbp, {optional} FROM scorelog"
    ))?;
    let mut rows = stmt.query([])?;
    let mut report = ScoreImportReport::default();
    let mut courses = None;
    let mut cache = HashMap::new();
    let tx = scores.conn_mut().transaction()?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO imported_best_updates VALUES
             (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)
             ON CONFLICT DO NOTHING",
        )?;
        while let Some(row) = rows.next()? {
            report.scanned += 1;
            let result = (|| -> Result<()> {
                if skip_alternate_rule(&mut report, row.get::<_, Option<String>>(13)?.as_deref()) {
                    return Ok(());
                }
                let sha = row.get::<_, String>(0)?.to_ascii_lowercase();
                let mode: i64 = row.get(1)?;
                let date =
                    normalize_imported_played_at(row.get(2)?).context("invalid scorelog date")?;
                anyhow::ensure!(mode >= 0, "invalid scorelog mode");
                if rejected.contains(&(sha.clone(), mode, date)) {
                    report.skipped += 1;
                    report.issue(
                        ScoreImportIssueKind::NoteCountMismatch,
                        format!("{sha} mode={mode} date={date}"),
                    );
                    return Ok(());
                }
                let (target, hash, ln) =
                    if is_course_hash(&sha, 64) || (sha.len() == 64 && mode >= 10) {
                        let index = match &courses {
                            Some(index) => index,
                            None => courses.insert(BeatorajaCourseIndex::load(library)?),
                        };
                        let Some((_, identity, ln, _)) =
                            index.resolve(&sha, mode, library, &mut cache, &mut report)?
                        else {
                            return Ok(());
                        };
                        ("course", identity.course_hash.clone(), ln)
                    } else {
                        let hash = hex_to_hash::<32>(&sha)?;
                        if library.chart_id_by_sha256(hash)?.is_none() {
                            report.skipped += 1;
                            report.issue(ScoreImportIssueKind::MissingChart, sha);
                            return Ok(());
                        }
                        let chart = import_chart_metadata(library, hash, &mut cache)?;
                        (
                            "chart",
                            sha,
                            score_ln_policy(beatoraja_mode_to_ln_setting(mode), chart.ln_profile),
                        )
                    };
                let old_clear: u32 = row.get(3)?;
                let clear: u32 = row.get(4)?;
                let old_ex: u32 = row.get(5)?;
                let ex: u32 = row.get(6)?;
                let old_combo: u32 = row.get(7)?;
                let combo: u32 = row.get(8)?;
                anyhow::ensure!(
                    old_clear <= clear && clear <= 10 && old_ex <= ex && old_combo <= combo,
                    "invalid scorelog improvement"
                );
                let added = insert.execute(params![
                    target,
                    hash,
                    kind.source_kind().as_str(),
                    mode,
                    ln.as_str(),
                    kind.rule_mode(),
                    date,
                    old_clear,
                    clear,
                    old_ex,
                    ex,
                    old_combo,
                    combo,
                    imported_source_min_bp(row.get(9)?, kind),
                    imported_source_min_bp(row.get(10)?, kind),
                    valid_avg(row.get(11)?),
                    valid_avg(row.get(12)?)
                ])?;
                report.matched += 1;
                if added > 0 {
                    report.imported += 1;
                } else {
                    report.skipped += 1;
                }
                Ok(())
            })();
            if let Err(error) = result {
                report.failed += 1;
                report.issue(ScoreImportIssueKind::ReadFailure, error.to_string());
            }
        }
    }
    tx.commit()?;
    Ok(report)
}
