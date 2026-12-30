#![cfg(all(target_os = "linux", debug_assertions))]

use bmz_player::config::{
    app_config::{AppConfig, WindowMode},
    profile_config::ProfileConfig,
    save::{save_app_config, save_profile_config},
};
use bmz_updater::linux_tar::{Notice, NoticeKind};
use std::{fs, path::Path, process::Command, time::Duration};

#[test]
#[ignore = "starts the Linux package in a window; requires a display and renderer"]
fn an_update_notice_survives_until_the_first_select_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let exe = root.join("bin/bmz-player");
    fs::create_dir(root.join("bin")).unwrap();
    let player = env!("CARGO_BIN_EXE_bmz-player");
    if fs::hard_link(player, &exe).is_err() {
        fs::copy(player, &exe).unwrap();
    }
    fs::write(root.join("bmz-player"), "#!/bin/sh\nexit 2\n").unwrap();
    fs::write(root.join("build-manifest.json"), "{}").unwrap();
    fs::create_dir(root.join("updater")).unwrap();

    let data = root.join("data");
    let mut config = AppConfig::default();
    for source in &mut config.tables.sources {
        source.enabled = false;
    }
    config.updates.enabled = false;
    config.input.gamepad_enabled = false;
    config.video.mode = WindowMode::Windowed;
    config.video.width = 896;
    config.video.height = 504;
    save_app_config(&data.join("config.toml"), &config).unwrap();
    let mut profile = ProfileConfig::new_default("default", "Recovery", 0);
    profile.audio_mix.master_volume = 0;
    save_profile_config(&data.join("profiles/default/profile.toml"), &profile).unwrap();

    let console = root.join("console.log");
    let run = |args: &[&str]| {
        let log = fs::File::create(&console).unwrap();
        let mut child = Command::new(&exe)
            .current_dir(root)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .env("HOME", root)
            .env("BMZ_RESOURCE_DIR", Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data"))
            .env("BMZ_DATA_DIR", &data)
            .env("BMZ_LOGS_DIR", root.join("logs"))
            .env("BMZ_CACHE_DIR", root.join("cache"))
            .env("BMZ_TEST_UI_BUTTONS", root)
            .args(args)
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                if !status.success() {
                    let output = fs::read_to_string(&console).unwrap();
                    assert!(
                        output.contains("monitor not found: disconnected-monitor"),
                        "unexpected failure with {args:?}: {status}\n{output}"
                    );
                }
                return status;
            }
            if std::time::Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!(
                    "startup timed out with {args:?}\n{}",
                    fs::read_to_string(&console).unwrap()
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };

    let notice = serde_json::to_vec(&Notice {
        kind: NoticeKind::Failed,
        from: bmz_player::update::current_version().to_owned(),
        to: "1.2.3".to_owned(),
        message: "files saved in updater/recovered-job-1".to_owned(),
    })
    .unwrap();
    let button = root.join("failed-close");
    for name in ["notice.json", "notice-fallback.json"] {
        let path = root.join("updater").join(name);
        fs::write(&path, &notice).unwrap();
        assert!(run(&["profile", "list"]).success());
        assert_eq!(fs::read(&path).expect("CLI consumed the notice"), notice);
        assert!(!run(&["--monitor", "disconnected-monitor"]).success());
        assert!(!button.exists());
        assert_eq!(fs::read(&path).expect("window setup consumed the notice"), notice);
        assert!(run(&["--boot-result-sample", "--smoke-exit-after-result-frames", "1"]).success());
        assert!(!button.exists());
        assert_eq!(fs::read(&path).expect("direct Result launch consumed the notice"), notice);
        assert!(run(&["--smoke-exit-after-frames", "1"]).success());
        assert!(!button.exists());
        assert_eq!(fs::read(&path).expect("first frame consumed the notice"), notice);

        assert!(run(&["--smoke-exit-after-frames", "5"]).success());
        assert!(button.is_file());
        assert!(!path.exists());
        fs::remove_file(&button).unwrap();
    }
}
