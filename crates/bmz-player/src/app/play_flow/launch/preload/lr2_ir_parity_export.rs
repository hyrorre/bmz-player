//! OpenLR2 との比較で使う送信値の書き出し (`scripts/legacy-compare/submission_vs_oracle.py`)。
//!
//! 通常の `cargo test` では走らない。ケースを 1 行 1 JSON で読み、アプリと同じ読み込み
//! (`load_prepared_play_session_for_chart`)、同じ進行 (`advance_session_frame`)、同じ中断と
//! 退出の要求、同じ組み立て (`play_score_submission`) を通して、送信値を 1 行 1 JSON で書く。
//! ここでは判定もスコアも計算し直さない。
//!
//! G-BATTLE の配置の写し (`apply_battle_target_replication`) を呼ぶため、このモジュールは
//! `launch::preload` の子に置く。

use std::io::{BufRead as _, Write as _};

use bmz_core::input::{InputDeviceKind, InputKind};
use bmz_core::judge::Judge;
use bmz_core::lane::Lane;
use bmz_core::replay::ReplayEvent;
use bmz_core::time::TimeUs;
use bmz_gameplay::judge::model::JudgementEvent;
use bmz_gameplay::rule::RuleMode;
use bmz_gameplay::session::{GameSession, PlayState, advance_session_frame};
use serde::Deserialize;
use serde_json::{Value, json};

use super::*;
use crate::config::app_config::AppConfig;
use crate::config::profile_config::{
    BottomShiftableGaugeConfig, ChartReplicationModeConfig, GaugeAutoShiftConfig, GaugeTypeConfig,
    ProfileConfig,
};
use crate::screens::play_finish::{
    FinishResultMode, FinishSessionSnapshot, PlayScoreSubmissionRequest, lr2_play_is_unrecorded,
    lr2_refusal, play_score_submission,
};
use crate::screens::play_session::{
    Lr2PlacementMode, PreparedPlaySession, load_prepared_play_session_for_chart,
};
use crate::screens::play_start::{
    BattleTarget, BattleTargetPlayback, PlayStartOptions, play_session_options_from_start,
};
use crate::select_options::SessionMode;
use crate::storage::library_db::LibraryDatabase;
use crate::storage::replay::ReplayFile;

/// `[ms, OpenLR2 のレーン番号, 1 = 押下 / 0 = 解放]`
type Edge = (i64, usize, u8);

#[derive(Deserialize)]
struct Case {
    id: String,
    chart: std::path::PathBuf,
    /// LR2 の seed。`#RANDOM` と RANDOM / S-RANDOM の配置に使う。
    lr2_seed: u64,
    arrange: String,
    #[serde(default = "normal")]
    arrange_2p: String,
    gauge: GaugeTypeConfig,
    #[serde(default)]
    gas: GaugeAutoShiftConfig,
    #[serde(default)]
    bottom: BottomShiftableGaugeConfig,
    edges: Vec<Edge>,
    /// この ms 以後を判定せずに、プレイヤーがやめる。
    #[serde(default)]
    stop_ms: Option<i64>,
    /// 全ノーツ処理後に START / SELECT で抜ける。
    #[serde(default)]
    exit_ms: Option<i64>,
    #[serde(default)]
    battle: Option<Battle>,
}

#[derive(Deserialize)]
struct Battle {
    /// 相手がプレイしたときの配置。
    arrange: String,
    lr2_seed: u64,
    replication: ChartReplicationModeConfig,
    edges: Vec<Edge>,
}

fn normal() -> String {
    "Normal".to_string()
}

fn lane(index: usize) -> Lane {
    const LANES: [Lane; 18] = [
        Lane::Scratch,
        Lane::Key1,
        Lane::Key2,
        Lane::Key3,
        Lane::Key4,
        Lane::Key5,
        Lane::Key6,
        Lane::Key7,
        Lane::Key8,
        Lane::Key9,
        Lane::Scratch2,
        Lane::Key8,
        Lane::Key9,
        Lane::Key10,
        Lane::Key11,
        Lane::Key12,
        Lane::Key13,
        Lane::Key14,
    ];
    LANES[index]
}

/// `lane` の逆。8 と 9 は 9 鍵の番号なので、DP の `Key8` / `Key9` は 11 と 12 にする。
fn lr2_lane(value: Lane) -> usize {
    (0..8).chain(10..18).find(|&index| lane(index) == value).expect("a lane OpenLR2 has")
}

