use super::*;

/// beatoraja `BMSPlayerRule.calculateDefaultTotal` 相当。
pub fn default_gauge_total(total_notes: u32) -> f64 {
    bmz_chart::model::beatoraja_default_total(KeyMode::K7, total_notes)
}

/// LR2oraja endlessdream `BMSPlayerRule.calculateDefaultTotal` 相当。
pub fn lr2oraja_default_gauge_total(total_notes: u32) -> f64 {
    let notes = total_notes as f64;
    let extra = total_notes.saturating_sub(400).min(200) as f64;
    160.0 + (notes + extra) * 0.16
}

/// 譜面メタの `#TOTAL` が未指定または 0 以下のとき beatoraja 既定式へフォールバックする。
pub fn gauge_total_for_chart(metadata_total: Option<f64>, total_notes: u32) -> f64 {
    gauge_total_for_key_mode(KeyMode::K7, metadata_total, total_notes)
}

/// 選曲・リザルト・IR の共通値。BMSON は取り込み時に換算した TOTAL を優先する。
pub fn gauge_total_for_key_mode(
    mode: KeyMode,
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
    metadata_total.filter(|total| *total > 0.0).unwrap_or_else(|| match rule_mode {
        RuleMode::Beatoraja | RuleMode::Dx => default_gauge_total(total_notes),
        RuleMode::Lr2Oraja => lr2oraja_default_gauge_total(total_notes),
    })
}

pub fn gauge_total_for_play(
    metadata: &bmz_chart::model::ChartMetadata,
    total_notes: u32,
    rule_mode: RuleMode,
) -> f64 {
    if let Some(percent) = metadata.bmson_total_percent {
        let base = if rule_mode == RuleMode::Beatoraja {
            bmz_chart::model::beatoraja_default_total(metadata.key_mode, total_notes)
        } else {
            gauge_total_for_chart_and_rule_mode(None, total_notes, rule_mode)
        };
        return if percent > 0.0 { base * (percent / 100.0) } else { base };
    }
    if rule_mode == RuleMode::Beatoraja {
        return gauge_total_for_key_mode(metadata.key_mode, metadata.total, total_notes);
    }
    gauge_total_for_chart_and_rule_mode(metadata.total, total_notes, rule_mode)
}
