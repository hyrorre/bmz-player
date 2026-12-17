use crate::gauge::GaugeDeathPoint;

pub(super) enum Effect {
    Judge(JudgementEvent),
    Hold(crate::judge::model::HoldGaugeEvent),
    Mine(crate::judge::model::MineHitEvent),
    Potion(crate::judge::model::PotionHitEvent),
}

/// Keep sounds on the original outcome. At equal times, apply holds before
/// other effects, then order by lane. Stable ties preserve judge/mine/potion order.
pub(super) fn take_ordered_effects(
    outcome: &mut JudgeOutcome,
    has_hln: bool,
) -> Option<Vec<(TimeUs, usize, Effect)>> {
    if !has_hln && outcome.hold_ticks.is_empty() && outcome.potion_hits.is_empty() {
        return None;
    }
    let mut effects = Vec::new();
    effects.extend(
        std::mem::take(&mut outcome.events)
            .into_iter()
            .map(|e| (e.time, e.lane.index(), Effect::Judge(e))),
    );
    effects.extend(
        std::mem::take(&mut outcome.hold_ticks)
            .into_iter()
            .map(|e| (e.time, e.lane.index(), Effect::Hold(e))),
    );
    effects.extend(
        std::mem::take(&mut outcome.mine_hits)
            .into_iter()
            .map(|e| (e.time, e.lane.index(), Effect::Mine(e))),
    );
    effects.extend(
        std::mem::take(&mut outcome.potion_hits)
            .into_iter()
            .map(|e| (e.time, e.lane.index(), Effect::Potion(e))),
    );
    effects.sort_by_key(|(time, lane, effect)| (*time, !matches!(effect, Effect::Hold(_)), *lane));

    Some(effects)
}

pub fn apply_judge_outcome(
    session: &mut GameSession,
    outcome: JudgeOutcome,
) -> Vec<JudgementEvent> {
    apply_judge_outcome_with_display_time(session, outcome, None)
}

pub(super) fn apply_judge_outcome_with_display_time(
    session: &mut GameSession,
    mut outcome: JudgeOutcome,
    display_time: Option<TimeUs>,
) -> Vec<JudgementEvent> {
    let has_hln = session.chart.long_notes.iter().any(|pair| {
        pair.mode.unwrap_or(session.chart.metadata.long_note_mode) == LongNoteMode::Hln
    });
    if has_hln && session.state == PlayState::Failed {
        return Vec::new();
    }
    // HLN の BODY と通常判定は時刻順に適用する。上限クリップや HARD 落ちを
    // フレーム分割に依存させず、BODY 自体はスコア/コンボへ流さない。
    let mut timed_events = Vec::new();
    if let Some(effects) = take_ordered_effects(&mut outcome, has_hln) {
        let mut failed_at = None;
        for (time, _, effect) in effects {
            if session.state == PlayState::Failed {
                break;
            }
            match effect {
                Effect::Judge(event) => timed_events.extend(apply_untimed_judge_outcome(
                    session,
                    JudgeOutcome { events: vec![event], ..Default::default() },
                    display_time,
                )),
                Effect::Mine(hit) => {
                    apply_untimed_judge_outcome(
                        session,
                        JudgeOutcome { mine_hits: vec![hit], ..Default::default() },
                        display_time,
                    );
                }
                Effect::Hold(event) => {
                    #[cfg(test)]
                    super::hcn::hold_log::push(super::hcn::hold_log::Owner::Primary, &event);
                    let display_only = session.display_only_lane_mask[event.lane.index()];
                    if display_only && session.opponent.independent.is_some() {
                        continue;
                    }
                    let closed_before = session.gauge.current_closes_play_on_zero();
                    let gauge = if display_only {
                        session.opponent.gauge.as_mut()
                    } else {
                        Some(&mut session.gauge)
                    };
                    if let Some(gauge) = gauge {
                        let previous = gauge.current().value;
                        if event.increase {
                            gauge.apply_hcn_hold();
                        } else {
                            gauge.apply_hcn_drain_at((!display_only).then_some(GaugeDeathPoint {
                                time: event.time,
                                past_notes: session.score.past_notes,
                            }));
                        }
                        let current = gauge.current();
                        update_gauge_increase_timer_state(
                            if display_only {
                                &mut session.opponent.gauge_increase_started_at
                            } else {
                                &mut session.gauge_increase_started_at
                            },
                            previous,
                            current.value,
                            current.definition.max,
                            event.time,
                        );
                    }
                    update_failed_state_from_gauge(session);
                    if session.state == PlayState::Failed {
                        session.scoring_closed_at.get_or_insert(event.time);
                    } else if session.conditional.legacy_polling
                        && !closed_before
                        && session.gauge.current_closes_play_on_zero()
                    {
                        // The poll goes on; its end closes play at this time.
                        session.conditional.legacy_hold_closed_at.get_or_insert(event.time);
                    }
                }
                Effect::Potion(event) => {
                    let display_only = session.display_only_lane_mask[event.lane.index()];
                    if display_only && session.opponent.independent.is_some() {
                        continue;
                    }
                    let gauge = if display_only {
                        session.opponent.gauge.as_mut()
                    } else {
                        Some(&mut session.gauge)
                    };
                    if let Some(gauge) = gauge {
                        let previous = gauge.current().value;
                        gauge.apply_potion(event.recovery);
                        let current = gauge.current();
                        update_gauge_increase_timer_state(
                            if display_only {
                                &mut session.opponent.gauge_increase_started_at
                            } else {
                                &mut session.gauge_increase_started_at
                            },
                            previous,
                            current.value,
                            current.definition.max,
                            event.time,
                        );
                    }
                }
            }
            if session.state == PlayState::Failed {
                failed_at = Some(time);
            }
        }
        if let Some(time) = failed_at {
            outcome.hold_sounds.retain(|gate| gate.time <= time);
            outcome.keysounds.retain(|sound| sound.time <= time);
            outcome.keysound_volumes.clear();
        }
    }
    timed_events.extend(apply_untimed_judge_outcome(session, outcome, display_time));
    timed_events
}

