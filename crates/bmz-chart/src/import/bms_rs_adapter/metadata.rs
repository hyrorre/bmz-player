use super::*;

pub(super) fn build_metadata(bms: &Bms) -> IntermediateMetadata {
    let initial_bpm = bms
        .bpm
        .bpm
        .as_ref()
        .and_then(|sv| sv.value().as_ref().ok().map(|v| v.get()))
        .unwrap_or(130.0);
    let total = bms.judge.total.as_ref().and_then(|sv| sv.value().as_ref().ok().map(|v| v.get()));
    let judge_rank = bms.judge.rank.map(judge_level_to_int);
    let judge_rank_spec =
        judge_rank.map(|value| JudgeRankSpec { value, kind: JudgeRankKind::BmsRank });

    IntermediateMetadata {
        kaleid: crate::kaleid::KaleidProvenance::imported(),
        conditional: None,
        title: bms.music_info.title.clone().unwrap_or_default(),
        subtitle: bms.music_info.subtitle.clone().unwrap_or_default(),
        artist: bms.music_info.artist.clone().unwrap_or_default(),
        subartist: bms.music_info.sub_artist.clone().unwrap_or_default(),
        genre: bms.music_info.genre.clone().unwrap_or_default(),
        play_level: bms.metadata.play_level.map(|v| v.to_string()).unwrap_or_default(),
        difficulty_name: bms.metadata.difficulty.map(|v| v.to_string()).unwrap_or_default(),
        judge_rank,
        judge_rank_spec,
        legacy_judge_rank_spec: judge_rank_spec,
        lr2_rank: None,
        lr2_total: None,
        lr2_branch_headers: None,
        initial_bpm,
        total,
        total_is_bmson_percent: false,
        bmson_popn_5k: false,
        bmson_section_measures: 0..0,
        stage_file: bms
            .sprite
            .stage_file
            .as_ref()
            .map(|p| path_to_string(p.as_path()))
            .unwrap_or_default(),
        banner_file: bms
            .sprite
            .banner
            .as_ref()
            .map(|p| path_to_string(p.as_path()))
            .unwrap_or_default(),
        backbmp_file: bms
            .sprite
            .back_bmp
            .as_ref()
            .map(|p| path_to_string(p.as_path()))
            .unwrap_or_default(),
        preview_file: bms
            .music_info
            .preview_music
            .as_ref()
            .map(|p| path_to_string(p.as_path()))
            .unwrap_or_default(),
        volwav_percent: bms.volume.volume.relative_percent,
        long_note_mode: map_ln_mode(bms.repr.ln_mode),
        long_note_mode_defined: bms_has_explicit_ln_mode(bms),
        has_bga: false,
        has_bms_random: false,
        source_url: String::new(),
        append_url: String::new(),
        bms_headers: BTreeMap::new(),
        miss_text: None,
        key_mode: KeyMode::default(),
        base62_obj_ids: bms_uses_base62_obj_ids(bms),
        suppress_bar_lines: false,
    }
}

#[cfg(test)]
pub(super) fn extract_bms_headers_from_text(text: &str) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    for line in text.lines() {
        insert_bms_header_line(&mut headers, line);
    }
    headers
}

/// Records a header line of the original text. A later non-empty value replaces an
/// earlier one; an empty value only fills a header not seen yet.
pub(super) fn insert_bms_header_line(headers: &mut BTreeMap<String, String>, line: &str) {
    let Some(body) = line.trim().strip_prefix('#') else {
        return;
    };
    let body = body.trim_start();
    if body.is_empty() || is_bms_channel_command(body) {
        return;
    }
    let (name, value) = split_bms_header_command(body);
    if name.is_empty() {
        return;
    }
    let name = name.to_ascii_uppercase();
    if !value.is_empty() || !headers.contains_key(&name) {
        headers.insert(name, value.to_string());
    }
}