/// `[ms, OpenLR2 のレーン番号, 判定, ずれ ms]`。比較側が判定を 1 件ずつ突き合わせる。
/// 1 ms 未満の端数は切り捨てず小数で書く (見逃し POOR のずれは端数を持つ)。
fn judge_event(event: &JudgementEvent) -> Value {
    let ms = |us: i64| {
        if us % 1_000 == 0 { json!(us / 1_000) } else { json!(us as f64 / 1_000.0) }
    };
    let judge = match event.judge {
        Judge::PGreat => "pgreat",
        Judge::Great => "great",
        Judge::Good => "good",
        Judge::Bad => "bad",
        Judge::Poor => "poor",
        Judge::EmptyPoor => "empty_poor",
    };
    json!([ms(event.time.0), lr2_lane(event.lane), judge, ms(event.delta.0)])
}

fn replay_events(edges: &[Edge]) -> Vec<ReplayEvent> {
    edges
        .iter()
        .map(|&(ms, index, press)| ReplayEvent {
            applied_after: None,
            lane: lane(index),
            kind: if press != 0 { InputKind::Press } else { InputKind::Release },
            time: TimeUs(ms * 1_000),
            device_kind: InputDeviceKind::default(),
            scratch_direction: None,
        })
        .collect()
}

fn profile() -> ProfileConfig {
    let mut profile = ProfileConfig::new_default("parity", "Parity", 1);
    profile.play.rule_mode = RuleMode::Lr2;
    profile
}

/// 新しいプレイの開始オプション。アプリの開始と同じく、OpenLR2 の配置を使う。
fn start_options(case: &Case, seed: u64, arrange: &str, arrange_2p: &str) -> PlayStartOptions {
    PlayStartOptions {
        gauge: Some(case.gauge),
        gauge_auto_shift: case.gas,
        bottom_shiftable_gauge: case.bottom,
        arrange: ArrangeOption::from_persistent_str(arrange),
        arrange_2p: ArrangeOption::from_persistent_str(arrange_2p),
        bms_random_seed: Some(seed),
        lr2_placement: Lr2PlacementMode::Auto,
        ..Default::default()
    }
}

fn load(
    library: &LibraryDatabase,
    chart_id: i64,
    start: PlayStartOptions,
) -> anyhow::Result<PreparedPlaySession> {
    let options = play_session_options_from_start(&AppConfig::default(), start);
    let loaded = load_prepared_play_session_for_chart(library, chart_id, &profile(), options)?;
    // `#BPM01 0` などで譜面の終わりが事実上無限になる。1 ms ずつ進めても終わらないので、
    // 比較の対象外にする (比較ツールは `excluded` として数える)。
    anyhow::ensure!(loaded.session.chart.end_time.0 <= MAX_CHART_END_US, "chart_over_1_hour");
    Ok(loaded)
}

const MAX_CHART_END_US: i64 = 3_600 * 1_000_000;

struct Played {
    mine_hits: usize,
    /// スコアに数える判定を、処理された順に。
    judge_events: Vec<Value>,
    stop_accepted: bool,
    exit_accepted: bool,
}

