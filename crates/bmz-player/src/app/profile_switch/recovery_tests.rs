//! A renderer failure during a profile switch: the switch is cancelled once
//! its workers stop, and profile operations and maintenance continue after the
//! renderer is back.

use super::skin_tests::select_upload;
use super::*;
use crate::bootstrap::profile_tests::ProfileTestDir;
use crate::i18n::FluentArgs;
use bmz_render::renderer::{SurfaceFailure, SurfaceFailureKind};
use bmz_render::skin::default_skin_manifest;

#[derive(Clone, Copy, Debug)]
enum FailedStage {
    Preparing,
    WaitingForSkin,
    WaitingForIr,
}

/// A Select scene with the old profile's skin installed, a hidden window for
/// the recovery and an egui layer for the profile manager's feedback.
fn app_on_select(data: &ProfileTestDir, event_loop: &EventLoop<AppUserEvent>) -> Box<WinitApp> {
    let mut boot = data.boot();
    boot.app_config.input.gamepad_enabled = false;
    let (maintenance_tx, _) = tokio::sync::watch::channel(false);
    let mut app = WinitApp::new(
        boot,
        AppOptions { viewer_play: true, ..Default::default() },
        Instant::now(),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
        event_loop.create_proxy(),
        LogBuffer::default(),
        maintenance_tx,
        None,
    )
    .unwrap();
    app.viewer_mode = false;
    app.viewer_waiting = false;
    app.first_frame_startup_completed = true;
    app.skin.default_skin_manifest = Some(default_skin_manifest());
    assert!(app.apply_uploaded_skin(select_upload(0, "old")));
    #[allow(deprecated)]
    let window = event_loop
        .create_window(
            Window::default_attributes()
                .with_visible(false)
                .with_inner_size(PhysicalSize::new(64, 64)),
        )
        .unwrap();
    app.ui.egui = Some(EguiLayer::new(&window, false, vec![], app.jobs.ir_manual.clone()));
    app.window = Some(Arc::new(window));
    app
}

fn injected_failure() -> SurfaceFailure {
    SurfaceFailure { kind: SurfaceFailureKind::DeviceLost, message: "injected".into() }
}

/// An IR worker that keeps running until `finish` is sent, the way a stopped
/// worker finishes saving the score it was sending.
fn ir_worker_finishing_a_send(
    runtime: &tokio::runtime::Runtime,
) -> (IrSyncWorker, tokio::sync::oneshot::Sender<()>) {
    let (stop, _) = tokio::sync::watch::channel(false);
    let (finish, finished) = tokio::sync::oneshot::channel::<()>();
    let task = runtime.spawn(async move {
        let _ = finished.await;
    });
    (IrSyncWorker { stop, lr2_rule: tokio::sync::watch::channel(false).0, task }, finish)
}

fn poll_until_no_profile_change(app: &mut WinitApp) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.jobs.profile_change.is_some() {
        assert!(Instant::now() < deadline, "profile change did not end");
        std::thread::sleep(Duration::from_millis(10));
        app.poll_profile_change();
    }
}