/// jbms-parser accepts the last valid command in the selected branch.
pub(super) fn parse_rank_header(line: &str) -> Option<JudgeRankSpec> {
    let body = line.strip_prefix('#')?;
    if !matches!(body.as_bytes().first(), Some(b'R' | b'r' | b'D' | b'd')) {
        return None;
    }
    // BMSDecoder skips one separator after the keyword (including ':').
    let (kind, tail) = if let Some((key, tail)) = body.split_at_checked(4)
        && key.eq_ignore_ascii_case("RANK")
    {
        (JudgeRankKind::BmsRank, tail)
    } else if let Some((key, tail)) = body.split_at_checked(9)
        && key.eq_ignore_ascii_case("DEFEXRANK")
    {
        (JudgeRankKind::DefExRank, tail)
    } else {
        return None;
    };
    let mut chars = tail.chars();
    chars.next()?;
    let arg = chars.as_str().trim();
    let value = if arg.is_ascii() {
        arg.parse::<i32>().ok()?
    } else {
        // Integer.parseInt also accepts full-width decimal digits.
        arg.chars()
            .map(|c| match c {
                '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
                _ => c,
            })
            .collect::<String>()
            .parse::<i32>()
            .ok()?
    };
    match kind {
        JudgeRankKind::BmsRank if !(0..=4).contains(&value) => None,
        JudgeRankKind::DefExRank if value < 1 => None,
        _ => Some(JudgeRankSpec { value, kind }),
    }
}

/// Older recordings used bms-rs' rank overridden by the last raw DEFEXRANK,
/// even when that header was in an inactive branch.
pub(super) fn legacy_defexrank(headers: &BTreeMap<String, String>) -> Option<JudgeRankSpec> {
    let value = parse_header_i32(headers.get("DEFEXRANK")?)?;
    Some(JudgeRankSpec { value, kind: JudgeRankKind::DefExRank })
}

pub(super) fn apply_rank_headers(
    chart: &mut IntermediateChart,
    rank: Option<JudgeRankSpec>,
    headers: &BTreeMap<String, String>,
) {
    let metadata = &mut chart.metadata;
    metadata.legacy_judge_rank_spec = legacy_defexrank(headers).or(metadata.judge_rank_spec);
    metadata.judge_rank_spec = rank;
    metadata.judge_rank = rank.map(|spec| spec.value);
}

pub(super) fn parse_header_i32(value: &str) -> Option<i32> {
    value.split_whitespace().next()?.parse().ok()
}

pub(super) fn split_bms_header_command(body: &str) -> (&str, &str) {
    match body.split_once(char::is_whitespace) {
        Some((name, value)) => (name, value.trim()),
        None => (body, ""),
    }
}

pub(super) fn is_bms_channel_command(body: &str) -> bool {
    split_bms_channel_command(body).is_some_and(|(_, tail)| !tail.is_empty())
}

pub(super) fn append_url_from_headers(headers: &BTreeMap<String, String>) -> String {
    for key in ["URL-WAV", "URLWAV", "URL_WAV"] {
        if let Some(url) = headers.get(key)
            && !url.is_empty()
        {
            return url.clone();
        }
    }
    String::new()
}

pub(super) fn bms_uses_base62_obj_ids(bms: &Bms) -> bool {
    if bms.repr.case_sensitive_obj_id {
        return true;
    }
    // bms-rs は `#BASE 62` 処理時に RefCell だけ更新し `repr.case_sensitive_obj_id` を
    // 立てないことがあるため、記録済みヘッダ行も見る。
    bms.repr.raw_command_lines.iter().any(|line| declares_base62(line))
}

/// `#BASE` 行が base62 を宣言しているか。
///
/// beatoraja / LR2orajaED-rian と同じく、値を trim 後の整数として読む
/// (`Integer.parseInt` 相当で、先頭の `+` と 0 埋めを受け付ける)。62 以外は base36 のまま。
pub(super) fn declares_base62(line: &str) -> bool {
    let Some(body) = line.trim_start().strip_prefix('#') else {
        return false;
    };
    let Some((name, value)) = body.split_once(char::is_whitespace) else {
        return false;
    };
    name.eq_ignore_ascii_case("BASE") && value.trim().parse::<i32>() == Ok(62)
}

pub(super) fn bms_has_explicit_ln_mode(bms: &Bms) -> bool {
    bms.repr.raw_command_lines.iter().any(|line| {
        let trimmed = line.trim_start();
        trimmed.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("#LNMODE"))
    })
}

pub(super) fn map_ln_mode(mode: LnMode) -> LongNoteMode {
    match mode {
        LnMode::Ln => LongNoteMode::Ln,
        LnMode::Cn => LongNoteMode::Cn,
        LnMode::Hcn => LongNoteMode::Hcn,
    }
}

pub(super) fn path_to_string(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

pub(super) fn judge_level_to_int(level: JudgeLevel) -> i32 {
    match level {
        JudgeLevel::VeryHard => 0,
        JudgeLevel::Hard => 1,
        JudgeLevel::Normal => 2,
        JudgeLevel::Easy => 3,
        JudgeLevel::OtherInt(v) => v.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
    }
}