/// 入力を記録済みの入力として与え、1 ms ずつ終了状態まで進める。
fn play(case: &Case, session: &mut GameSession, edges: &[Edge]) -> Played {
    session.replay_player = Some(bmz_gameplay::replay::ReplayPlayer {
        events: replay_events(edges),
        ..Default::default()
    });
    let mut audio = bmz_audio::queue::ScheduledSoundQueue::new();
    let mut played = Played {
        mine_hits: 0,
        judge_events: Vec::new(),
        stop_accepted: false,
        exit_accepted: false,
    };
    let end_ms = session.chart.end_time.0 / 1_000 + 15_000;
    let mut advance = |session: &mut GameSession, ms: i64, played: &mut Played| {
        session.audio_clock.pause_at(TimeUs(ms * 1_000));
        let frame = advance_session_frame(session, &mut audio);
        played.mine_hits += frame.mine_hits.len();
        let scored = frame.judgements.iter().filter(|event| event.affects_score);
        played.judge_events.extend(scored.map(judge_event));
    };
    let mut ms = 0;
    // 記録済みの入力で進めるセッションは、時計が `ms` の更新で `ms - 1` のポーリングまでを
    // 行う (`legacy_last_tick`)。更新を先に行うと、`ms` の要求は実機と同じく `ms - 1` まで
    // 判定した状態に届く。
    while ms <= end_ms {
        advance(session, ms, &mut played);
        if !matches!(session.state, PlayState::Ready | PlayState::Playing) {
            break;
        }
        if case.stop_ms.is_some_and(|stop| ms >= stop) {
            // アプリは全ノーツ処理後の中断を受け付けず、START / SELECT の退出になる。
            played.stop_accepted = session.request_manual_stop();
            if !played.stop_accepted {
                played.exit_accepted =
                    session.judge.is_exhausted(&session.chart) && session.request_finish();
            }
            if played.stop_accepted || played.exit_accepted {
                advance(session, ms, &mut played);
                break;
            }
        }
        if case.exit_ms.is_some_and(|exit| ms >= exit)
            && !played.exit_accepted
            && session.judge.is_exhausted(&session.chart)
            && session.request_finish()
        {
            played.exit_accepted = true;
            advance(session, ms, &mut played);
            break;
        }
        ms += 1;
    }
    played
}

/// 1 プレイを終えて、送信値と突き合わせに使う状態を返す。
fn finish(case: &Case, mut loaded: PreparedPlaySession, edges: &[Edge]) -> Value {
    let played = play(case, &mut loaded.session, edges);
    let session = &loaded.session;
    let applied = &loaded.applied_arrange;
    let snapshot = FinishSessionSnapshot::from_session_with_graphs(
        session,
        loaded.source_ln_profile,
        applied,
        &[],
    );
    let submission = play_score_submission(PlayScoreSubmissionRequest {
        snapshot: &snapshot,
        played_at: 0,
        score_key: loaded.score_key,
        applied_arrange: applied,
        source_ln_profile: loaded.source_ln_profile,
        finish_mode: FinishResultMode::Normal,
        chart_length_ms: Some(loaded.chart_length_ms),
        play_duration_ms: None,
        device_type: InputDeviceKind::Keyboard,
        idempotency_key: "parity".to_string(),
        replay_hash: None,
    });
    let sent = crate::ir::bms_ir::score_as_sent(&submission);
    // 入力はリプレイの仕組みで与えているが、リプレイ再生ではなく新しいプレイとして扱う。
    let mut snapshot = snapshot;
    snapshot.replay_playback = false;
    let recorded = !lr2_play_is_unrecorded(&snapshot, FinishResultMode::Normal);
    let refusal = lr2_refusal(
        &snapshot,
        applied,
        loaded.source_ln_profile,
        loaded.score_key.ln_policy,
        FinishResultMode::Normal,
        false,
    );
    let gauges: Vec<Value> = session
        .gauge
        .gauges
        .iter()
        .map(|gauge| {
            json!({
                "type": gauge.definition.gauge_type.as_str(),
                "value": gauge.value,
                "qualified": gauge.is_qualified(),
            })
        })
        .collect();
    json!({
        "submission": submission,
        "sent_clear": sent.result.clear,
        "state": format!("{:?}", session.state),
        "manually_stopped": session.manually_stopped,
        "stop_accepted": played.stop_accepted,
        "exit_accepted": played.exit_accepted,
        "mine_hits": played.mine_hits,
        "judge_events": played.judge_events,
        "gauges": gauges,
        "total_notes": session.scored_total_notes,
        "lr2_seed": applied.lr2_seed,
        "arrange": applied.arrange.to_persistent_str(),
        "arrange_2p": applied.arrange_2p.to_persistent_str(),
        "s_random_scheme": applied.s_random_scheme.as_str(),
        "pattern": applied.pattern,
        // 保存しないプレイ、BMS-IR に送らない理由、配置が OpenLR2 のものか。
        "recorded": recorded,
        "refusal": refusal,
        "lr2_placement": format!("{:?}", applied.lr2_placement),
        // OpenLR2 がレーンの配列の外を読むプレイ (結果が実行ごとに変わる)。
        "lr2_undefined": session.judge.legacy_read_past_lane_buffer(),
    })
}

