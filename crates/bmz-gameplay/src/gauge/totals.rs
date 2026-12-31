use super::*;

/// beatoraja `BMSPlayerRule.calculateDefaultTotal` 相当。
pub fn default_gauge_total(total_notes: u32) -> f64 {
    bmz_chart::model::beatoraja_default_total(RuleKeyMode::K7, total_notes)
}

/// LR2oraja endlessdream `BMSPlayerRule.calculateDefaultTotal` 相当。
pub fn lr2oraja_default_gauge_total(total_notes: u32) -> f64 {
    let notes = total_notes as f64;
    let extra = total_notes.saturating_sub(400).min(200) as f64;
    160.0 + (notes + extra) * 0.16
}

/// 譜面メタの `#TOTAL` が未指定または 0 以下のとき beatoraja 既定式へフォールバックする。
pub fn gauge_total_for_chart(metadata_total: Option<f64>, total_notes: u32) -> f64 {
    gauge_total_for_key_mode(RuleKeyMode::K7, metadata_total, total_notes)
}

/// Unmodified chart values for library listings and IR submissions.
///
/// ```compile_fail,E0308
/// use bmz_core::key_mode::PlayKeyModes;
/// use bmz_gameplay::gauge::gauge_total_for_source;
/// fn chart_total(modes: PlayKeyModes) -> f64 {
///     gauge_total_for_source(modes.layout(), None, 400)
/// }
/// ```
pub fn gauge_total_for_source(
    source: bmz_core::key_mode::SourceKeyMode,
    metadata_total: Option<f64>,
    total_notes: u32,
) -> f64 {
    let native = bmz_core::key_mode::PlayKeyModes::native(source);
    gauge_total_for_key_mode(native.rule(), metadata_total, total_notes)
}

/// 現在の判定モードでの値。BMSON は取り込み時に換算した TOTAL を優先する。
pub fn gauge_total_for_key_mode(
    mode: RuleKeyMode,
    metadata_total: Option<f64>,
    total_notes: u32,
) -> f64 {
    metadata_total
        .filter(|total| *total > 0.0)
        .unwrap_or_else(|| bmz_chart::model::beatoraja_default_total(mode, total_notes))
}

/// rule mode 別に、譜面メタの `#TOTAL` 未指定時の既定 TOTAL を返す。
pub fn gauge_total_for_chart_and_rule_mode(
    metadata_total: Option<f64>,
    total_notes: u32,
    rule_mode: RuleMode,
) -> f64 {
    if rule_mode == RuleMode::Lr2 {
        // LR2 keeps TOTAL as an int and replaces values below 1.
        return metadata_total
            .map(|total| f64::from(total as i32))
            .filter(|total| *total >= 1.0)
            .unwrap_or_else(|| openlr2_default_gauge_total(total_notes));
    }
    metadata_total.filter(|total| *total > 0.0).unwrap_or_else(|| match rule_mode {
        RuleMode::Beatoraja | RuleMode::Dx => default_gauge_total(total_notes),
        RuleMode::Lr2Oraja | RuleMode::Lr2 => lr2oraja_default_gauge_total(total_notes),
    })
}

/// OpenLR2's default TOTAL (LR2_bmsload.cpp), truncated to its int TOTAL.
pub fn openlr2_default_gauge_total(total_notes: u32) -> f64 {
    let notes = total_notes as i32;
    let calc = if notes < 400 {
        f64::from(notes) / 5.0 + 200.0
    } else if notes < 600 {
        f64::from(notes - 400) / 2.5 + 280.0
    } else {
        f64::from(notes - 600) / 5.0 + 360.0
    };
    f64::from((calc * 0.8) as i32)
}

pub fn gauge_total_for_play(
    metadata: &bmz_chart::model::ChartMetadata,
    total_notes: u32,
    rule_mode: RuleMode,
) -> f64 {
    gauge_total_with_header(metadata, metadata.total, total_notes, rule_mode)
}

/// Use the same selected branch, but read its TOTAL as the comparing rule
/// does. A primary, including an old replay, keeps its own loader's value.
pub fn gauge_total_for_comparison(
    chart: &bmz_chart::model::PlayableChart,
    total_notes: u32,
    rule_mode: RuleMode,
) -> f64 {
    let metadata = &chart.metadata;
    let total = if rule_mode == RuleMode::Lr2 {
        if bmz_chart::import::openlr2::reads_lr2_headers_in_play(chart) {
            metadata.lr2_comparison_headers().total.map(f64::from)
        } else {
            metadata.total
        }
    } else {
        metadata.pre_lr2_headers.map_or(metadata.total, |headers| headers.total)
    };
    gauge_total_with_header(metadata, total, total_notes, rule_mode)
}

fn gauge_total_with_header(
    metadata: &bmz_chart::model::ChartMetadata,
    total: Option<f64>,
    total_notes: u32,
    rule_mode: RuleMode,
) -> f64 {
    if rule_mode == RuleMode::Beatoraja
        && let Some(total) = metadata.beatoraja_modifier_total
    {
        return total;
    }
    if let Some(percent) = metadata.bmson_total_percent {
        let base = if rule_mode == RuleMode::Beatoraja {
            bmz_chart::model::beatoraja_default_total(metadata.key_modes.rule(), total_notes)
        } else {
            gauge_total_for_chart_and_rule_mode(None, total_notes, rule_mode)
        };
        return if percent > 0.0 { base * (percent / 100.0) } else { base };
    }
    if rule_mode == RuleMode::Beatoraja {
        return gauge_total_for_key_mode(metadata.key_modes.rule(), total, total_notes);
    }
    gauge_total_for_chart_and_rule_mode(total, total_notes, rule_mode)
}
