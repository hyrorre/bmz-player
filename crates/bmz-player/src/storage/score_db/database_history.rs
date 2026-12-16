use super::*;

impl ScoreDatabase {
    pub(crate) fn chart_sha256_for_history(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .conn
            .prepare_cached("SELECT chart_sha256 FROM score_history WHERE id = ?1")?
            .query_row([id], |row| row.get(0))
            .optional()?)
    }

    pub(crate) fn play_ir_privacy(
        &self,
        id: i64,
    ) -> Result<crate::ir::folder_privacy::PlayIrPrivacy> {
        let row = self.conn.prepare_cached(
            "SELECT p.chart_path, COALESCE(p.disabled, 0) OR COALESCE(cp.disabled, 0),
                    COALESCE(NULLIF(cp.sources_json, '[]'), NULLIF(p.course_charts_json, '[]'), '[]'),
                    COALESCE(c.chart_sha256s_json, '[]')
             FROM score_history h
             LEFT JOIN score_history_ir_privacy p ON p.score_history_id = h.id
             LEFT JOIN course_scores c ON c.id = h.course_score_id
             LEFT JOIN course_score_ir_privacy cp ON cp.course_score_id = c.id
             WHERE h.id = ?1"
        )?.query_row([id], |row| {
            Ok((row.get::<_, Option<String>>(0)?, row.get::<_, bool>(1)?,
                row.get::<_, String>(2)?, row.get::<_, String>(3)?))
        }).optional()?;
        let Some((source, disabled, charts, hashes)) = row else {
            return Ok(Default::default());
        };
        Ok(crate::ir::folder_privacy::PlayIrPrivacy {
            source: source.map(std::path::PathBuf::from),
            disabled,
            course: ir_course_sources(&charts, &hashes)?,
        })
    }

    pub(crate) fn course_ir_privacy(
        &self,
        id: i64,
    ) -> Result<(bool, Vec<crate::ir::folder_privacy::CourseIrChart>)> {
        let row = self.conn.prepare_cached(
            "SELECT COALESCE(p.disabled, 0), COALESCE(p.sources_json, '[]'), c.chart_sha256s_json
             FROM course_scores c
             LEFT JOIN course_score_ir_privacy p ON p.course_score_id = c.id
             WHERE c.id = ?1"
        )?.query_row([id], |row| {
            Ok((row.get(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
        }).optional()?;
        match row {
            Some((disabled, charts, hashes)) => {
                Ok((disabled, ir_course_sources(&charts, &hashes)?))
            }
            None => Ok((false, Vec::new())),
        }
    }

    /// IR replay upload 用に、score_history 行の replay_path を引く。
    /// 行が無い / 空文字なら None。
    pub fn replay_path_for_history(&self, score_history_id: i64) -> Result<Option<String>> {
        let path: Option<String> = self
            .conn
            .query_row(
                "SELECT replay_path FROM score_history WHERE id = ?1",
                params![score_history_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(path.filter(|path| !path.is_empty()))
    }

    pub fn recent_history(&self, limit: u32, offset: u32) -> Result<Vec<ScoreHistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT
                id,
                chart_sha256,
                played_at,
                clear_type,
                gauge_type,
                gauge_value,
                total_notes,
                ex_score,
                bp,
                cb,
                max_combo,
                autoplay,
                replay_path,
                course_score_id,
                ln_policy,
                old_clear_type,
                old_ex_score,
                old_max_combo,
                old_bp,
                old_cb,
                device_type,
                source_kind,
                applied_double_option,
                freq_semitones
            FROM score_history
            ORDER BY played_at DESC, id DESC
            LIMIT ?1 OFFSET ?2",
        )?;
        let rows = stmt.query_map(params![limit, offset], score_history_entry_from_row)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Into::into)
    }
}

fn ir_course_sources(
    charts: &str,
    hashes: &str,
) -> Result<Vec<crate::ir::folder_privacy::CourseIrChart>> {
    if charts != "[]" {
        return Ok(serde_json::from_str(charts)?);
    }
    let hashes: Vec<String> = serde_json::from_str(hashes)?;
    Ok(hashes
        .into_iter()
        .map(|hash| crate::ir::folder_privacy::CourseIrChart {
            source: None,
            sha256: Some(hash),
            md5: None,
        })
        .collect())
}