/// 相手のプレイを BMZ で再生し、その記録をリプレイの相手にする。
fn opponent_replay(
    case: &Case,
    library: &LibraryDatabase,
    chart_id: i64,
    battle: &Battle,
) -> anyhow::Result<(ReplayFile, SourceKeyMode)> {
    let start = start_options(case, battle.lr2_seed, &battle.arrange, "Normal");
    let loaded = load(library, chart_id, start)?;
    let applied = loaded.applied_arrange.clone();
    let mut replay = ReplayFile::new_with_policy(
        loaded.session.chart.identity.file_sha256,
        loaded.score_key.ln_policy,
        loaded.score_key.double_option,
        0,
        None,
        applied.arrange,
        applied.arrange_2p,
        applied.seed,
        applied.pattern.clone(),
        replay_events(&battle.edges),
    )
    .with_randomization(applied.seed_2p, applied.bms_random_choices, applied.bms_switch_choices)
    .with_s_random_schemes(applied.s_random_scheme, applied.s_random_scheme_2p);
    replay.lr2_seed = applied.lr2_seed;
    replay.rule_mode = Some(RuleMode::Lr2);
    Ok((replay, loaded.session.chart.source_key_mode()))
}

fn run_case(case: &Case) -> anyhow::Result<Value> {
    use crate::storage::import::import_chart_file;
    use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};

    let mut library = LibraryDatabase::open(std::path::Path::new(":memory:"))?;
    run_migrations(library.conn_mut(), LIBRARY_MIGRATIONS)?;
    let chart_id = import_chart_file(&mut library, &case.chart, None, None, 0)?.chart_id;
    let start = start_options(case, case.lr2_seed, &case.arrange, &case.arrange_2p);

    let Some(battle) = &case.battle else {
        return Ok(finish(case, load(&library, chart_id, start)?, &case.edges));
    };
    let (replay, key_mode) = opponent_replay(case, &library, chart_id, battle)?;
    let playback = BattleTargetPlayback::Replay(Box::new(replay));
    let arrangement = playback.arrangement();
    let mut start = start;
    start.session_mode = SessionMode::GBattle;
    start.battle_target = Some(BattleTarget {
        provider: String::new(),
        score_id: String::new(),
        player_id: String::new(),
        player_name: String::new(),
        rank: 1,
        ex_score: 0,
        gauge: None,
        playback,
    });
    apply_battle_target_replication(&mut start, &arrangement, battle.replication, key_mode);
    // 同じ配置を相手なしで遊ぶ。
    let mut solo = start.clone();
    solo.session_mode = SessionMode::Normal;
    solo.battle_target = None;
    let mut output = finish(case, load(&library, chart_id, start)?, &case.edges);
    output["solo"] = finish(case, load(&library, chart_id, solo)?, &case.edges);
    Ok(output)
}

/// `BMZ_PARITY_CASES` のケースを実行して `BMZ_PARITY_OUTPUT` に書く。
#[test]
#[ignore = "comparison tool: set BMZ_PARITY_CASES and BMZ_PARITY_OUTPUT"]
fn export_lr2_ir_parity_submissions() {
    let cases = std::env::var("BMZ_PARITY_CASES").expect("BMZ_PARITY_CASES");
    let output = std::env::var("BMZ_PARITY_OUTPUT").expect("BMZ_PARITY_OUTPUT");
    let input = std::io::BufReader::new(std::fs::File::open(cases).unwrap());
    let mut output = std::io::BufWriter::new(std::fs::File::create(output).unwrap());
    for line in input.lines() {
        let line = line.unwrap();
        if line.trim().is_empty() {
            continue;
        }
        let case: Case = serde_json::from_str(&line).unwrap();
        let mut result = match run_case(&case) {
            Ok(value) => value,
            Err(error) => json!({ "error": format!("{error:#}") }),
        };
        result["id"] = json!(case.id);
        serde_json::to_writer(&mut output, &result).unwrap();
        output.write_all(b"\n").unwrap();
    }
    output.flush().unwrap();
}

/// 比較で OpenLR2 と突き合わせた形 (`fuzz.py --parity hand`) の送信値を固定する。
#[cfg(test)]
mod submission_tests {
    use super::*;

    fn chart(body: &str) -> String {
        format!("#PLAYER 1\n#BPM 120\n#RANK 2\n#TOTAL 200\n#WAV01 a.wav\n{body}\n")
    }

