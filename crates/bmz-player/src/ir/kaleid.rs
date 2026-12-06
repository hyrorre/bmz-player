//! Provider acceptance is separate from best-effort playback and local persistence.
use bmz_chart::kaleid::KaleidProvenance;

pub fn bms_ir_block_reason(chart: &KaleidProvenance) -> Option<&'static str> {
    if chart.version != bmz_chart::kaleid::INTERPRETATION_VERSION {
        return Some(
            "BMS-IR: このプレイの拡張解釈情報がありません。旧結果を再スキャンだけで送信可能にはできません。",
        );
    }
    bms_ir_feature_block_reason(chart)
}

fn bms_ir_feature_block_reason(chart: &KaleidProvenance) -> Option<&'static str> {
    if chart.partial() {
        return Some("BMS-IR: 部分対応・不正拡張を含む結果の受入条件は未確認です。");
    }
    let features = chart.source.union(chart.effective);
    if features.hln
        || features.conditional
        || features.free_zone
        || features.potion
        || features.dummy
    {
        return Some(
            "BMS-IR: HLN・動的分岐・フリーゾーン・ポーション・ダミーの受入条件は未確認です。FORCEやEXTRA NOTE適用後も元譜面の機能で判定します。",
        );
    }
    None
}

pub fn rian_ir_block_reason(chart: &KaleidProvenance) -> Option<&'static str> {
    if chart.partial() {
        return Some("rianIR: この部分対応結果がED-rianと同じ解釈になることを確認できていません。");
    }
    if chart.version > bmz_chart::kaleid::INTERPRETATION_VERSION {
        return Some("rianIR: この結果のKaleid解釈バージョンに対応していません。");
    }
    None
}

/// The caller must additionally verify saved ForceLn, actual LN, and the
/// provider's existing mode/assist/chart match conditions. Source HLN alone is
/// allowed after FORCE LN; no other gameplay extension is erased by options.
pub fn bokutachi_block_reason(chart: &KaleidProvenance) -> Option<&'static str> {
    if chart.version != bmz_chart::kaleid::INTERPRETATION_VERSION {
        return Some(
            "Bokutachi: this play has no supported Kaleid interpretation evidence; rescanning cannot certify an old result",
        );
    }
    if chart.partial() {
        return Some("Bokutachi: partial or invalid extensions are not eligible");
    }
    if chart.effective.hln {
        return Some(
            "Bokutachi: native HLN is not eligible; FORCE LN and matching registered note counts are required",
        );
    }
    let features = chart.source.union(chart.effective);
    if features.conditional || features.free_zone || features.potion || features.dummy {
        return Some(
            "Bokutachi: dynamic branches, free zones, potions and dummy notes are not eligible, including after option conversion",
        );
    }
    None
}

pub fn block_reason(
    provider: &crate::config::profile_config::IrProviderConfig,
    chart: &KaleidProvenance,
) -> Option<&'static str> {
    if super::bms_ir::is_bms_ir_config(provider) {
        bms_ir_block_reason(chart)
    } else if super::rian_ir::is_rian_ir_config(provider) {
        rian_ir_block_reason(chart)
    } else if super::bokutachi::is_config(provider) {
        bokutachi_block_reason(chart)
    } else {
        None
    }
}

/// Select can look up an existing ranking before the local library is re-imported.
pub fn select_ranking_block_reason(
    provider: &crate::config::profile_config::IrProviderConfig,
    chart: &KaleidProvenance,
) -> Option<&'static str> {
    if super::bms_ir::is_bms_ir_config(provider) && chart.version == 0 {
        bms_ir_feature_block_reason(chart)
    } else {
        block_reason(provider, chart)
    }
}