fn apply_untimed_judge_outcome(
    session: &mut GameSession,
    mut outcome: JudgeOutcome,
    display_time: Option<TimeUs>,
) -> Vec<JudgementEvent> {
    if !session.comparison_only && !session.audio_mix.auto_keysound {
        for gate in outcome.hold_sounds {
            let Some(note) = session.chart.note_by_id(gate.note_id) else {
                continue;
            };
            if session.display_only_lane_mask[note.lane.index()] {
                continue;
            }
            let volume = if gate.audible {
                let chart_volume = bmz_chart::volume::chart_channel_volume_factor(
                    bmz_chart::volume::chart_volume_at_time(
                        &session.chart.key_volume_events,
                        gate.time,
                    ),
                );
                (session.audio_mix.master_volume
                    * session.audio_mix.effective_normalization_gain()
                    * session.audio_mix.key_volume
                    * chart_volume)
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };
            if note.sounds().next().is_some() {
                session.pending_keysound_volumes.push((gate.note_id, volume));
            }
            if let Some(start_at) = gate.start_at {
                outcome.keysounds.push(KeySoundEvent {
                    note_id: gate.note_id,
                    time: start_at,
                    trigger: KeySoundTrigger::NoteJudged,
                });
            }
        }
    }
    if session.opponent.independent.is_some() {
        // An independent battle opponent is the sole authority for 2P score
        // and judgement presentation. The primary JudgeEngine still advances
        // the cloned presentation notes, but must not publish synthetic POORs
        // or duplicate replay judgements for those lanes.
        let had_display_only_event =
            outcome.events.iter().any(|event| session.display_only_lane_mask[event.lane.index()]);
        outcome.events.retain(|event| !session.display_only_lane_mask[event.lane.index()]);
        outcome.mine_hits.retain(|hit| !session.display_only_lane_mask[hit.lane.index()]);
        if had_display_only_event {
            outcome.keysound_volumes.clear();
        }
    }
    let has_display_only_event =
        outcome.events.iter().any(|event| session.display_only_lane_mask[event.lane.index()]);
    let mut display_only_combos = Vec::with_capacity(outcome.events.len());
    for event in &mut outcome.events {
        if session.display_only_lane_mask[event.lane.index()] {
            if let Some(score) = &mut session.opponent.score {
                score.apply(event);
            }
            if event.affects_score
                && let Some(gauge) = &mut session.opponent.gauge
            {
                let previous_gauge = gauge.current().value;
                gauge.apply_judge(event.judge, 1.0);
                let current = gauge.current();
                update_gauge_increase_timer_state(
                    &mut session.opponent.gauge_increase_started_at,
                    previous_gauge,
                    current.value,
                    current.definition.max,
                    event.time,
                );
            }
            event.affects_score = false;
            event.advances_score = false;
            display_only_combos
                .push(session.opponent.score.as_ref().map_or(0, |score| score.combo));
        } else {
            display_only_combos.push(0);
        }
    }
    outcome.mine_hits.retain(|hit| {
        if session.display_only_lane_mask[hit.lane.index()] {
            if let Some(gauge) = &mut session.opponent.gauge {
                apply_mine_hit(
                    gauge,
                    session.opponent.score.as_mut(),
                    session.rule_mode,
                    hit.damage,
                    None,
                );
            }
            false
        } else {
            true
        }
    });
    if has_display_only_event {
        // HCN の早離しに伴う音量変更も共有 sound id へ作用するため、表示専用の
        // opponent レーンから発生したものは primary の音声へ反映しない。
        outcome.keysound_volumes.clear();
    }
    outcome.keysounds.retain(|keysound| {
        session
            .judge
            .note_by_id(&session.chart, keysound.note_id)
            .is_none_or(|note| !session.display_only_lane_mask[note.lane.index()])
    });
    let mut events = Vec::new();
    for (event, display_only_combo) in outcome.events.into_iter().zip(display_only_combos) {
        session.score.apply(&event);
        if event.affects_score {
            update_course_combo_state(session, &event);
            let previous_gauge = session.gauge.current().value;
            session.gauge.apply_judge_at(
                event.judge,
                1.0,
                Some(GaugeDeathPoint { time: event.time, past_notes: session.score.past_notes }),
            );
            update_gauge_increase_timer(session, previous_gauge, event.time);
            if let Some(note_id) = event.note_id {
                session.result_judgements.insert(
                    note_id,
                    ResultJudgementDetail {
                        judge: event.judge,
                        side: event.side,
                        delta: event.delta,
                        time: event.time,
                    },
                );
            }
        }
        let combo = if session.display_only_lane_mask[event.lane.index()] {
            display_only_combo
        } else {
            session.display_combo()
        };
        if !session.comparison_only
            && (event.affects_score || session.display_only_lane_mask[event.lane.index()])
        {
            session.recent_display_judgements.push(DisplayJudgementEvent {
                judgement: event.clone(),
                combo,
                display_time: display_time.unwrap_or(event.time),
            });
        }
        if !session.comparison_only {
            push_skin_runtime_event(session, SkinRuntimeEventKind::Judgement(event.clone()));
        }
        events.push(event);
    }
    for hit in outcome.mine_hits {
        // Mine はスコア/コンボに影響を与えず、ゲージのみ削る。譜面指定音は通常の
        // keysound scheduler へ渡し、未指定時の既定SE判定はフレーム終端へ運ぶ。
        let at = GaugeDeathPoint { time: hit.time, past_notes: session.score.past_notes };
        apply_mine_hit(
            &mut session.gauge,
            Some(&mut session.score),
            session.rule_mode,
            hit.damage,
            Some(at),
        );
        if session.comparison_only {
            continue;
        }
        if hit.sound.is_some() {
            session.pending_keysounds.push(KeySoundEvent {
                note_id: hit.note_id,
                time: hit.time,
                trigger: KeySoundTrigger::Mine,
            });
        }
        session.pending_mine_hits.push(hit);
    }
    if !session.comparison_only {
        session.pending_keysounds.extend(outcome.keysounds);
        session.pending_keysound_volumes.extend(outcome.keysound_volumes);
    }
    update_failed_state_from_gauge(session);
    events
}

