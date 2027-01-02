use super::*;
use bmz_chart::model::JudgeRankKind;

fn rank_kind_name(kind: JudgeRankKind) -> &'static str {
    match kind {
        JudgeRankKind::BmsRank => "BmsRank",
        JudgeRankKind::DefExRank => "DefExRank",
        JudgeRankKind::BmsonJudgeRank => "BmsonJudgeRank",
    }
}

/// Keep batched hash lookups below SQLite's historical 999-variable default.
pub(super) const CHART_HASH_LOOKUP_BATCH_SIZE: usize = 500;
pub(super) const CHART_ANALYSIS_LOOKUP_BATCH_SIZE: usize = 500;

pub(super) fn charts_by_hash_column<T>(
    conn: &Connection,
    column: &'static str,
    hashes: &[&str],
    columns: &str,
    map_row: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<HashMap<String, T>> {
    debug_assert!(matches!(column, "md5" | "sha256"));
    let mut map = HashMap::new();
    if hashes.is_empty() {
        return Ok(map);
    }

    let mut unique_hashes = hashes.to_vec();
    unique_hashes.sort_unstable();
    unique_hashes.dedup();

    for chunk in unique_hashes.chunks(CHART_HASH_LOOKUP_BATCH_SIZE) {
        let placeholders = std::iter::repeat_n("?", chunk.len()).collect::<Vec<_>>().join(", ");
        let sql = format!(
            "SELECT {columns}, latest.lookup_hash
             FROM charts c
             JOIN (
                 SELECT {column} AS lookup_hash, MAX(id) AS chart_id
                 FROM charts
                 WHERE {column} IN ({placeholders})
                 GROUP BY {column}
             ) latest ON latest.chart_id = c.id"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
            Ok((row.get::<_, String>("lookup_hash")?, map_row(row)?))
        })?;
        for row in rows {
            let (hash, chart) = row?;
            map.insert(hash, chart);
        }
    }
    Ok(map)
}

pub(super) const CHART_LIST_ITEM_COLUMNS: &str = "
    id,
    md5,
    sha256,
    title,
    subtitle,
    artist,
    difficulty_name,
    play_level,
    mode,
    total_notes,
    initial_bpm,
    COALESCE(min_bpm, initial_bpm),
    COALESCE(max_bpm, initial_bpm),
    length_ms,
    folder_path,
    stage_file,
    banner_file,
    backbmp_file,
    preview_file,
    COALESCE(has_document, 0),
    has_long_notes,
    has_mines,
    judge_rank,
    has_undefined_ln,
    has_defined_ln,
    has_defined_cn,
    has_defined_hcn,
    subartist,
    genre,
    COALESCE(bms_total, 0),
    undefined_ln_pairs,
    defined_ln_pairs,
    defined_cn_pairs,
    defined_hcn_pairs,
    has_bga,
    has_bms_random,
    has_defined_hln,
    defined_hln_pairs,
    kaleid_json, judge_rank_kind, lr2_rank, lr2_dsc,
    (SELECT MIN(f.path COLLATE NOCASE) FROM chart_file_links l
     JOIN chart_files f ON f.id = l.chart_file_id WHERE l.chart_id = charts.id)";

pub(super) const CHART_LIST_ITEM_COLUMNS_C: &str = "
    c.id,
    c.md5,
    c.sha256,
    c.title,
    c.subtitle,
    c.artist,
    c.difficulty_name,
    c.play_level,
    c.mode,
    c.total_notes,
    c.initial_bpm,
    COALESCE(c.min_bpm, c.initial_bpm),
    COALESCE(c.max_bpm, c.initial_bpm),
    c.length_ms,
    c.folder_path,
    c.stage_file,
    c.banner_file,
    c.backbmp_file,
    c.preview_file,
    COALESCE(c.has_document, 0),
    c.has_long_notes,
    c.has_mines,
    c.judge_rank,
    c.has_undefined_ln,
    c.has_defined_ln,
    c.has_defined_cn,
    c.has_defined_hcn,
    c.subartist,
    c.genre,
    COALESCE(c.bms_total, 0),
    c.undefined_ln_pairs,
    c.defined_ln_pairs,
    c.defined_cn_pairs,
    c.defined_hcn_pairs,
    c.has_bga,
    c.has_bms_random,
    c.has_defined_hln,
    c.defined_hln_pairs,
    c.kaleid_json, c.judge_rank_kind, c.lr2_rank, c.lr2_dsc,
    (SELECT MIN(f.path COLLATE NOCASE) FROM chart_file_links l
     JOIN chart_files f ON f.id = l.chart_file_id WHERE l.chart_id = c.id)";