pub fn ensure_course_supported(
    provider: &crate::config::profile_config::IrProviderConfig,
    payload: &serde_json::Value,
) -> anyhow::Result<()> {
    if !super::bms_ir::is_bms_ir_config(provider) && !super::rian_ir::is_rian_ir_config(provider) {
        return Ok(());
    }
    let entries =
        payload.pointer("/play_options/entry_kaleid").and_then(serde_json::Value::as_array);
    // Old rianIR course jobs retain their original eligibility. BMS-IR needs evidence for every stage.
    if let Some(entries) = entries {
        let chart_count = payload
            .pointer("/course/charts")
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len);
        if entries.len() != chart_count {
            anyhow::bail!("course Kaleid evidence does not cover every chart");
        }
        for entry in entries {
            let provenance: KaleidProvenance = serde_json::from_value(entry.clone())?;
            if let Some(reason) = block_reason(provider, &provenance) {
                anyhow::bail!(reason);
            }
        }
    } else if super::bms_ir::is_bms_ir_config(provider) {
        anyhow::bail!("BMS-IR: コース各曲の拡張解釈情報がありません。");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::profile_config::IrProviderConfig;
    use bmz_chart::kaleid::KaleidFeatures;

    #[test]
    fn provider_matrix_uses_source_and_effective_features_but_not_unused_declarations() {
        let bmz = IrProviderConfig::bmz_ir();
        let rian = IrProviderConfig::rian_ir();
        let bms = IrProviderConfig::bms_ir();
        let normal = KaleidProvenance::imported();
        assert!(block_reason(&bms, &normal).is_none()); // Includes extension-only .bmc.
        let mut declared = normal.clone();
        declared.declared.hln = true;
        assert!(block_reason(&bms, &declared).is_none());
        for features in [
            KaleidFeatures { hln: true, ..Default::default() },
            KaleidFeatures { conditional: true, ..Default::default() },
            KaleidFeatures { free_zone: true, ..Default::default() },
            KaleidFeatures { potion: true, ..Default::default() },
            KaleidFeatures { dummy: true, ..Default::default() },
            KaleidFeatures { hln: true, potion: true, conditional: true, ..Default::default() },
        ] {
            for source in [true, false] {
                let chart = KaleidProvenance {
                    source: if source { features } else { Default::default() },
                    effective: if source { Default::default() } else { features },
                    ..normal.clone()
                };
                assert!(block_reason(&bmz, &chart).is_none());
                assert!(block_reason(&rian, &chart).is_none());
                assert!(block_reason(&bms, &chart).is_some());
            }
        }
        let audio_visual = KaleidProvenance {
            source: KaleidFeatures { typed_end: true, bar_line: true, ..Default::default() },
            ..normal.clone()
        };
        assert!(block_reason(&bms, &audio_visual).is_none());
        let partial =
            KaleidProvenance { diagnostics: vec!["invalid object ignored".into()], ..normal };
        assert!(block_reason(&bmz, &partial).is_none());
        assert!(block_reason(&rian, &partial).is_some());
        assert!(block_reason(&bms, &partial).is_some());
        assert!(block_reason(&bms, &KaleidProvenance::default()).is_some());
    }

    #[test]
    fn zero_padded_lnmode_charts_share_plain_lnmode_ir_eligibility() {
        use bmz_chart::import::{BmsRandomSource, import_chart_bytes_with_random_source};
        let import = |value: &str, extra: &str| {
            let text = format!(
                "#TITLE Lnmode\n#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n#LNOBJ 02\n\
                 #LNMODE {value}\n#00116:01000002\n#00111:01000002\n{extra}"
            );
            import_chart_bytes_with_random_source(
                std::path::Path::new("lnmode.bms"),
                text.as_bytes(),
                BmsRandomSource::Seed(Some(1)),
                false,
            )
            .unwrap()
            .chart
            .metadata
            .kaleid
        };
        let rian = IrProviderConfig::rian_ir();
        let bms = IrProviderConfig::bms_ir();
        for (plain, padded) in [("1", "01"), ("2", "02"), ("3", "03"), ("4", "04")] {
            for extra in ["", "#001H1:01\n"] {
                let (plain, padded) = (import(plain, extra), import(padded, extra));
                for provider in [&rian, &bms] {
                    assert_eq!(block_reason(provider, &padded), block_reason(provider, &plain));
                    assert_eq!(
                        select_ranking_block_reason(provider, &padded),
                        select_ranking_block_reason(provider, &plain)
                    );
                }
            }
        }
        for value in ["01", "02", "03", "04"] {
            assert!(block_reason(&rian, &import(value, "")).is_none(), "#LNMODE {value}");
        }
        for value in ["01", "02", "03"] {
            assert!(block_reason(&bms, &import(value, "")).is_none(), "#LNMODE {value}");
        }
        // HLN and Kaleid dummy notes keep the BMS-IR restriction after the fix.
        assert!(block_reason(&bms, &import("04", "")).is_some());
        assert!(block_reason(&bms, &import("01", "#001H1:01\n")).is_some());
        for value in ["0", "5", "1.0"] {
            assert!(block_reason(&rian, &import(value, "")).is_some(), "#LNMODE {value}");
            assert!(block_reason(&bms, &import(value, "")).is_some(), "#LNMODE {value}");
        }
    }

    #[test]
    fn courses_apply_the_same_policy_to_unplayed_stages_and_legacy_jobs() {
        let mut payload = serde_json::json!({"course": {"charts": ["a", "b"]},
            "play_options": {"entry_kaleid": [KaleidProvenance::imported(), KaleidProvenance::imported()]}});
        assert!(ensure_course_supported(&IrProviderConfig::bms_ir(), &payload).is_ok());
        payload["play_options"]["entry_kaleid"][1]["source"]["conditional"] = true.into();
        assert!(ensure_course_supported(&IrProviderConfig::bms_ir(), &payload).is_err());
        assert!(ensure_course_supported(&IrProviderConfig::rian_ir(), &payload).is_ok());
        assert!(ensure_course_supported(&IrProviderConfig::bmz_ir(), &payload).is_ok());
        assert!(
            ensure_course_supported(&IrProviderConfig::bms_ir(), &serde_json::json!({})).is_err()
        );
    }

    #[test]
    fn bms_ir_select_can_look_up_legacy_charts_and_courses_without_submission_evidence() {
        let provider = IrProviderConfig::bms_ir();
        // The library migration leaves existing chart rows with this JSON value.
        let legacy: KaleidProvenance = serde_json::from_str("{}").unwrap();
        let normal = KaleidProvenance::imported();
        for chart in [&legacy, &normal] {
            assert!(select_ranking_block_reason(&provider, chart).is_none());
        }
        assert!(block_reason(&provider, &legacy).is_some());
        let course = serde_json::json!({
            "course": { "charts": ["a", "b"] },
            "play_options": { "entry_kaleid": [&legacy, &normal] },
        });
        assert!(ensure_course_supported(&provider, &course).is_err());

        let known_unsupported = KaleidProvenance {
            source: KaleidFeatures { hln: true, ..Default::default() },
            ..legacy
        };
        assert!(select_ranking_block_reason(&provider, &known_unsupported).is_some());
        let future =
            KaleidProvenance { version: bmz_chart::kaleid::INTERPRETATION_VERSION + 1, ..normal };
        assert!(select_ranking_block_reason(&provider, &future).is_some());
    }
}