#[test]
#[ignore = "requires an isolated Winit event loop and a hidden window; run alone"]
fn renderer_failure_cancels_a_profile_switch_in_every_stage() {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let event_loop =
        EventLoop::<AppUserEvent>::with_user_event().with_any_thread(true).build().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _runtime = runtime.enter();
    for stage in [FailedStage::Preparing, FailedStage::WaitingForSkin, FailedStage::WaitingForIr] {
        let data = ProfileTestDir::new();
        let mut app = app_on_select(&data, &event_loop);
        // The restarted worker must be one the current profile would run.
        let provider = &mut app.boot.profile_config.ir.providers[0];
        provider.enabled = true;
        provider.base_url = "http://127.0.0.1:1".into();
        assert!(app.profile_change_allowed(), "{stage:?}");
        let create =
            ProfileManagerAction::Create { id: "next".into(), display_name: None, activate: true };
        let prepared = prepare_profile_action(&data.paths, &create).unwrap().unwrap();
        let (action, expected_message) = match stage {
            FailedStage::Preparing => (create.clone(), "profile-manager-created"),
            FailedStage::WaitingForSkin => (ProfileManagerAction::Switch("next".into()), ""),
            FailedStage::WaitingForIr => (
                ProfileManagerAction::Copy {
                    source_id: "default".into(),
                    id: "next".into(),
                    display_name: None,
                    activate: true,
                },
                "profile-manager-copied",
            ),
        };
        let generation = app.skin.skin_pipeline.bump_generation(SkinKind::Select);
        let mut prepared = Some(prepared);
        let mut worker_report = None;
        let mut ir_finish = None;
        let change = match stage {
            FailedStage::Preparing => {
                let (report, receiver) = mpsc::channel();
                worker_report = Some(report);
                ProfileChangeStage::Preparing(receiver)
            }
            FailedStage::WaitingForSkin => {
                app.skin.skin_pipeline.set_pending(SkinKind::Select, true);
                ProfileChangeStage::WaitingForSkin {
                    prepared: Box::new(prepared.take().unwrap()),
                    generation,
                    uploaded: None,
                }
            }
            FailedStage::WaitingForIr => {
                // Reached after the Select skin validated and the worker was told to stop.
                let (worker, finish) = ir_worker_finishing_a_send(&runtime);
                worker.stop();
                app.jobs.ir_sync = Some(worker);
                ir_finish = Some(finish);
                ProfileChangeStage::WaitingForIr {
                    prepared: Box::new(prepared.take().unwrap()),
                    select_skin: Box::new(select_upload(generation, "next")),
                }
            }
        };
        app.jobs.profile_change = Some(PendingProfileChange::new(action.clone(), change));
        if let Some(egui) = app.ui.egui.as_mut() {
            egui.profile_change_started();
        }

        app.begin_renderer_recovery(injected_failure());
        assert!(app.renderer_recovery.pending(), "{stage:?}");
        match stage {
            // The worker may still be writing the new profile's files.
            FailedStage::Preparing => {
                app.poll_profile_change();
                assert!(app.jobs.profile_change.as_ref().is_some_and(|change| change.cancelled));
                assert!(!app.select_maintenance_allowed());
                worker_report.take().unwrap().send(Ok(prepared.take())).unwrap();
                app.poll_profile_change();
            }
            FailedStage::WaitingForSkin => {}
            // The stopped worker finishes saving what it sent before it restarts.
            FailedStage::WaitingForIr => {
                app.poll_profile_change();
                assert!(app.jobs.profile_change.is_some());
                assert!(app.jobs.ir_sync.as_ref().is_some_and(IrSyncWorker::stop_requested));
                ir_finish.take().unwrap().send(()).unwrap();
                poll_until_no_profile_change(&mut app);
                assert!(app.jobs.ir_sync.as_ref().is_some_and(|worker| !worker.stop_requested()));
            }
        }
        assert!(app.jobs.profile_change.is_none(), "{stage:?}");
        assert_eq!(app.boot.profile_config.id, "default", "{stage:?}");
        // A load of the switch's skin finishing late belongs to the failed device.
        assert!(!app.apply_uploaded_skin(select_upload(generation, "late")));
        assert!(app.jobs.profile_change.is_none());

        let locale = app.boot.profile_config.ui.locale();
        let text = Localizer::new(locale);
        let mut args = FluentArgs::new();
        args.set("id", "next");
        let cancelled = text.format("profile-manager-switch-cancelled", &args);
        let mut args = FluentArgs::new();
        args.set("id", "next");
        args.set("source_id", "default");
        args.set("target_id", "next");
        let expected_message = if expected_message.is_empty() {
            String::new()
        } else {
            text.format(expected_message, &args)
        };
        let (busy, message, error) = app.ui.egui.as_ref().unwrap().profile_manager_feedback();
        assert!(!busy, "{stage:?}");
        assert_eq!(message, expected_message, "{stage:?}");
        assert_eq!(error, cancelled, "{stage:?}");

        // No switch starts until the renderer is back.
        assert!(!app.profile_change_allowed());
        app.request_profile_change(ProfileManagerAction::Switch("next".into()));
        assert!(app.jobs.profile_change.is_none());
        assert!(app.renderer_recovery.succeeded().is_some());
        assert!(app.select_maintenance_allowed(), "{stage:?}");
        assert!(app.profile_change_allowed(), "{stage:?}");

        // A switch after recovery completes, stopping and restarting IR as usual.
        let switch = ProfileManagerAction::Switch("next".into());
        let prepared = prepare_profile_action(&data.paths, &switch).unwrap().unwrap();
        let generation = app.skin.skin_pipeline.bump_generation(SkinKind::Select);
        app.skin.skin_pipeline.set_pending(SkinKind::Select, true);
        app.jobs.profile_change = Some(PendingProfileChange::new(
            switch,
            ProfileChangeStage::WaitingForSkin {
                prepared: Box::new(prepared),
                generation,
                uploaded: None,
            },
        ));
        assert!(!app.apply_uploaded_skin(select_upload(generation, "next")));
        app.poll_profile_change();
        poll_until_no_profile_change(&mut app);
        assert_eq!(app.boot.profile_config.id, "next", "{stage:?}");
        assert_eq!(app.renderer.select_skin_document().unwrap().name, "next");
        assert!(app.select_maintenance_allowed(), "{stage:?}");
        app.prepare_for_process_exit(false, "profile switch recovery test");
    }
}