pub(super) fn chart_list_item_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChartListItem> {
    let md5_hex: String = row.get(1)?;
    let md5 = hex_to_hash::<16>(&md5_hex)?;
    let sha256_hex: String = row.get(2)?;
    let sha256 = hex_to_hash::<32>(&sha256_hex)?;

    Ok(ChartListItem {
        chart_id: row.get(0)?,
        source_path: row.get::<_, Option<String>>(42)?.map(Into::into),
        md5,
        sha256,
        title: row.get(3)?,
        subtitle: row.get(4)?,
        artist: row.get(5)?,
        difficulty_name: row.get(6)?,
        play_level: row.get(7)?,
        mode: row.get(8)?,
        total_notes: row.get(9)?,
        initial_bpm: row.get(10)?,
        min_bpm: row.get(11)?,
        max_bpm: row.get(12)?,
        length_ms: row.get(13)?,
        folder_path: row.get(14)?,
        stage_file: row.get(15)?,
        banner_file: row.get(16)?,
        backbmp_file: row.get(17)?,
        preview_file: row.get(18)?,
        has_document: row.get(19)?,
        has_long_notes: row.get(20)?,
        has_mines: row.get(21)?,
        judge_rank: row.get(22)?,
        judge_rank_kind: match row.get_ref(39)? {
            rusqlite::types::ValueRef::Text(b"BmsRank") => Some(JudgeRankKind::BmsRank),
            rusqlite::types::ValueRef::Text(b"DefExRank") => Some(JudgeRankKind::DefExRank),
            rusqlite::types::ValueRef::Text(b"BmsonJudgeRank") => {
                Some(JudgeRankKind::BmsonJudgeRank)
            }
            _ => None,
        },
        lr2_rank: row.get(40)?,
        lr2_dsc: row.get(41)?,
        ln_profile: ChartLnProfile {
            has_undefined_ln: row.get(23)?,
            has_defined_ln: row.get(24)?,
            has_defined_cn: row.get(25)?,
            has_defined_hcn: row.get(26)?,
            has_defined_hln: row.get(36)?,
        },
        kaleid: serde_json::from_str(&row.get::<_, String>(38)?).unwrap_or_default(),
        subartist: row.get(27)?,
        genre: row.get(28)?,
        bms_total: row.get(29)?,
        ln_counts: ChartLnCounts {
            undefined_ln_pairs: row.get(30)?,
            defined_ln_pairs: row.get(31)?,
            defined_cn_pairs: row.get(32)?,
            defined_hcn_pairs: row.get(33)?,
            defined_hln_pairs: row.get(37)?,
        },
        has_bga: row.get(34)?,
        has_bms_random: row.get(35)?,
    })
}

pub(super) fn chart_bms_total(metadata_total: Option<f64>) -> f64 {
    metadata_total.unwrap_or(0.0)
}