    /// 押下と 50 ms 後の解放。
    fn press(lane: usize, ms: i64) -> [Edge; 2] {
        [(ms, lane, 1), (ms + 50, lane, 0)]
    }

    fn run(body: &str, gauge: &str, presses: &[(usize, i64)], extra: Value) -> Value {
        let data = crate::bootstrap::profile_tests::ProfileTestDir::new();
        std::fs::create_dir_all(&data.paths.data_dir).unwrap();
        let path = data.paths.data_dir.join("parity.bms");
        std::fs::write(&path, chart(body)).unwrap();
        let mut edges: Vec<Edge> = presses.iter().flat_map(|&(lane, ms)| press(lane, ms)).collect();
        edges.sort_by_key(|edge| (edge.0, edge.2));
        let mut case = json!({
            "id": "test", "chart": path, "lr2_seed": 1, "arrange": "Normal",
            "gauge": gauge, "edges": edges,
        });
        for (key, value) in extra.as_object().unwrap() {
            case[key] = value.clone();
        }
        run_case(&serde_json::from_value(case).unwrap()).unwrap()
    }

    /// (clear, rule.gauge, EX, max combo, notes, pass_notes, min_bp, min_cb)
    fn values(output: &Value) -> (String, String, u64, u64, u64, u64, u64, u64) {
        let result = &output["submission"]["result"];
        let number = |key: &str| result[key].as_u64().unwrap();
        (
            output["sent_clear"].as_str().unwrap().to_string(),
            output["submission"]["rule"]["gauge"].as_str().unwrap().to_string(),
            number("ex_score"),
            number("max_combo"),
            number("notes"),
            number("pass_notes"),
            number("min_bp"),
            number("min_cb"),
        )
    }

    fn expected(
        clear: &str,
        gauge: &str,
        numbers: [u64; 6],
    ) -> (String, String, u64, u64, u64, u64, u64, u64) {
        let [ex, combo, notes, pass, bp, cb] = numbers;
        (clear.to_string(), gauge.to_string(), ex, combo, notes, pass, bp, cb)
    }

    fn judges(output: &Value, name: &str) -> (u64, u64) {
        let judges = &output["submission"]["result"]["judges"];
        (judges["fast"][name].as_u64().unwrap(), judges["slow"][name].as_u64().unwrap())
    }

    const TEN: &str = "#00111:01010101010101010101";

    fn ten_presses(late: i64) -> Vec<(usize, i64)> {
        (0..10).map(|note| (1, 2000 + 200 * note + late)).collect()
    }

    #[test]
    fn completed_closed_stopped_and_exited_lr2_plays() {
        let completed = run(TEN, "Normal", &ten_presses(1), json!({}));
        assert_eq!(values(&completed), expected("Max", "Normal", [20, 10, 10, 10, 0, 0]));
        assert_eq!(completed["recorded"], true);
        assert_eq!(completed["refusal"], Value::Null);
        assert_eq!(completed["lr2_placement"], "OpenLr2");

        // Empty POORs alone close HARD: they count in BP, and the notes left are added.
        let presses: Vec<_> = (0..30).map(|i| (1, 3000 + 25 * i)).collect();
        let closed = run("#00211:01\n#00311:01", "Hard", &presses, json!({}));
        assert_eq!(closed["state"], "Failed");
        assert_eq!(values(&closed), expected("Failed", "Hard", [0, 0, 2, 0, 8, 2]));
        assert_eq!(closed["recorded"], false);

        // A mine after the last note takes HARD to 0. The full combo stays, as in OpenLR2.
        let closed_full_combo = run(
            "#00111:01010000\n#00112:01000000\n#002D2:ZZ000000",
            "Hard",
            &[(1, 2000), (1, 2500), (2, 2000), (2, 4000)],
            json!({}),
        );
        assert_eq!(closed_full_combo["state"], "Failed");
        assert_eq!(values(&closed_full_combo), expected("FullCombo", "Hard", [6, 3, 3, 3, 1, 0]));
        assert_eq!(closed_full_combo["refusal"], Value::Null);

        let stopped = run(TEN, "Normal", &[(1, 2001), (1, 2201)], json!({ "stop_ms": 2400 }));
        assert_eq!(stopped["stop_accepted"], true);
        assert_eq!(values(&stopped), expected("Failed", "Normal", [4, 2, 10, 2, 8, 8]));

        let exited =
            run("#00111:01\n#00901:01", "Normal", &[(1, 2001)], json!({ "stop_ms": 4000 }));
        assert_eq!(
            (&exited["stop_accepted"], &exited["exit_accepted"]),
            (&false.into(), &true.into())
        );
        assert_eq!(values(&exited), expected("Max", "Normal", [2, 1, 1, 1, 0, 0]));
    }