/// A hit mine: the gauge damage and, under LR2, the POOR / BP count. The
/// primary session, a display-only 2P lane and the G-BATTLE opponent all
/// reflect a mine through this one function.
pub(super) fn apply_mine_hit(
    gauge: &mut GaugeState,
    score: Option<&mut ScoreState>,
    rule_mode: RuleMode,
    damage: f64,
    at: Option<GaugeDeathPoint>,
) {
    gauge.apply_mine_at(damage, at);
    if rule_mode == RuleMode::Lr2
        && let Some(score) = score
    {
        score.record_legacy_mine_hit();
    }
}

pub(super) fn push_skin_runtime_event(session: &mut GameSession, kind: SkinRuntimeEventKind) {
    let sequence = session.next_skin_event_sequence;
    session.next_skin_event_sequence = session
        .next_skin_event_sequence
        .checked_add(1)
        .expect("skin runtime event sequence exhausted");
    session.pending_skin_events.push(SkinRuntimeEvent { sequence, kind });
}

impl GameSession {
    pub fn display_combo(&self) -> u32 {
        if self.course_combo_carry_active {
            self.course_combo_carry.saturating_add(self.score.combo)
        } else {
            self.score.combo
        }
    }

    pub fn display_max_combo(&self) -> u32 {
        self.course_max_combo.max(self.score.max_combo)
    }
}

