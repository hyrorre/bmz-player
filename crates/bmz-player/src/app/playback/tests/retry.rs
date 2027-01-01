use super::*;
use crate::app::{AppOptions, AppUserEvent, EventLoop, LogBuffer};
use crate::bootstrap::profile_tests::ProfileTestDir;
#[cfg(target_os = "windows")]
use winit::platform::windows::EventLoopBuilderExtWindows;
#[cfg(target_os = "linux")]
use winit::platform::x11::EventLoopBuilderExtX11;

#[test]
#[ignore = "requires an isolated Winit event loop; run alone with --ignored"]
fn entering_play_discards_an_unpublished_result_before_loading_completes() {
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let path = data.paths.data_dir.join("retry.bms");
    std::fs::write(&path, "#TITLE Retry\n#BPM 120\n#00111:01\n").unwrap();
    let chart_id =
        crate::storage::import::import_chart_file(&mut boot.library_db, &path, None, None, 0)
            .unwrap()
            .chart_id;
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        None,
        None,
        Arc::default(),
        event_loop.create_proxy(),
        LogBuffer::default(),
        tokio::sync::watch::channel(false).0,
        None,
    )
    .unwrap();
    app.viewer_mode = false;
    app.viewer_waiting = false;

    let (mut events, rx) = channel();
    let allow = prepare(&mut events, RuleMode::Dx);
    events.finish(PlayState::Failed, Some(&result(RuleMode::Dx, PlayState::Failed, false)));
    app.integrations.playback = Some(events);
    app.publish_playback_events();
    assert!(!allow.is_closed());

    // The retry has entered Play, but the new session is still loading.
    app.enter_play_scene(chart_id, Default::default(), app.decide_snapshot_for_chart(chart_id));
    assert!(app.play.pending_play_start.is_some());
    assert!(app.play.active_play.is_none());
    let reply = allow.send(Ok(()));
    app.publish_playback_events();
    assert!(rx.is_empty());
    assert!(reply.is_err());
    assert_eq!(app.integrations.playback.as_ref().unwrap().last_id, PlayId(0));
}