    /// A mine hit is an empty POOR and a BP of BMZ, and neither breaks the combo nor counts as a CB.
    #[test]
    fn a_mine_hit_in_an_lr2_submission() {
        let output = run(
            "#00111:01010100\n#001D1:00000001",
            "Normal",
            &[(1, 2001), (1, 2501), (1, 3001), (1, 3501)],
            json!({}),
        );
        assert_eq!(output["mine_hits"], 1);
        assert_eq!(judges(&output, "empty_poor"), (1, 0));
        assert_eq!(values(&output), expected("Max", "Normal", [6, 3, 3, 3, 1, 0]));
    }

    /// Known differences from OpenLR2, fixed as BMZ sends them today.
    #[test]
    fn lr2_submission_values_that_differ_from_openlr2() {
        // A press at 0 ms is FAST in BMZ. OpenLR2 counts it late.
        let on_time = run(TEN, "Normal", &ten_presses(0), json!({}));
        assert_eq!(judges(&on_time, "pgreat"), (2, 8));
    }

    #[test]
    fn the_export_marks_unrecorded_and_refused_plays() {
        let nothing = run(TEN, "Normal", &[], json!({}));
        assert_eq!(nothing["recorded"], false);
        assert!(nothing["refusal"].is_string());

        // S-RANDOM moves the notes off lane 1, so every key is pressed.
        let presses: Vec<_> = (1..=7)
            .flat_map(|lane| ten_presses(1).into_iter().map(move |(_, ms)| (lane, ms)))
            .collect();
        let refused =
            run(TEN, "Normal", &presses, json!({ "arrange": "SRandom", "arrange_2p": "Random" }));
        assert_eq!(refused["recorded"], true);
        assert!(refused["refusal"].is_string());
    }

    /// The exported judgements add up to the submitted ones, and the end of an LN held to its
    /// end carries the offset of its head.
    #[test]
    fn the_judge_events_add_up_and_an_ln_end_has_the_head_offset() {
        for late in [0, 30] {
            let edges =
                json!([[2000 + late, 1, 1], [2000 + late, 2, 1], [2050, 2, 0], [4100, 1, 0]]);
            let output = run("#00151:0101\n#00112:01", "Normal", &[], json!({ "edges": edges }));
            let events = output["judge_events"].as_array().unwrap();
            assert_eq!(events.len(), 2);
            for event in events {
                assert_eq!(event[3], late, "{event}");
            }
            assert_eq!((&events[1][1], &events[1][2]), (&json!(1), &events[0][2]));
            assert!(events[1][0].as_i64().unwrap() > 3_000);
            let total: u64 = ["pgreat", "great", "good", "bad", "poor", "empty_poor"]
                .iter()
                .map(|name| {
                    let (fast, slow) = judges(&output, name);
                    fast + slow
                })
                .sum();
            assert_eq!(total, events.len() as u64);
        }
    }

    /// The opponent of a G-BATTLE changes nothing of the own play that is sent.
    #[test]
    fn the_g_battle_opponent_does_not_change_the_own_submission() {
        for replication in ["RIVALCHART", "RIVALCHART MIRROR", "RIVALOPTION", "NONE"] {
            let output = run(
                TEN,
                "Normal",
                &ten_presses(1),
                json!({ "battle": {
                    "arrange": "Random", "lr2_seed": 7, "replication": replication,
                    "edges": [[2000, 1, 1], [2050, 1, 0]],
                } }),
            );
            let own = &output["submission"]["result"];
            let solo = &output["solo"]["submission"]["result"];
            assert_eq!(own, solo, "{replication}");
            assert_eq!(output["submission"]["rule"], output["solo"]["submission"]["rule"]);
            // A copy that lands where OpenLR2 puts the copied seed is OpenLR2's; a mirrored
            // one is not.
            let marked = if replication == "RIVALCHART MIRROR" { "Unproven" } else { "OpenLr2" };
            assert_eq!(output["lr2_placement"], marked, "{replication}");
        }
    }
}