fn update_course_combo_state(session: &mut GameSession, event: &JudgementEvent) {
    match event.judge {
        Judge::PGreat | Judge::Great | Judge::Good => {
            session.course_max_combo = session.course_max_combo.max(session.display_combo());
        }
        Judge::Bad | Judge::Poor => {
            session.course_combo_carry_active = false;
        }
        Judge::EmptyPoor if session.score.empty_poor_breaks_combo => {
            session.course_combo_carry_active = false;
        }
        Judge::EmptyPoor => {}
    }
}

pub(super) fn update_failed_state_from_gauge(session: &mut GameSession) {
    // An LR2 poll checks the gauge once, after all lanes (`finish_legacy_poll`).
    if session.conditional.legacy_polling {
        return;
    }
    if session.state == PlayState::Playing && session.gauge.current_closes_play_on_zero() {
        session.state = PlayState::Failed;
    }
}

pub(super) fn update_gauge_increase_timer(
    session: &mut GameSession,
    previous_value: f32,
    now: TimeUs,
) {
    let current = session.gauge.current();
    update_gauge_increase_timer_state(
        &mut session.gauge_increase_started_at,
        previous_value,
        current.value,
        current.definition.max,
        now,
    );
}

pub(super) fn update_gauge_increase_timer_state(
    started_at: &mut Option<TimeUs>,
    previous_value: f32,
    current_value: f32,
    max_value: f32,
    now: TimeUs,
) {
    if current_value > previous_value + f32::EPSILON {
        *started_at = (current_value < max_value.max(1.0)).then_some(TimeUs(now.0.max(0)));
    }
}

pub(super) fn update_gauge_max_timer(session: &mut GameSession, now: TimeUs) {
    let current = session.gauge.current();
    update_gauge_max_timer_state(
        &mut session.gauge_increase_started_at,
        &mut session.gauge_max_started_at,
        current.value,
        current.definition.max,
        now,
    );
    if let Some(opponent_gauge) = &session.opponent.gauge {
        let current = opponent_gauge.current();
        update_gauge_max_timer_state(
            &mut session.opponent.gauge_increase_started_at,
            &mut session.opponent.gauge_max_started_at,
            current.value,
            current.definition.max,
            now,
        );
    }
}

pub(super) fn update_gauge_max_timer_state(
    increase_started_at: &mut Option<TimeUs>,
    max_started_at: &mut Option<TimeUs>,
    current_value: f32,
    max_value: f32,
    now: TimeUs,
) {
    let is_max = current_value >= max_value.max(1.0);
    if is_max {
        *increase_started_at = None;
    }
    match (is_max, *max_started_at) {
        (true, None) => *max_started_at = Some(TimeUs(now.0.max(0))),
        (false, Some(_)) => *max_started_at = None,
        _ => {}
    }
}
use super::*;