pub(super) fn upsert_chart_file(
    conn: &Connection,
    record: &ChartImportSource<'_>,
    chart: &PreparedChartImport,
) -> Result<i64> {
    conn.prepare_cached(
        "INSERT INTO chart_files (
            root_id,
            path,
            file_size,
            modified_at,
            md5,
            sha256,
            scanned_at,
            first_seen_at,
            parse_status
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, 'Parsed')
        ON CONFLICT(path) DO UPDATE SET
            root_id = excluded.root_id,
            file_size = excluded.file_size,
            modified_at = excluded.modified_at,
            md5 = excluded.md5,
            sha256 = excluded.sha256,
            scanned_at = excluded.scanned_at,
            parse_status = excluded.parse_status
        RETURNING id",
    )?
    .query_row(
        params![
            record.root_id,
            path_key(record.file_path),
            record.file_size as i64,
            record.modified_at,
            chart.md5.as_str(),
            chart.sha256.as_str(),
            record.scanned_at,
        ],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

pub(super) fn write_chart(
    conn: &Connection,
    chart_id: Option<i64>,
    source: &ChartImportSource<'_>,
    chart: &PreparedChartImport,
) -> Result<i64> {
    // Generate both cached statements and their positional bindings from the
    // same fields at compile time. Only UPDATE needs the trailing chart ID.
    macro_rules! write_fields {
        (@placeholder $column:ident) => { ", ?" };
        ($first:ident => $head:expr, $($column:ident => $value:expr),+ $(,)?) => {{
            if let Some(id) = chart_id {
                const UPDATE: &str = concat!(
                    "UPDATE charts SET ", stringify!($first), " = ?",
                    $(", ", stringify!($column), " = ?",)+ " WHERE id = ?",
                );
                conn.prepare_cached(UPDATE)?.execute(params![$head, $($value,)+ id])?;
                Ok(id)
            } else {
                const INSERT: &str = concat!(
                    "INSERT INTO charts (", stringify!($first, $($column),+), ") VALUES (?",
                    $(write_fields!(@placeholder $column),)+ ")",
                );
                conn.prepare_cached(INSERT)?.execute(params![$head, $($value),+])?;
                Ok(conn.last_insert_rowid())
            }
        }};
    }

    let stats = &chart.stats;
    write_fields! {
        sha256 => chart.sha256.as_str(),
        md5 => chart.md5.as_str(),
        title => chart.metadata.title.as_str(),
        subtitle => chart.metadata.subtitle.as_str(),
        artist => chart.metadata.artist.as_str(),
        subartist => chart.metadata.subartist.as_str(),
        genre => chart.metadata.genre.as_str(),
        difficulty_name => chart.metadata.difficulty_name.as_str(),
        play_level => chart.metadata.play_level.as_str(),
        mode => chart.metadata.source_key_mode.as_str(),
        total_notes => chart.total_notes,
        initial_bpm => chart.metadata.initial_bpm,
        min_bpm => stats.min_bpm,
        max_bpm => stats.max_bpm,
        length_ms => chart.length_ms,
        ln_type => stats.ln_type,
        has_bga => chart.metadata.has_bga,
        has_long_notes => stats.has_long_notes,
        has_mines => stats.has_mines,
        folder_path => folder_path(source.file_path),
        stage_file => chart.metadata.stage_file.as_str(),
        preview_file => source.preview_file,
        banner_file => chart.metadata.banner_file.as_str(),
        backbmp_file => chart.metadata.backbmp_file.as_str(),
        judge_rank => chart.metadata.judge_rank,
        gauge_total => gauge_total_for_source(
            chart.metadata.source_key_mode,
            chart.metadata.total,
            stats.ln_counts.canonical_total_notes(chart.total_notes),
        ),
        bms_total => chart_bms_total(chart.metadata.total),
        has_undefined_ln => stats.ln_profile.has_undefined_ln,
        has_defined_ln => stats.ln_profile.has_defined_ln,
        has_defined_cn => stats.ln_profile.has_defined_cn,
        has_defined_hcn => stats.ln_profile.has_defined_hcn,
        undefined_ln_pairs => stats.ln_counts.undefined_ln_pairs,
        defined_ln_pairs => stats.ln_counts.defined_ln_pairs,
        defined_cn_pairs => stats.ln_counts.defined_cn_pairs,
        defined_hcn_pairs => stats.ln_counts.defined_hcn_pairs,
        has_bms_random => chart.metadata.has_bms_random,
        source_url => chart.metadata.source_url.as_str(),
        append_url => chart.metadata.append_url.as_str(),
        headers_json => chart_headers_json(),
        import_version => CHART_IMPORT_VERSION,
        has_defined_hln => stats.ln_profile.has_defined_hln,
        defined_hln_pairs => stats.ln_counts.defined_hln_pairs,
        kaleid_json => chart.kaleid_json.as_str(),
        judge_rank_kind => chart.metadata.judge_rank_kind.map(rank_kind_name),
        lr2_rank => chart.metadata.lr2_rank,
        lr2_dsc => chart.metadata.lr2_dsc,
    }
}

pub(super) fn chart_headers_json() -> &'static str {
    // Header values needed by the library have dedicated columns.  Do not
    // persist the raw header map: some BMS channel identifiers use Base62 and
    // were historically mistaken for headers, retaining complete note lines.
    "{}"
}

pub(in crate::storage) struct ChartImportAnalysis {
    stats: ChartStats,
    analysis: ChartAnalysis,
}

