use super::*;
use crate::screens::result_ir::{IrSubmitState, RankingLoadState, ResultIrState, ResultRankingTab};

pub(super) fn build_result_ir_content(
    ui: &mut egui::Ui,
    state: &mut ResultIrState,
    text: Localizer,
) {
    if let Some(notice) = &state.local_submission_notice {
        ui.small(notice);
        ui.separator();
    }
    for submission in &state.provider_submissions {
        ui.horizontal(|ui| {
            ui.strong(&submission.display_name);
            if submission.primary {
                ui.small(tr!(text, "result-ir-primary"));
            }
        });
        if let Some(reason) = submission.ineligible_reason() {
            // 受入条件で送信しなかった provider。送信ポリシーの「送信対象なし」と区別する。
            ui.label(tr!(text, "result-ir-ineligible"));
            ui.small(reason);
            ui.add_space(4.0);
            continue;
        }
        match &submission.state {
            IrSubmitState::Sending => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr!(text, "result-ir-submitting"));
                });
            }
            IrSubmitState::Done { submitted, failed, message } => {
                if *failed > 0 {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        tr!(
                            text,
                            "result-ir-submit-failed",
                            "failed" => *failed,
                            "submitted" => *submitted
                        ),
                    );
                    if let Some(message) = message {
                        ui.small(message.clone());
                    }
                } else if *submitted > 0 {
                    ui.colored_label(
                        egui::Color32::LIGHT_GREEN,
                        tr!(text, "result-ir-submitted", "submitted" => *submitted),
                    );
                } else if let Some(message) = message {
                    ui.small(message);
                } else {
                    ui.label(tr!(text, "result-ir-nothing-to-submit"));
                }
                if *submitted > 0
                    && *failed == 0
                    && let Some(message) = message
                {
                    ui.small(message);
                }
            }
        }
        ui.add_space(4.0);
    }

    ui.separator();
    if state.is_lr2_local_only() {
        ui.label(tr!(text, "ir-lr2-local-only"));
        return;
    }
    let mut selected_tab = None;
    ui.horizontal(|ui| {
        let global = state.active_tab == ResultRankingTab::Global;
        let rivals = state.active_tab == ResultRankingTab::SelfAndRivals;
        if ui.selectable_label(global, tr!(text, "result-ir-tab-global")).clicked() && !global {
            selected_tab = Some(ResultRankingTab::Global);
        }
        if state.supports_tab(ResultRankingTab::SelfAndRivals)
            && ui.selectable_label(rivals, tr!(text, "result-ir-tab-rivals")).clicked()
            && !rivals
        {
            selected_tab = Some(ResultRankingTab::SelfAndRivals);
        }
    });
    if let Some(tab) = selected_tab {
        state.select_tab(tab);
    }
    // タブ未選択のまま NotRequested の場合 (prefetch OFF) も取得を開始する。
    if matches!(state.active_state(), RankingLoadState::NotRequested) {
        state.select_tab(state.active_tab);
    }

    match state.active_state() {
        RankingLoadState::NotRequested | RankingLoadState::Loading => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr!(text, "result-ir-loading"));
            });
        }
        RankingLoadState::Failed(error) => {
            ui.colored_label(egui::Color32::LIGHT_RED, tr!(text, "result-ir-load-failed"));
            ui.small(error.clone());
        }
        RankingLoadState::Loaded(ranking) => {
            if let Some(view) = &ranking.all_rules {
                if !view.applied {
                    ui.small(tr!(text, "result-ir-same-rule"));
                } else if !view.clients.is_empty() {
                    ui.small(tr!(text, "result-ir-clients", "clients" => view.client_names()));
                }
            }
            if ranking.entries.is_empty() {
                ui.label(tr!(text, "result-ir-empty"));
            } else {
                egui::Grid::new("result_ir_ranking_grid").num_columns(5).striped(true).show(
                    ui,
                    |ui| {
                        ui.strong("#");
                        ui.strong(tr!(text, "result-ir-player"));
                        ui.strong(tr!(text, "course-column-ex"));
                        ui.strong(tr!(text, "result-ir-clear"));
                        ui.strong(tr!(text, "course-column-bp"));
                        ui.end_row();
                        for entry in &ranking.entries {
                            ui.monospace(entry.rank.to_string());
                            if let Some(origin) = &entry.origin {
                                ui.vertical(|ui| {
                                    ui.label(&entry.player_name);
                                    ui.small(origin);
                                });
                            } else {
                                ui.label(&entry.player_name);
                            }
                            ui.monospace(entry.ex_score.to_string());
                            ui.label(&entry.clear);
                            ui.monospace(entry.bp.to_string());
                            ui.end_row();
                        }
                    },
                );
                if let Some(rank) = ranking.self_rank {
                    ui.separator();
                    ui.label(tr!(text, "result-ir-self-rank", "rank" => rank));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::profile_config::{IrConfig, IrProviderConfig};
    use crate::ir::types::IrRankingScope;
    use crate::ln_policy::LnScorePolicy;
    use crate::screens::result_ir::{
        ResultIrRanking, ResultIrRankingEntry, cached_result_ir_state,
    };
    use crate::select_options::DoubleOptionScoreBucket;

    fn ranking_state(mut provider: IrProviderConfig) -> ResultIrState {
        provider.provider_key = provider.provider.clone();
        provider.enabled = true;
        let config = IrConfig {
            primary_provider: provider.provider_key.clone(),
            providers: vec![provider],
            ..IrConfig::default()
        };
        cached_result_ir_state(
            std::path::PathBuf::new(),
            &config,
            "chart".to_string(),
            None,
            None,
            LnScorePolicy::AutoLn,
            DoubleOptionScoreBucket::Off,
            bmz_gameplay::rule::RuleMode::Beatoraja,
            bmz_chart::kaleid::KaleidProvenance::imported(),
        )
        .unwrap()
    }

    #[test]
    fn bms_ir_panel_shows_the_web_filter_and_the_record_origin_in_a_narrow_window() {
        let mut state = ranking_state(IrProviderConfig::bms_ir());
        let response = serde_json::from_str(r#"{
            "chart":{"sha256":"chart"},
            "all_rules":{"applied":true,"clients":["lr2","bmz-oraja"]},
            "ranking":{"scope":"global","entries":[{
                "rank":1,"name_prefix":"[O/s]","player":{"id":"1","display_name":"Player"},
                "record":{"client_kind":"lr2","rule_mode":"Lr2Oraja","ghost_available":false,"seed_replayable":true},
                "score":{"ex_score":1400,"clear":"Hard","max_combo":800,"min_bp":2,"min_cb":0}
            }]}
        }"#).unwrap();
        let mut ranking = crate::screens::result_ir::chart_ranking_to_result_ir_ranking(&response);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(440.0, 260.0));
        let ctx = egui::Context::default();
        let mut render = |ranking| {
            state.global = RankingLoadState::Loaded(ranking);
            let output = ctx
                .run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                    build_result_ir_content(ui, &mut state, Localizer::new(AppLocale::En))
                });
            output
                .shapes
                .into_iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(text) = shape.shape
                        && screen.contains_rect(text.galley.rect.translate(text.pos.to_vec2()))
                    {
                        return Some(text.galley.text().to_string());
                    }
                    None
                })
                .collect::<Vec<_>>()
        };
        render(ranking.clone());
        let labels = render(ranking.clone());
        for expected in
            ["LR2, BMZ (beatoraja)", "[O/s]Player", "LR2 / LR2oraja", "1400", "Hard", "2"]
        {
            assert!(labels.iter().any(|label| label.contains(expected)), "{expected}: {labels:?}");
        }
        ranking.all_rules.as_mut().unwrap().applied = false;
        ranking.entries.clear();
        let labels = render(ranking);
        assert!(labels.iter().any(|label| label.contains("same rule")));
        assert!(!labels.iter().any(|label| label.contains("Included clients")));
    }

    #[test]
    fn result_ranking_stays_selected_and_scrolls_to_last_entry() {
        let mut state = ranking_state(IrProviderConfig::bmz_ir());
        state.global = RankingLoadState::Loaded(ResultIrRanking {
            all_rules: None,
            scope: IrRankingScope::Global,
            entries: (1..=100)
                .map(|rank| ResultIrRankingEntry {
                    origin: None,
                    rank,
                    player_name: format!("Player {rank}"),
                    ex_score: 1000 - rank,
                    clear: "Normal".to_string(),
                    bp: 0,
                    max_combo: 0,
                })
                .collect(),
            clear_rate: None,
            clear_counts: None,
            self_rank: Some(100),
            previous_rank: None,
            total: Some(100),
        });

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480.0, 300.0));
        let text = Localizer::new(AppLocale::En);
        let mut overlay = ResultPanelState::default();
        let started_at = std::time::Instant::now();
        let current_result = Some(started_at);
        let mut frame = |events, result_start: Option<std::time::Instant>| {
            if result_start.is_none() {
                overlay.request_raise();
            }
            ctx.run_ui(
                egui::RawInput { screen_rect: Some(screen), events, ..Default::default() },
                |ui| {
                    if let Some(started_at) = result_start {
                        overlay.show(
                            ui.ctx(),
                            ResultPanelDetails::Play(None),
                            Some(&mut state),
                            started_at,
                            text,
                        );
                    }
                },
            )
        };
        let visible_label = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|shape| {
                if let egui::Shape::Text(text) = &shape.shape
                    && text.galley.text() == label
                {
                    let bounds = text.galley.rect.translate(text.pos.to_vec2());
                    if screen.contains_rect(bounds) && shape.clip_rect.contains_rect(bounds) {
                        return Some(bounds.center());
                    }
                }
                None
            })
        };

        frame(vec![], current_result);
        let output = frame(vec![], current_result);
        assert!(visible_label(&output, "Player 1").is_none());
        assert!(visible_label(&output, "Lane results are unavailable.").is_some());
        let tab = visible_label(&output, "IR Rankings").unwrap();
        let button = |pressed| egui::Event::PointerButton {
            pos: tab,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(tab), button(true)], current_result);
        frame(vec![button(false)], current_result);
        let output = frame(vec![], None);
        assert!(visible_label(&output, "Player 1").is_none());
        let output = frame(vec![], current_result);
        let first = visible_label(&output, "Player 1").expect("first rank should be visible");
        assert!(visible_label(&output, "Player 100").is_none());
        let window =
            ctx.memory(|memory| memory.area_rect(egui::Id::new("result_overlay"))).unwrap();
        assert!(screen.contains_rect(window), "IR window outside viewport: {window:?}");

        frame(
            vec![
                egui::Event::PointerMoved(first),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, -200.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            current_result,
        );
        // ホイールの移動量は egui が複数フレームに分けて適用する。
        for _ in 0..12 {
            frame(vec![], current_result);
        }
        let output = frame(vec![], current_result);
        assert!(visible_label(&output, "Player 1").is_none());
        assert!(visible_label(&output, "Player 100").is_some(), "last rank should be visible");
        let output = frame(vec![], Some(started_at + std::time::Duration::from_secs(1)));
        assert!(visible_label(&output, "Player 100").is_some());
        assert!(visible_label(&output, "Lane results are unavailable.").is_none());
    }
}
