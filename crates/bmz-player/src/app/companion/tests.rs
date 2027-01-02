use super::*;
use bmz_arena_proto::PlayId;
use futures_util::FutureExt;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};

fn folder_channel() -> (folders::Session, folders::Client, mpsc::UnboundedReceiver<()>) {
    let (wake, calls) = mpsc::unbounded_channel();
    let (session, client) = folders::channel(move || wake.send(()).is_ok());
    (session, client, calls)
}

#[tokio::test]
async fn folders_are_separately_advertised_and_strictly_parsed() {
    let (stream, mut peer) = connection().await;
    let (mut session, client, mut calls) = folder_channel();
    let worker = tokio::spawn(exchange(
        stream,
        "nonce".into(),
        |_| async { panic!("unexpected chart query") },
        None,
        None,
        Some(client),
    ));
    let hello = read_event(&mut peer).await;
    assert_eq!(
        hello["commands"],
        json!(["selected", "lookup", "folder.register", "folder.update", "folder.remove"])
    );
    assert_eq!(
        hello["events"],
        json!([
            "folder.opened",
            "folder.closed",
            "folder.selection_changed",
            "folder.activated",
            "folder.error"
        ])
    );
    let mut register = json!({"cmd":"folder.register","folder":"tool","id":8,"title":"Menu",
        "items":[{"type":"action","item":"a","title":"OK"}]});
    for invalid in [
        json!({"type":"action","item":"a","title":"OK","path":"local"}),
        json!({"type":"action","item":"a","title":"OK","sha256":null}),
        json!({"type":"chart","item":"a","title":null,"sha256":"ab".repeat(32)}),
        json!({"type":"script","item":"a","title":"OK"}),
    ] {
        let mut command = register.clone();
        command["items"][0] = invalid;
        peer.get_mut().write_all(format!("{command}\n").as_bytes()).await.unwrap();
        assert_eq!(
            read_event(&mut peer).await,
            json!({"event":"error","code":"invalid","id":null})
        );
    }
    for (index, cmd, event) in [
        (1, "folder.register", "folder.registered"),
        (2, "folder.update", "folder.updated"),
        (3, "folder.remove", "folder.removed"),
    ] {
        if index == 3 {
            register = json!({"folder":"tool","id":8});
        }
        register["cmd"] = json!(cmd);
        peer.get_mut().write_all(format!("{register}\n").as_bytes()).await.unwrap();
        timeout(IO_TIMEOUT, calls.recv()).await.unwrap().unwrap();
        assert!(session.edit());
        assert_eq!(
            read_event(&mut peer).await,
            json!({"event":event,"id":8,"folder":"tool","revision":index})
        );
    }
    drop(session);
    timeout(IO_TIMEOUT, worker).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn disconnect_revokes_a_folder_edit_before_the_window_can_apply_it() {
    let (stream, mut peer) = connection().await;
    let (mut session, client, mut calls) = folder_channel();
    let worker = tokio::spawn(exchange(
        stream,
        "nonce".into(),
        |_| async { panic!("unexpected chart query") },
        None,
        None,
        Some(client),
    ));
    read_event(&mut peer).await;
    let register = json!({"cmd":"folder.register","folder":"tool","id":1,"title":"Menu",
        "items":[{"type":"action","item":"a","title":"OK"}]});
    peer.get_mut().write_all(format!("{register}\n").as_bytes()).await.unwrap();
    timeout(IO_TIMEOUT, calls.recv()).await.unwrap().unwrap();
    drop(peer);
    timeout(IO_TIMEOUT, worker).await.unwrap().unwrap().unwrap();
    assert!(!session.edit());
}

#[tokio::test]
async fn a_stalled_window_rejects_only_the_expired_edit_and_keeps_the_folder() {
    let (stream, mut peer) = connection().await;
    let (mut session, client, mut calls) = folder_channel();
    let worker = tokio::spawn(exchange(
        stream,
        "nonce".into(),
        |_| async { panic!("unexpected chart query") },
        None,
        None,
        Some(client),
    ));
    read_event(&mut peer).await;
    let mut command = json!({"cmd":"folder.register","folder":"tool","id":1,"title":"Menu",
        "items":[{"type":"action","item":"a","title":"OK"}]});
    peer.get_mut().write_all(format!("{command}\n").as_bytes()).await.unwrap();
    timeout(IO_TIMEOUT, calls.recv()).await.unwrap().unwrap();
    assert!(session.edit());
    assert_eq!(read_event(&mut peer).await["revision"], 1);

    let remove = json!({"cmd":"folder.remove","folder":"tool","id":2});
    command["cmd"] = json!("folder.update");
    command["id"] = json!(3);
    peer.get_mut().write_all(format!("{remove}\n{command}\n").as_bytes()).await.unwrap();
    timeout(IO_TIMEOUT, calls.recv()).await.unwrap().unwrap();
    // Withhold the window until the transport has rejected the removal.
    assert_eq!(
        read_event_with_timeout(&mut peer, FOLDER_EDIT_TIMEOUT + IO_TIMEOUT).await,
        json!({"event":"error","id":2,"code":"busy"})
    );
    assert!(!session.edit());
    timeout(IO_TIMEOUT, calls.recv()).await.unwrap().unwrap();
    assert!(session.edit());
    assert_eq!(
        read_event(&mut peer).await,
        json!({"event":"folder.updated","folder":"tool","id":3,"revision":2})
    );
    drop(peer);
    timeout(IO_TIMEOUT, worker).await.unwrap().unwrap().unwrap();
}

#[test]
fn endpoint_accepts_only_a_nonzero_port_and_a_nonce() {
    let token = "af".repeat(32);
    assert_eq!(endpoint(&format!("1234:{token}")), Some((1234, token.as_str())));
    for port in ["", "0", "+1234", "65536", "localhost:1234", "other-host"] {
        assert!(endpoint(&format!("{port}:{token}")).is_none());
    }
    assert!(endpoint("").is_none());
    assert!(endpoint("1234:abcd").is_none());
    assert!(endpoint(&format!("1234:{}", "zz".repeat(32))).is_none());
}

async fn read_event(peer: &mut BufReader<TcpStream>) -> Value {
    read_event_with_timeout(peer, IO_TIMEOUT).await
}

async fn read_event_with_timeout(peer: &mut BufReader<TcpStream>, wait: Duration) -> Value {
    let mut line = String::new();
    timeout(wait, peer.read_line(&mut line)).await.unwrap().unwrap();
    serde_json::from_str(&line).unwrap()
}

async fn connection() -> (TcpStream, BufReader<TcpStream>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (peer, _) = listener.accept().await.unwrap();
    (stream, BufReader::new(peer))
}

#[tokio::test]
async fn fragmented_requests_and_strict_chart_responses() {
    let (stream, mut peer) = connection().await;
    let worker = tokio::spawn(exchange(
        stream,
        "nonce".into(),
        |query| async move {
            match query {
                Query::Selected => Err(QueryError::Busy),
                Query::Lookup(hash) if hash == [0xab; 32] => Ok(ChartInfo {
                    sha256: "ab".repeat(32),
                    title: "曲名\n第二行".into(),
                    length_ms: 123,
                    has_bms_random: true,
                }),
                Query::Lookup(_) => Err(QueryError::Missing),
                Query::Playback { .. } => unreachable!("only the player can supply a play source"),
            }
        },
        None,
        None,
        None,
    ));
    assert_eq!(
        read_event(&mut peer).await,
        json!({
            "event":"hello","version":1,"token":"nonce","commands":["selected","lookup"]
        })
    );
    peer.get_mut().write_all(b"{\"cmd\":\"sel").await.unwrap();
    peer.get_mut().write_all(b"ected\",\"id\":2}\n").await.unwrap();
    assert_eq!(read_event(&mut peer).await, json!({"event":"error","id":2,"code":"busy"}));
    for (id, hash, code) in [
        (3, "ab".repeat(31), "invalid"),
        (4, "gg".repeat(32), "invalid"),
        (5, "00".repeat(32), "missing"),
    ] {
        let command = json!({"cmd":"lookup","id":id,"sha256":hash});
        peer.get_mut().write_all(format!("{command}\n").as_bytes()).await.unwrap();
        assert_eq!(read_event(&mut peer).await, json!({"event":"error","id":id,"code":code}));
    }
    let command = json!({"cmd":"lookup","id":6,"sha256":"AB".repeat(32)});
    peer.get_mut().write_all(format!("{command}\n").as_bytes()).await.unwrap();
    assert_eq!(
        read_event(&mut peer).await,
        json!({
            "event":"chart","id":6,"sha256":"ab".repeat(32),"title":"曲名\n第二行",
            "length_ms":123,"has_bms_random":true
        })
    );
    drop(peer);
    timeout(IO_TIMEOUT, worker).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn invalid_commands_and_partial_lines_never_reach_the_player() {
    let (stream, mut peer) = connection().await;
    let worker = tokio::spawn(exchange(
        stream,
        "nonce".into(),
        |_| async { panic!("unexpected query") },
        None,
        None,
        None,
    ));
    read_event(&mut peer).await;
    for invalid in [
        r#"{"cmd":"play","id":1}"#,
        r#"{"cmd":"can_start","id":1}"#,
        r#"{"cmd":"select","id":1,"sha256":"0000000000000000000000000000000000000000000000000000000000000000"}"#,
        r#"{"cmd":"play","id":1,"sha256":"0000000000000000000000000000000000000000000000000000000000000000"}"#,
        r#"{"cmd":"release","id":1,"delay_ms":0}"#,
        r#"{"cmd":"cancel","id":1}"#,
        r#"{"cmd":"folder.remove","id":1,"folder":"tool"}"#,
        r#"{"cmd":"selected","id":1,"path":"song.bms"}"#,
        r#"{"cmd":"lookup","id":1,"sha256":"x","extra":true}"#,
        r#"{"cmd":"selected","id":-1}"#,
        r#"{"cmd":"selected","id":1,"id":2}"#,
        r#"{"cmd":"selected","id":18446744073709551616}"#,
        "not json",
    ] {
        peer.get_mut().write_all(format!("{invalid}\n").as_bytes()).await.unwrap();
        assert_eq!(
            read_event(&mut peer).await,
            json!({"event":"error","id":null,"code":"invalid"})
        );
    }
    peer.get_mut().write_all(br#"{"cmd":"selected","id":1}"#).await.unwrap();
    peer.get_mut().shutdown().await.unwrap();
    timeout(IO_TIMEOUT, worker).await.unwrap().unwrap().unwrap();
}

#[test]
fn control_greeting_requires_playback_and_advertises_cancellation_once() {
    assert!(hello("nonce".into(), false, true, false).is_err());
    assert!(hello("nonce".into(), false, true, true).is_err());
    let greeting = hello("nonce".into(), true, true, false).unwrap();
    assert_eq!(
        greeting["commands"],
        json!(["selected", "lookup", "can_start", "select", "play", "release", "cancel"])
    );
    assert_eq!(
        greeting["events"],
        json!(["ready", "started", "progress", "finished", "aborted", "cancelled"])
    );
    let combined = hello("nonce".into(), true, true, true).unwrap();
    let commands = combined["commands"].as_array().unwrap();
    let events = combined["events"].as_array().unwrap();
    assert_eq!(&commands[..7], greeting["commands"].as_array().unwrap());
    assert_eq!(&events[..6], greeting["events"].as_array().unwrap());
    assert_eq!(&commands[7..], &["folder.register", "folder.update", "folder.remove"]);
    assert_eq!(events.len(), 11);
    assert!(events[6..].iter().all(|e| e.as_str().unwrap().starts_with("folder.")));
}

#[tokio::test]
async fn release_and_cancel_do_not_wait_for_or_reset_regular_request_pacing() {
    for first in [
        json!({"cmd":"play","id":7,"sha256":"ab".repeat(32)}),
        json!({"cmd":"lookup","id":7,"sha256":"ab".repeat(32)}),
        json!({"cmd":"folder.remove","id":7,"folder":"tool"}),
    ] {
        let mut pacing = RequestPacing::default();
        let first = first.to_string();
        assert!(pacing.command(first.as_bytes(), true).await.is_some());
        assert!(pacing.regular.is_some());
        // A distant deadline makes a single poll deterministic even on a slow runner.
        let pending = Instant::now() + QUERY_TIMEOUT;
        pacing.regular = Some(pending);
        let release = br#"{"cmd":"release","id":7,"delay_ms":500}"#;
        let cancel = br#"{"cmd":"cancel","id":7}"#;
        assert!(matches!(
            pacing.command(release, true).now_or_never(),
            Some(Some(Command::Release { id: 7, delay_ms: 500 }))
        ));
        assert!(pacing.release.is_some());
        pacing.release = Some(pending);
        assert!(matches!(
            pacing.command(cancel, true).now_or_never(),
            Some(Some(Command::Cancel { id: 7 }))
        ));
        assert!(pacing.cancel.is_some());
        assert_eq!(pacing.regular, Some(pending));
        assert!(pacing.command(first.as_bytes(), true).now_or_never().is_none());
    }
}

#[tokio::test]
async fn changing_attempt_ids_cannot_bypass_release_or_cancel_pacing() {
    let pending = Instant::now() + QUERY_TIMEOUT;
    let mut pacing =
        RequestPacing { release: Some(pending), cancel: Some(pending), ..Default::default() };
    for id in [1, 2] {
        let release = json!({"cmd":"release","id":id,"delay_ms":MAX_DELAY_MS}).to_string();
        let cancel = json!({"cmd":"cancel","id":id}).to_string();
        for command in [release, cancel] {
            assert!(pacing.command(command.as_bytes(), true).now_or_never().is_none());
        }
    }
    assert!(pacing.regular.is_none());
}

#[tokio::test]
async fn disabled_or_invalid_control_commands_still_wait_with_ordinary_requests() {
    let mut pacing =
        RequestPacing { regular: Some(Instant::now() + QUERY_TIMEOUT), ..Default::default() };
    for (line, control) in [
        (r#"{"cmd":"release","id":7,"delay_ms":0}"#, false),
        (r#"{"cmd":"cancel","id":7}"#, false),
        (r#"{"cmd":"release","id":7,"delay_ms":10001}"#, true),
        (r#"{"cmd":"cancel","id":7,"extra":1}"#, true),
        (r#"{"cmd":"can_start","id":1}"#, true),
        (r#"{"cmd":"selected","id":1}"#, true),
    ] {
        assert!(pacing.command(line.as_bytes(), control).now_or_never().is_none());
    }
}

#[test]
fn cancellation_replies_only_disclose_the_request_id_and_reason() {
    assert_eq!(
        control_reply(7, Outcome::Cancelled),
        json!({"event":"cancelled","id":7,"reason":"requested"})
    );
    for (reason, code) in [
        (CancelReason::User, "user"),
        (CancelReason::Settings, "settings"),
        (CancelReason::Unavailable, "unavailable"),
        (CancelReason::LoadFailed, "load_failed"),
        (CancelReason::Timeout, "timeout"),
        (CancelReason::Busy, "busy"),
    ] {
        let event = playback::Event::Cancelled(AttemptId(7), reason);
        assert_eq!(json!(event.into_message()), json!({"event":"cancelled","id":7,"reason":code}));
    }
    assert_eq!(control_reply(7, Outcome::Stale), json!({"event":"error","id":7,"code":"stale"}));
}

#[test]
fn control_never_accepts_paths_modes_or_unbounded_delays() {
    for invalid in [
        json!({"cmd":"play","id":3,"path":"song.bms","sha256":"00".repeat(32)}),
        json!({"cmd":"play","id":3,"sha256":"00".repeat(32),"hold":false}),
        json!({"cmd":"play","id":3,"sha256":"00".repeat(32),"autoplay":true}),
        json!({"cmd":"release","id":3,"delay_ms":-1}),
    ] {
        assert!(serde_json::from_value::<Command>(invalid).is_err());
    }
    for invalid in [
        Command::Select { id: 3, sha256: "00".repeat(31) },
        Command::Play { id: 3, sha256: "0g".repeat(32) },
        Command::Release { id: 3, delay_ms: MAX_DELAY_MS + 1 },
    ] {
        assert!(matches!(control_action(invalid), Err(3)));
    }
    assert!(matches!(
        control_action(Command::Release { id: 3, delay_ms: MAX_DELAY_MS }),
        Ok((3, Action::Release(AttemptId(3), MAX_DELAY_MS)))
    ));
}

#[tokio::test]
async fn control_read_ahead_detects_eof_during_a_stalled_query() {
    let (mut stream, mut peer) = connection().await;
    let (read, _) = stream.split();
    let (tx, mut rx) = mpsc::channel(2);
    let watch = watch_connection(BufReader::new(read), tx);
    let client = async {
        peer.get_mut().write_all(b"first\nqueued\npartial").await.unwrap();
        assert_eq!(rx.recv().await.unwrap(), b"first\n");
        // No more reads from the queue while the application handles 'first'.
        peer.get_mut().shutdown().await.unwrap();
        rx.recv().await.unwrap()
    };
    let (result, queued) =
        timeout(IO_TIMEOUT, async { tokio::join!(watch, client) }).await.unwrap();
    result.unwrap();
    assert_eq!(queued, b"queued\n");
    assert!(rx.recv().await.is_none());
}

#[tokio::test]
async fn control_overflow_closes_the_link_without_blocking() {
    let (mut stream, mut peer) = connection().await;
    let (read, _) = stream.split();
    let (tx, mut rx) = mpsc::channel(1);
    peer.get_mut().write_all(b"a\nb\n").await.unwrap();
    timeout(IO_TIMEOUT, watch_connection(BufReader::new(read), tx)).await.unwrap().unwrap();
    assert_eq!(rx.recv().await.unwrap(), b"a\n");
    assert!(rx.recv().await.is_none());
}

#[tokio::test]
async fn pipelined_requests_are_paced_and_line_limit_includes_lf() {
    let (stream, mut peer) = connection().await;
    let worker = tokio::spawn(exchange(
        stream,
        "nonce".into(),
        |_| async { Err(QueryError::Busy) },
        None,
        None,
        None,
    ));
    read_event(&mut peer).await;
    let mut batch = br#"{"cmd":"selected","id":1}"#.to_vec();
    batch.resize(MAX_LINE as usize - 1, b' ');
    batch.extend_from_slice(b"\n{\"cmd\":\"selected\",\"id\":2}\n");
    let start = Instant::now();
    peer.get_mut().write_all(&batch).await.unwrap();
    for id in [1, 2] {
        assert_eq!(read_event(&mut peer).await, json!({"event":"error","id":id,"code":"busy"}));
    }
    assert!(start.elapsed() >= MIN_INTERVAL);
    // No LF in the allowed bytes. Close without dispatching the JSON prefix.
    batch.truncate(MAX_LINE as usize - 1);
    batch.push(b' ');
    peer.get_mut().write_all(&batch).await.unwrap();
    timeout(IO_TIMEOUT, worker).await.unwrap().unwrap().unwrap();
    assert_eq!(peer.read_u8().await.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
}

#[tokio::test]
async fn playback_does_not_cancel_partial_lines_or_restart_pending_queries() {
    let (stream, mut peer) = connection().await;
    let (events, rx) = mpsc::channel(8);
    let (entered, pending) = oneshot::channel();
    let (release, wait) = oneshot::channel();
    let mut gate = Some((entered, wait));
    let worker = tokio::spawn(exchange(
        stream,
        "nonce".into(),
        move |query| {
            assert!(matches!(query, Query::Selected));
            let (entered, wait) = gate.take().expect("query was restarted");
            async move {
                entered.send(()).unwrap();
                wait.await.unwrap();
                Err(QueryError::Busy)
            }
        },
        Some(rx),
        None,
        None,
    ));
    assert_eq!(
        read_event(&mut peer).await,
        json!({
            "event":"hello","version":1,"token":"nonce","commands":["selected","lookup"],
            "events":["ready","started","progress","finished","aborted"]
        })
    );
    peer.get_mut().write_all(br#"{"cmd":"sel"#).await.unwrap();
    events.send(playback::Event::Started(PlayId(7))).await.unwrap();
    assert_eq!(read_event(&mut peer).await, json!({"event":"started","play_id":7}));
    peer.get_mut().write_all(b"ected\",\"id\":2}\n").await.unwrap();
    timeout(IO_TIMEOUT, pending).await.unwrap().unwrap();
    events.send(playback::Event::Started(PlayId(8))).await.unwrap();
    assert_eq!(read_event(&mut peer).await, json!({"event":"started","play_id":8}));
    release.send(()).unwrap();
    assert_eq!(read_event(&mut peer).await, json!({"event":"error","id":2,"code":"busy"}));
    drop(peer);
    timeout(IO_TIMEOUT, worker).await.unwrap().unwrap().unwrap();
    assert!(events.is_closed());
}

#[tokio::test]
async fn progress_reuses_the_output_buffer_without_leaking_fields_or_previous_bytes() {
    let (stream, mut peer) = connection().await;
    let (events, rx) = mpsc::channel(4);
    let worker = tokio::spawn(exchange(
        stream,
        "nonce".into(),
        |_| async { Err(QueryError::Busy) },
        Some(rx),
        None,
        None,
    ));
    read_event(&mut peer).await;
    for score in [123456, 1] {
        let tick = bmz_arena_proto::Tick {
            play_id: PlayId(1),
            time_us: i64::from(score) * 1_000 + 999,
            ex: score,
            combo: score,
            max_combo: 25,
            past_notes: 20,
            gauge: 75.0,
            keys: u32::MAX,
            gauge_type: Some("private".into()),
        };
        events
            .send(playback::Event::Progress(std::sync::Mutex::new(Some(tick)).into()))
            .await
            .unwrap();
        assert_eq!(
            read_event(&mut peer).await,
            json!({"event":"progress","play_id":1,"time_ms":score,"ex_score":score,"combo":score})
        );
    }
    drop(events);
    timeout(IO_TIMEOUT, worker).await.unwrap().unwrap().unwrap();
    assert_eq!(peer.read_u8().await.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
}

#[tokio::test]
async fn closing_playback_disconnects_even_with_an_unanswered_query() {
    let (stream, mut peer) = connection().await;
    let (events, rx) = mpsc::channel(8);
    let (entered, pending) = oneshot::channel();
    let mut entered = Some(entered);
    let worker = tokio::spawn(exchange(
        stream,
        "nonce".into(),
        move |_| {
            entered.take().unwrap().send(()).unwrap();
            std::future::pending()
        },
        Some(rx),
        None,
        None,
    ));
    read_event(&mut peer).await;
    peer.get_mut().write_all(b"{\"cmd\":\"selected\",\"id\":1}\n").await.unwrap();
    timeout(IO_TIMEOUT, pending).await.unwrap().unwrap();
    drop(events);
    timeout(IO_TIMEOUT, worker).await.unwrap().unwrap().unwrap();
    assert_eq!(peer.read_u8().await.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
}