impl ChartImportAnalysis {
    pub(in crate::storage) fn new(chart: &PlayableChart) -> Self {
        let starts = chart.long_note_starts();
        let free_zone_notes = FreeZoneNotes::from_chart(chart);
        let stats = ChartStats::from_chart(chart, &starts, &free_zone_notes);
        let total = stats.ln_counts.canonical_total_notes(chart.total_notes);
        Self {
            stats,
            analysis: ChartAnalysis::from_chart_with_total(chart, &starts, &free_zone_notes, total),
        }
    }

    pub(in crate::storage) fn encode(self, chart: &PlayableChart) -> Result<PreparedChartImport> {
        let Self { stats, analysis } = self;
        let source = &chart.metadata;
        Ok(PreparedChartImport {
            md5: hash_to_hex(&chart.identity.file_md5),
            sha256: hash_to_hex(&chart.identity.file_sha256),
            total_notes: chart.total_notes,
            length_ms: chart.end_time.0 / 1_000,
            metadata: StoredChartMetadata {
                title: source.title.clone(),
                subtitle: source.subtitle.clone(),
                artist: source.artist.clone(),
                subartist: source.subartist.clone(),
                genre: source.genre.clone(),
                difficulty_name: source.difficulty_name.clone(),
                play_level: source.play_level.clone(),
                source_key_mode: chart.source_key_mode(),
                initial_bpm: source.initial_bpm,
                total: source.total,
                stage_file: source.stage_file.clone(),
                banner_file: source.banner_file.clone(),
                backbmp_file: source.backbmp_file.clone(),
                preview_file: source.preview_file.clone(),
                judge_rank: source.judge_rank,
                judge_rank_kind: source.judge_rank_spec.map(|spec| spec.kind),
                // LR2 re-reads both BMS and PMS. A missing
                // #RANK there defaults to NORMAL even when DEFEXRANK is set. A dynamic
                // #CONDITIONAL BMS uses the #RANK of its common part as play does after the
                // re-read; one whose text OpenLR2 cannot read keeps BMZ's headers (NULL).
                lr2_rank: bmz_chart::import::openlr2::reads_lr2_headers_in_play(chart)
                    .then_some(source.lr2_rank.unwrap_or(2)),
                lr2_dsc: source.lr2_dsc,
                has_bga: source.has_bga,
                has_bms_random: source.has_bms_random,
                source_url: source.source_url.clone(),
                append_url: source.append_url.clone(),
            },
            kaleid_json: serde_json::to_string(&source.kaleid)?,
            stats,
            summary: ChartAnalysisSummary {
                normal_notes: analysis.normal_notes,
                long_notes: analysis.long_notes,
                scratch_notes: analysis.scratch_notes,
                long_scratch_notes: analysis.long_scratch_notes,
                density: analysis.density,
                peak_density: analysis.peak_density,
                end_density: analysis.end_density,
                main_bpm: analysis.main_bpm,
            },
            total_gauge: analysis.total_gauge,
            distribution_json: pack_analysis_text(encode_distribution_compact(
                &analysis.distribution,
            ))?,
            speed_changes_json: pack_analysis_text(serde_json::to_string(
                &analysis.speed_changes,
            )?)?,
            lane_notes_json: pack_analysis_text(serde_json::to_string(&analysis.lane_notes)?)?,
        })
    }
}

pub(in crate::storage) struct PreparedChartImport {
    pub(super) md5: String,
    pub(super) sha256: String,
    total_notes: u32,
    length_ms: i64,
    metadata: StoredChartMetadata,
    kaleid_json: String,
    stats: ChartStats,
    summary: ChartAnalysisSummary,
    total_gauge: f64,
    distribution_json: rusqlite::types::Value,
    speed_changes_json: rusqlite::types::Value,
    lane_notes_json: rusqlite::types::Value,
}

impl PreparedChartImport {
    pub(in crate::storage) fn declared_preview_file(&self) -> &str {
        &self.metadata.preview_file
    }

    pub(in crate::storage) fn heap_bytes(&self) -> usize {
        let m = &self.metadata;
        [
            &self.md5,
            &self.sha256,
            &m.title,
            &m.subtitle,
            &m.artist,
            &m.subartist,
            &m.genre,
            &m.difficulty_name,
            &m.play_level,
            &m.stage_file,
            &m.banner_file,
            &m.backbmp_file,
            &m.preview_file,
            &m.source_url,
            &m.append_url,
            &self.kaleid_json,
        ]
        .into_iter()
        .map(String::capacity)
        .sum::<usize>()
            + [&self.distribution_json, &self.speed_changes_json, &self.lane_notes_json]
                .into_iter()
                .map(|value| match value {
                    rusqlite::types::Value::Text(text) => text.capacity(),
                    rusqlite::types::Value::Blob(blob) => blob.capacity(),
                    _ => 0,
                })
                .sum::<usize>()
    }
}

struct StoredChartMetadata {
    title: String,
    subtitle: String,
    artist: String,
    subartist: String,
    genre: String,
    difficulty_name: String,
    play_level: String,
    source_key_mode: bmz_core::key_mode::SourceKeyMode,
    initial_bpm: f64,
    total: Option<f64>,
    stage_file: String,
    banner_file: String,
    backbmp_file: String,
    preview_file: String,
    judge_rank: Option<i32>,
    judge_rank_kind: Option<JudgeRankKind>,
    lr2_rank: Option<i32>,
    lr2_dsc: bool,
    has_bga: bool,
    has_bms_random: bool,
    source_url: String,
    append_url: String,
}

pub(super) fn write_chart_analysis(
    conn: &Connection,
    chart_id: i64,
    prepared: &PreparedChartImport,
) -> Result<()> {
    let analysis = &prepared.summary;
    let values = params![
        chart_id,
        analysis.normal_notes,
        analysis.long_notes,
        analysis.scratch_notes,
        analysis.long_scratch_notes,
        analysis.density,
        analysis.peak_density,
        analysis.end_density,
        prepared.total_gauge,
        analysis.main_bpm,
        &prepared.distribution_json,
        &prepared.speed_changes_json,
        &prepared.lane_notes_json,
        CHART_IMPORT_VERSION,
    ];
    let unchanged: Option<bool> = conn
        .prepare_cached(
            "SELECT normal_notes IS ?2 AND long_notes IS ?3
             AND scratch_notes IS ?4 AND long_scratch_notes IS ?5
             AND density IS ?6 AND peak_density IS ?7 AND end_density IS ?8
             AND total_gauge IS ?9 AND main_bpm IS ?10
             AND distribution_json IS ?11 AND speed_changes_json IS ?12 AND lane_notes_json IS ?13,
             analysis_version IS ?14 AND loudness_lufs IS NULL AND loudness_analysis_version IS 0
         FROM chart_analysis WHERE chart_id = ?1",
        )?
        .query_row(values, |row| {
            let same_payload: bool = row.get(0)?;
            let same_version: bool = row.get(1)?;
            Ok(same_payload.then_some(same_version))
        })
        .optional()?
        .flatten();
    if let Some(same_version) = unchanged {
        if !same_version {
            conn.prepare_cached(
                "UPDATE chart_analysis
                 SET analysis_version = ?2, loudness_lufs = NULL, loudness_analysis_version = 0
                 WHERE chart_id = ?1",
            )?
            .execute(params![chart_id, CHART_IMPORT_VERSION])?;
        }
        return Ok(());
    }
    conn.prepare_cached(
        "INSERT INTO chart_analysis (
            chart_id, normal_notes, long_notes, scratch_notes, long_scratch_notes,
            density, peak_density, end_density, total_gauge, main_bpm,
            distribution_json, speed_changes_json, lane_notes_json, analysis_version
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14
        )
        ON CONFLICT(chart_id) DO UPDATE SET
            normal_notes = excluded.normal_notes,
            long_notes = excluded.long_notes,
            scratch_notes = excluded.scratch_notes,
            long_scratch_notes = excluded.long_scratch_notes,
            density = excluded.density,
            peak_density = excluded.peak_density,
            end_density = excluded.end_density,
            total_gauge = excluded.total_gauge,
            main_bpm = excluded.main_bpm,
            distribution_json = excluded.distribution_json,
            speed_changes_json = excluded.speed_changes_json,
            lane_notes_json = excluded.lane_notes_json,
            loudness_lufs = NULL,
            loudness_analysis_version = 0,
            analysis_version = excluded.analysis_version",
    )?
    .execute(values)?;
    Ok(())
}
