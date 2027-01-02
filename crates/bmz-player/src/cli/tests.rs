use super::*;

#[test]
fn local_battle_cli_is_separate_from_ghost_viewer_and_auto_playback() {
    let mode = AppOptions::parse_args(["--local-battle", "chart.bms"]).unwrap();
    assert!(mode.local_battle_on_start && !mode.autoplay_on_start && !mode.battle_on_start);
    for incompatible in ["-a", "-B", "-r1", "-p", "-P"] {
        assert!(AppOptions::parse_args(["--local-battle", incompatible, "chart.bms"]).is_err());
        assert!(AppOptions::parse_args([incompatible, "--local-battle", "chart.bms"]).is_err());
    }
}

#[test]
fn chart_positionals_default_to_standalone_viewer() {
    for path in ["曲 名.BMS", "./譜面/曲 名.BMSON", "C:/BMS/作成 中.BME", "set.zip!/曲 名.PMS"]
    {
        let options = AppOptions::parse_args([path]).unwrap();
        assert_eq!(options.boot_play_path.as_deref(), Some(path));
        assert!(options.viewer_play && options.autoplay_on_start && options.skip_decide);
        assert!(!options.viewer_resident);
    }
    assert!(!AppOptions::parse_args(std::iter::empty::<&str>()).unwrap().viewer_play);
    assert!(!AppOptions::parse_args(["--boot-play-sample"]).unwrap().viewer_play);
    for flag in ["-a", "-p", "-r1", "-B", "--play", "-s"] {
        assert!(!AppOptions::parse_args([flag, "song.bms"]).unwrap().viewer_play, "{flag}");
    }
    let viewer = AppOptions::parse_args(["-P", "song.bms"]).unwrap();
    assert!(viewer.viewer_play && viewer.viewer_resident);
    assert!(AppOptions::parse_args(["-S"]).unwrap().viewer_stop);
    assert!(!AppOptions::parse_args(["-s", "song.bms"]).unwrap().viewer_stop);
    assert!(AppOptions::parse_args(["--play"]).is_err());
    assert!(AppOptions::parse_args(["--play", "song.bmzreplay"]).is_err());
    assert!(!AppOptions::parse_args(["--boot-course", "1", "song.bms"]).unwrap().viewer_play);
}

#[test]
fn explicit_normal_play_uses_existing_mode_override_order() {
    for other in ["-P", "-a", "-p", "-r1"] {
        let normal = parse_cli_command([other, "--play", "song.bms"]).unwrap();
        let Command::Run(normal_options) = normal.command else { panic!("expected Run") };
        assert!(!normal_options.viewer_play);
        assert!(!normal_options.autoplay_on_start);
        assert!(!normal_options.boot_practice);
        assert!(normal_options.boot_replay_slot.is_none());
        assert_eq!(normal.warnings.len(), 1);

        let overridden = parse_cli_command(["--play", other, "song.bms"]).unwrap();
        let Command::Run(overridden_options) = overridden.command else { panic!("expected Run") };
        assert_eq!(overridden_options, AppOptions::parse_args([other, "song.bms"]).unwrap());
        assert_eq!(overridden.warnings.len(), 1);
    }
    let normal_battle = parse_cli_command(["--play", "-B", "song.bms"]).unwrap();
    let Command::Run(options) = normal_battle.command else { panic!("expected Run") };
    assert!(options.battle_on_start && !options.viewer_play);
    assert!(normal_battle.warnings.is_empty());
}

#[test]
fn replay_positionals_route_to_file_playback() {
    for path in [r"C:\日本語 フォルダ\記録.BMZREPLAY", "play.bmzreplay"] {
        let Command::Run(options) = parse_command([path]).unwrap() else { panic!() };
        assert_eq!(options.boot_replay_file.as_deref(), Some(path));
        assert_eq!(options.boot_play_path, None);
        assert_eq!(options, AppOptions::parse_args(["--boot-replay-file", path]).unwrap());
    }
    for path in ["old.toml", "old.bin", "import.brd", "song.bmzreplay.bms"] {
        assert_eq!(AppOptions::parse_args([path]).unwrap().boot_play_path.as_deref(), Some(path));
    }
}

#[test]
fn replay_file_rejects_conflicting_launch_targets_in_either_order() {
    for arg in [
        "other.bmzreplay",
        "song.bms",
        "--boot-replay-file=old.bin",
        "--boot-course=1",
        "--boot-course-replay=2",
        "--boot-play-sample",
        "--boot-result-sample",
        "-r1",
        "-P",
        "-S",
        "-a",
        "-B",
        "-p",
    ] {
        assert!(parse_command([arg, "play.bmzreplay"]).is_err(), "{arg}");
        assert!(parse_command(["play.bmzreplay", arg]).is_err(), "{arg}");
    }
}

#[test]
fn song_routing_cli_validates_preferred_root_and_apply_flags() {
    use std::path::PathBuf;

    let root = std::env::temp_dir().join("merge-base");
    let other = root.with_file_name("other-base");
    let base = root.to_str().unwrap();
    let merge = parse_command(["songs", "merge", "a", "b", "--apply", "--prefer-root", base]);
    assert!(matches!(
        merge.unwrap(), Command::Songs(SongsCommand::Merge { apply: true, prefer_roots, .. })
            if prefer_roots == [PathBuf::from(base)]
    ));
    let download = parse_command(["songs", "download-plan", "a", "hash", "--prefer-root", base]);
    assert!(matches!(
        download.unwrap(), Command::Songs(SongsCommand::DownloadPlan { prefer_roots, .. })
            if prefer_roots == [PathBuf::from(base)]
    ));
    let both = parse_command([
        "songs",
        "merge",
        "a",
        "b",
        "--both-directions",
        "--prefer-root",
        base,
        "--prefer-root",
        other.to_str().unwrap(),
    ]);
    assert!(matches!(
        both.unwrap(), Command::Songs(SongsCommand::Merge { both_directions: true, prefer_roots, .. })
            if prefer_roots == [root.clone(), other.clone()]
    ));
    let batch = parse_command(["songs", "merge-batch", "a", "b", "--prefer-root", base, "--apply"]);
    assert!(matches!(
        batch.unwrap(), Command::Songs(SongsCommand::MergeBatch { apply: true, prefer_roots, .. })
            if prefer_roots == [root]
    ));
    assert!(
        parse_command(["songs", "merge-batch", "a", "b", "--prefer-root", "relative"]).is_err()
    );
    assert!(parse_command(["songs", "merge-batch", "a", "b", "--prefer-root"]).is_err());
    assert!(
        parse_command(["songs", "download-plan", "a", "hash", "--prefer-root", "relative"])
            .is_err()
    );
    for flags in [
        &["--prefer-root"][..],
        &["--prefer-root", "--apply"],
        &["--prefer-root", "relative"],
        &["--apply", "--dry-run"],
        &["--both-directions", "--apply"],
    ] {
        assert!(
            parse_command(["songs", "merge", "a", "b"].into_iter().chain(flags.iter().copied()))
                .is_err()
        );
    }
}

#[test]
fn batch_merge_defaults_to_preview_and_includes_verified_appends() {
    let args = ["songs", "merge-batch", "http", "INSANE"];
    assert!(matches!(
        parse_command(args).unwrap(),
        Command::Songs(SongsCommand::MergeBatch { apply: false, duplicates_only: false, .. })
    ));
    assert!(matches!(
        parse_command(args.into_iter().chain(["--apply", "--duplicates-only"])).unwrap(),
        Command::Songs(SongsCommand::MergeBatch { apply: true, duplicates_only: true, .. })
    ));
    for flags in [&["--apply", "--dry-run"][..], &["--both-directions"], &["--unknown"]] {
        assert!(parse_command(args.into_iter().chain(flags.iter().copied())).is_err());
    }
    assert!(parse_command(["songs", "merge-batch", "http", "--apply"]).is_err());
    assert!(matches!(
        parse_command(["songs", "restore-merge-batch", "batch.json"]).unwrap(),
        Command::Songs(SongsCommand::RestoreMergeBatch { apply: false, .. })
    ));
    assert!(matches!(
        parse_command(["songs", "restore-merge-batch", "batch.json", "--apply"]).unwrap(),
        Command::Songs(SongsCommand::RestoreMergeBatch { apply: true, .. })
    ));
    for args in
        [&["songs", "restore-merge-batch"][..], &["songs", "restore-merge-batch", "--apply"]]
    {
        assert!(parse_command(args.iter().copied()).is_err());
    }
}

#[test]
fn export_ffmpeg_args_keep_quoted_values_and_assign_each_stage() {
    let Command::Export(options) = parse_command([
        "export",
        "video",
        "chart.bms",
        "--ffmpeg-video-args=-preset slow -crf 16",
        "--ffmpeg-audio-args",
        "-b:a 192k",
        r#"--ffmpeg-mux-args=-metadata title="演奏 #1 & $test" -metadata comment=C:\BMS\a -metadata comment= -movflags -faststart"#,
    ])
    .unwrap() else {
        panic!("expected export");
    };
    assert_eq!(options.ffmpeg_video_args, ["-preset", "slow", "-crf", "16"]);
    assert_eq!(options.ffmpeg_audio_args, ["-b:a", "192k"]);
    assert_eq!(
        options.ffmpeg_mux_args,
        [
            "-metadata",
            "title=演奏 #1 & $test",
            "-metadata",
            r"comment=C:\BMS\a",
            "-metadata",
            "comment=",
            "-movflags",
            "-faststart"
        ]
    );
}

#[test]
fn export_ffmpeg_args_reject_malformed_or_unmanaged_options() {
    for (flag, value, message) in [
        ("--ffmpeg-video-args", "-i clip.mp4", "unsupported option -i"),
        ("--ffmpeg-video-args", "-c:v libx265", "unsupported option -c:v"),
        ("--ffmpeg-video-args", "-preset -crf -g 10", "-preset requires a value"),
        ("--ffmpeg-audio-args", "-b:a", "-b:a requires a value"),
        ("--ffmpeg-audio-args", "-preset fast", "unsupported option -preset"),
        ("--ffmpeg-mux-args", "-metadata title", "requires KEY=VALUE"),
        ("--ffmpeg-mux-args", "-metadata title='take", "unclosed quote"),
        ("--ffmpeg-mux-args", "-metadata title=take output.mp4", "unsupported option output.mp4"),
        ("--ffmpeg-mux-args", "-metadata title=Take #2", "unsupported option #2"),
        ("--ffmpeg-mux-args", r#"-metadata """#, "-metadata requires a value"),
        ("--ffmpeg-mux-args", "-metadata title=take -y", "unsupported option -y"),
    ] {
        let error =
            parse_command(["export", "video", "chart.bms", flag, value]).unwrap_err().to_string();
        assert!(error.contains(flag) && error.contains(message), "{error}");
    }
}

#[test]
fn archive_locator_is_preserved_for_all_existing_playback_modes() {
    let locator = "C:/BMS/set.zip!/folder/chart.pms";
    for flag in ["-a", "-P", "-r1", "--practice"] {
        let options = AppOptions::parse_args([flag, locator]).unwrap();
        assert_eq!(options.boot_play_path.as_deref(), Some(locator));
    }
    let invocation = parse_cli_command(["export", "video", locator, "-o", "out.mp4"]).unwrap();
    let Command::Export(options) = invocation.command else { panic!("expected export") };
    assert_eq!(options.chart, std::path::PathBuf::from(locator));
}

#[test]
fn app_options_parse_beatoraja_style_boot_path() {
    let options = AppOptions::parse_args(["-s", "/music/song.bms"]).unwrap();
    assert_eq!(options.boot_play_path.as_deref(), Some("/music/song.bms"));
    assert!(!options.autoplay_on_start);
    assert_eq!(options.boot_replay_slot, None);

    let options = AppOptions::parse_args(["-a", "/music/song.bms"]).unwrap();
    assert!(options.autoplay_on_start);
    assert_eq!(options.boot_play_path.as_deref(), Some("/music/song.bms"));

    let options = AppOptions::parse_args(["-r3", "/music/song.bms"]).unwrap();
    assert_eq!(options.boot_replay_slot, Some(2));
    assert_eq!(options.boot_play_path.as_deref(), Some("/music/song.bms"));

    let options =
        AppOptions::parse_args(["--renderer", "vulkan", "-a", "-r1", "/music/song.bms"]).unwrap();
    assert_eq!(options.renderer, Some(RendererBackend::Vulkan));
    assert!(!options.autoplay_on_start);
    assert_eq!(options.boot_replay_slot, Some(0));
    assert_eq!(options.boot_play_path.as_deref(), Some("/music/song.bms"));
}

#[test]
fn app_options_parse_ubmplay_viewer_arguments() {
    let attached = AppOptions::parse_args(["-P", "-N12", "_temp.bms"]).unwrap();
    assert!(attached.viewer_play);
    assert!(attached.autoplay_on_start);
    assert!(attached.skip_decide);
    assert!(!attached.skip_result);
    assert!(!attached.battle_on_start);
    assert_eq!(attached.start_measure, Some(12));
    assert_eq!(attached.boot_play_path.as_deref(), Some("_temp.bms"));

    let separated = AppOptions::parse_args(["--viewer-play", "-N", "7", "song.bmson"]).unwrap();
    assert_eq!(separated.start_measure, Some(7));
    assert_eq!(separated.boot_play_path.as_deref(), Some("song.bmson"));

    let exit_after_play = AppOptions::parse_args(["-P", "--skip-result", "song.bms"]).unwrap();
    assert!(exit_after_play.skip_result);

    let battle = AppOptions::parse_args(["-P", "-B", "song.bms"]).unwrap();
    assert!(battle.battle_on_start);

    let invocation =
        parse_cli_command(["--viewer-play", "--battle", "--profile=alt", "song.bms"]).unwrap();
    assert_eq!(invocation.profile_id.as_deref(), Some("alt"));
    let Command::Run(equals) = invocation.command else { panic!("expected run command") };
    assert!(equals.battle_on_start);
    assert!(equals.requires_fresh_viewer_process(invocation.profile_id.is_some()));

    let long =
        AppOptions::parse_args(["-P", "--start-measure=3", "--skip-decide", "song.bms"]).unwrap();
    assert_eq!(long.start_measure, Some(3));
    assert!(long.skip_decide);
}

#[test]
fn app_options_parse_viewer_stop_as_standalone_command() {
    let options = AppOptions::parse_args(["-S"]).unwrap();
    assert!(options.viewer_stop);
    assert!(!options.viewer_play);

    assert!(AppOptions::parse_args(["-S", "song.bms"]).is_ok());
    assert!(AppOptions::parse_args(["-P"]).is_err());
    assert!(AppOptions::parse_args(["-Nbad", "song.bms"]).is_err());
    assert!(AppOptions::parse_args(["-B", "song.bms"]).is_ok());
    assert!(parse_cli_command(["--profile", "alt", "song.bms"]).is_ok());
    assert!(parse_cli_command(["-P", "--profile", "../alt", "song.bms"]).is_err());
    assert!(parse_cli_command(["-P", "--profile=", "song.bms"]).is_err());
}

#[test]
fn conflicting_mode_options_use_the_later_option_and_warn() {
    let viewer_then_practice = parse_cli_command(["-P", "-p"]).unwrap();
    let Command::Run(options) = viewer_then_practice.command else {
        panic!("expected run command");
    };
    assert!(!options.viewer_play);
    assert!(options.boot_practice);
    assert!(!viewer_then_practice.warnings.is_empty());

    let practice_then_viewer = parse_cli_command(["-p", "-P", "song.bms"]).unwrap();
    let Command::Run(options) = practice_then_viewer.command else {
        panic!("expected run command");
    };
    assert!(options.viewer_play);
    assert!(options.autoplay_on_start);
    assert!(!options.boot_practice);
    assert!(!practice_then_viewer.warnings.is_empty());

    let autoplay_then_replay = parse_cli_command(["-a", "-r2", "song.bms"]).unwrap();
    let Command::Run(options) = autoplay_then_replay.command else {
        panic!("expected run command");
    };
    assert!(!options.autoplay_on_start);
    assert_eq!(options.boot_replay_slot, Some(1));
    assert!(!autoplay_then_replay.warnings.is_empty());

    let replay_then_autoplay = parse_cli_command(["-r2", "-a", "song.bms"]).unwrap();
    let Command::Run(options) = replay_then_autoplay.command else {
        panic!("expected run command");
    };
    assert!(options.autoplay_on_start);
    assert_eq!(options.boot_replay_slot, None);
    assert!(!replay_then_autoplay.warnings.is_empty());
}

#[test]
fn battle_combines_with_autoplay_and_viewer_but_overrides_practice_or_replay_by_order() {
    let autoplay_battle = parse_cli_command(["-a", "-B", "song.bms"]).unwrap();
    let Command::Run(options) = autoplay_battle.command else {
        panic!("expected run command");
    };
    assert!(options.autoplay_on_start);
    assert!(options.battle_on_start);
    assert!(autoplay_battle.warnings.is_empty());

    let viewer_replay = parse_cli_command(["-P", "-r3", "song.bms"]).unwrap();
    let Command::Run(options) = viewer_replay.command else {
        panic!("expected run command");
    };
    assert!(options.viewer_play);
    assert!(options.autoplay_on_start);
    assert_eq!(options.boot_replay_slot, Some(2));
    assert!(viewer_replay.warnings.is_empty());

    let battle_then_practice = parse_cli_command(["-B", "-p", "song.bms"]).unwrap();
    let Command::Run(options) = battle_then_practice.command else {
        panic!("expected run command");
    };
    assert!(options.boot_practice);
    assert!(!options.battle_on_start);
    assert!(!battle_then_practice.warnings.is_empty());

    let practice_then_battle = parse_cli_command(["-p", "-B", "song.bms"]).unwrap();
    let Command::Run(options) = practice_then_battle.command else {
        panic!("expected run command");
    };
    assert!(!options.boot_practice);
    assert!(options.battle_on_start);
    assert!(!practice_then_battle.warnings.is_empty());
}

#[test]
fn start_measure_is_viewer_only_and_replay_viewer_ignores_it() {
    let normal = parse_cli_command(["--play", "-N12", "song.bms"]).unwrap();
    let Command::Run(options) = normal.command else { panic!("expected run command") };
    assert_eq!(options.start_measure, None);
    assert!(!normal.warnings.is_empty());

    for args in [&["-P", "-N12", "song.bms"][..], &["-N12", "song.bms"][..]] {
        let viewer = parse_cli_command(args).unwrap();
        let Command::Run(options) = viewer.command else { panic!("expected run command") };
        assert_eq!(options.start_measure, Some(12));
        assert!(viewer.warnings.is_empty());
    }

    let replay_viewer = parse_cli_command(["-P", "-r1", "-N12", "song.bms"]).unwrap();
    let Command::Run(options) = replay_viewer.command else { panic!("expected run command") };
    assert_eq!(options.start_measure, None);
    assert!(!replay_viewer.warnings.is_empty());
}

#[test]
fn profile_is_global_order_independent_and_last_value_wins() {
    let before = parse_cli_command(["--profile", "alt", "ir", "status"]).unwrap();
    assert_eq!(before.profile_id.as_deref(), Some("alt"));
    assert!(matches!(before.command, Command::Ir(IrCommand::Status)));
    assert!(before.warnings.is_empty());

    let after = parse_cli_command(["course", "history", "42", "--profile=playtest"]).unwrap();
    assert_eq!(after.profile_id.as_deref(), Some("playtest"));
    assert!(matches!(after.command, Command::Course(CourseCommand::History { .. })));

    let repeated =
        parse_cli_command(["--profile", "alt", "song.bms", "--profile=playtest"]).unwrap();
    assert_eq!(repeated.profile_id.as_deref(), Some("playtest"));
    assert_eq!(repeated.warnings.len(), 1);

    let unused = parse_cli_command(["table", "list", "--profile", "alt"]).unwrap();
    assert_eq!(unused.profile_id.as_deref(), Some("alt"));
    assert_eq!(unused.warnings.len(), 1);
}

#[test]
fn app_options_parse_practice_flags() {
    let options =
        AppOptions::parse_args(["-p", "--practice-start-ms=5000", "/music/song.bms"]).unwrap();
    assert!(options.boot_practice);
    assert_eq!(options.practice_start_ms, Some(5000));
    assert_eq!(options.practice_end_ms, None);
    assert_eq!(options.boot_play_path.as_deref(), Some("/music/song.bms"));

    let options =
        AppOptions::parse_args(["--practice", "--practice-end-ms", "120000", "/music/song.bms"])
            .unwrap();
    assert!(options.boot_practice);
    assert_eq!(options.practice_end_ms, Some(120_000));
}

#[test]
fn app_options_parse_lua_skin_runtime_mode() {
    let separated = AppOptions::parse_args(["--lua-skin-runtime", "compat"]).unwrap();
    assert_eq!(separated.lua_skin_runtime_mode, bmz_skin::LuaSkinRuntimeMode::Compat);

    let equals = AppOptions::parse_args(["--lua-skin-runtime=auto"]).unwrap();
    assert_eq!(equals.lua_skin_runtime_mode, bmz_skin::LuaSkinRuntimeMode::Auto);

    assert!(AppOptions::parse_args(["--lua-skin-runtime=fast"]).is_err());
    assert!(AppOptions::parse_args(["--lua-skin-runtime"]).is_err());
}

#[test]
fn parse_beatoraja_replay_flag_maps_slots() {
    assert_eq!(parse_beatoraja_replay_flag("-r1"), Some(0));
    assert_eq!(parse_beatoraja_replay_flag("-r4"), Some(3));
    assert_eq!(parse_beatoraja_replay_flag("-a"), None);
    assert_eq!(parse_beatoraja_replay_flag("-r5"), None);
}

#[test]
fn app_options_parse_flags() {
    let options = AppOptions::parse_args([
        "--boot-play-sample",
        "--boot-result-sample",
        "--autoplay-on-start",
        "--smoke-exit-after-frames",
        "12",
        "--smoke-exit-after-play-frames",
        "24",
        "--smoke-exit-after-result-frames",
        "120",
        "--smoke-exit-on-result",
    ])
    .unwrap();

    assert!(options.boot_play_sample);
    assert!(options.boot_result_sample);
    assert!(options.autoplay_on_start);
    assert_eq!(options.smoke_exit_after_frames, Some(12));
    assert_eq!(options.smoke_exit_after_play_frames, Some(24));
    assert_eq!(options.smoke_exit_after_result_frames, Some(120));
    assert!(options.smoke_exit_on_result);
}

#[test]
fn app_options_parse_equals_form() {
    let options = AppOptions::parse_args([
        "--smoke-exit-after-frames=3",
        "--smoke-exit-after-play-frames=30",
        "--smoke-exit-after-result-frames=60",
    ])
    .unwrap();

    assert_eq!(options.smoke_exit_after_frames, Some(3));
    assert_eq!(options.smoke_exit_after_play_frames, Some(30));
    assert_eq!(options.smoke_exit_after_result_frames, Some(60));
}

#[test]
fn app_options_parse_smoke_screenshot_defaults_to_three_frames() {
    let options = AppOptions::parse_args(["--smoke-screenshot", "/tmp/bmz.png"]).unwrap();

    assert_eq!(options.smoke_screenshot_path.as_deref(), Some("/tmp/bmz.png"));
    assert_eq!(options.smoke_exit_after_frames, Some(3));
}

#[test]
fn app_options_parse_smoke_screenshot_keeps_explicit_frame_count() {
    let options =
        AppOptions::parse_args(["--smoke-exit-after-frames=8", "--smoke-screenshot=/tmp/bmz.png"])
            .unwrap();

    assert_eq!(options.smoke_screenshot_path.as_deref(), Some("/tmp/bmz.png"));
    assert_eq!(options.smoke_exit_after_frames, Some(8));
}

#[test]
fn app_options_clamps_zero_frame_count_to_one() {
    let options = AppOptions::parse_args([
        "--smoke-exit-after-frames",
        "0",
        "--smoke-exit-after-play-frames",
        "0",
        "--smoke-exit-after-result-frames",
        "0",
    ])
    .unwrap();

    assert_eq!(options.smoke_exit_after_frames, Some(1));
    assert_eq!(options.smoke_exit_after_play_frames, Some(1));
    assert_eq!(options.smoke_exit_after_result_frames, Some(1));
}

#[test]
fn app_options_reject_invalid_arguments() {
    assert!(AppOptions::parse_args(["--unknown"]).is_err());
    assert!(AppOptions::parse_args(["--smoke-exit-after-frames"]).is_err());
    assert!(AppOptions::parse_args(["--smoke-exit-after-frames", "abc"]).is_err());
    assert!(AppOptions::parse_args(["--smoke-exit-after-play-frames"]).is_err());
    assert!(AppOptions::parse_args(["--smoke-exit-after-play-frames", "abc"]).is_err());
    assert!(AppOptions::parse_args(["--smoke-exit-after-result-frames"]).is_err());
    assert!(AppOptions::parse_args(["--smoke-exit-after-result-frames", "abc"]).is_err());
    assert!(AppOptions::parse_args(["--smoke-screenshot"]).is_err());
    assert!(AppOptions::parse_args(["--smoke-screenshot", ""]).is_err());
}

#[test]
fn help_args_are_detected() {
    assert!(args_request_help(["--help"]));
    assert!(args_request_help(["-h"]));
    assert!(args_request_help(["--boot-play-sample", "--help"]));
    assert!(!args_request_help(["--boot-play-sample"]));
    assert!(args_request_help(["--help-dev"]));
    assert_eq!(help_text_for_args(["--help"]), app_help_text());
    assert_eq!(help_text_for_args(["-h", "--help-dev"]), dev_help_text());
}

#[test]
fn help_text_lists_supported_options() {
    let help = app_help_text();

    assert!(help.contains("-a, --autoplay-on-start"));
    assert!(help.contains("-p, --practice"));
    assert!(help.contains("--boot-replay-file <PATH>"));
    assert!(help.contains("-P, --viewer-play"));
    assert!(help.contains("-B, --battle"));
    assert!(help.contains("--local-battle"));
    assert!(help.contains("--profile <ID>"));
    assert!(help.contains("-N<N> | -N <N> | --start-measure <N>"));
    assert!(help.contains("-S, --viewer-stop"));
    assert!(help.contains("--skip-decide"));
    assert!(help.contains("--skip-result"));
    assert!(help.contains("--renderer"));
    assert!(help.contains("--help-dev"));
    assert!(help.contains("--window-mode"));
    assert!(help.contains("monitors list"));
    assert!(help.contains("export video <PATH> [-o <OUTPUT.mp4>]"));
    for flag in ["--codec", "--encoder", "--bitrate", "--metadata"] {
        assert!(help.contains(flag), "export help is missing {flag}");
    }
    assert!(
        help.contains("replay import <PATH> [--overwrite] [--keyboard | --controller | --midi]")
    );
    assert!(help.contains("table add"));
    assert!(help.contains("table list"));
    assert!(help.contains("table fetch"));
    assert!(help.contains("table import"));
    assert!(help.contains("course import"));
    assert!(help.contains("course list"));
    assert!(help.contains("profile create"));
    assert!(help.contains("profile copy"));
    assert!(help.contains("ir upload-local"));
    assert!(help.contains("ir download-scores"));
    assert!(help.contains("upload-local [--dry-run] [--limit N] [--sync] [--all]"));
    assert!(help.contains("ir attest-submitted"));
    assert!(help.contains("ir cleanup-imported [--provider KEY] [--apply]"));
    assert!(help.contains("ir cleanup-duplicate <HISTORY_ID> [--provider KEY] --apply"));
}

#[test]
fn dev_help_text_holds_developer_options_only() {
    let help = app_help_text();
    let dev = dev_help_text();

    for option in [
        "--boot-play-sample",
        "--boot-result-sample",
        "--lua-skin-runtime <auto|compat>",
        "--smoke-exit-after-frames",
        "--smoke-exit-after-play-frames",
        "--smoke-exit-after-result-frames",
        "--smoke-exit-on-result",
        "--smoke-screenshot",
        "audio-probe",
        "--latency-stall-test",
        "--latency-event-loop-probe",
        "--latency-legacy-wayland-present",
        "BMZ_LATENCY_DIAGNOSTICS",
    ] {
        assert!(dev.contains(option), "dev help is missing {option}");
        assert!(!help.contains(option), "regular help still lists {option}");
    }
}

#[test]
fn help_dev_does_not_break_option_parsing() {
    assert!(AppOptions::parse_args(["--help-dev"]).is_ok());
}

#[test]
fn version_args_are_detected_and_reported() {
    assert!(args_request_version(["--version"]));
    assert!(args_request_version(["-v"]));
    assert!(args_request_version(["--boot-play-sample", "-v"]));
    assert!(!args_request_version(["--boot-play-sample"]));
    assert!(!args_request_version(["-V"]));
    assert!(AppOptions::parse_args(["--version"]).is_ok());
    assert!(AppOptions::parse_args(["-v"]).is_ok());

    let version = version_text();
    assert!(version.starts_with(&format!("bmz-player {} (", env!("CARGO_PKG_VERSION"))));
    assert!(version.ends_with(')'));
    assert!(app_help_text().contains("-v, --version"));
}

#[test]
fn parse_command_routes_table_subcommands() {
    assert_eq!(
        parse_command(["table", "add", "https://example.com/"]).unwrap(),
        Command::Table(TableCommand::Add { url: "https://example.com/".to_string() })
    );
    assert_eq!(parse_command(["table", "list"]).unwrap(), Command::Table(TableCommand::List));
    assert_eq!(
        parse_command(["table", "fetch"]).unwrap(),
        Command::Table(TableCommand::Fetch { url: None })
    );
    assert_eq!(
        parse_command(["table", "fetch", "https://example.com/"]).unwrap(),
        Command::Table(TableCommand::Fetch { url: Some("https://example.com/".to_string()) })
    );
    assert_eq!(
        parse_command(["table", "import", "https://example.com/tables.json"]).unwrap(),
        Command::Table(TableCommand::Import(TableImportOptions {
            url: "https://example.com/tables.json".to_string(),
            tag1: None,
            tag2: None,
            search: None,
            all: false,
            apply: false,
        }))
    );
}

#[test]
fn parse_command_parses_table_import_filters_and_modes() {
    assert_eq!(
        parse_command([
            "table",
            "import",
            "https://example.com/tables.json",
            "--tag1",
            "SP",
            "--tag2",
            "General",
            "--search",
            "Stella",
            "--apply",
        ])
        .unwrap(),
        Command::Table(TableCommand::Import(TableImportOptions {
            url: "https://example.com/tables.json".to_string(),
            tag1: Some("SP".to_string()),
            tag2: Some("General".to_string()),
            search: Some("Stella".to_string()),
            all: false,
            apply: true,
        }))
    );
    assert_eq!(
        parse_command(["table", "import", "https://example.com/tables.json", "--all", "--apply",])
            .unwrap(),
        Command::Table(TableCommand::Import(TableImportOptions {
            url: "https://example.com/tables.json".to_string(),
            tag1: None,
            tag2: None,
            search: None,
            all: true,
            apply: true,
        }))
    );
    assert_eq!(
        parse_command(["table", "import", "https://example.com/tables.json", "--dry-run"]).unwrap(),
        Command::Table(TableCommand::Import(TableImportOptions {
            url: "https://example.com/tables.json".to_string(),
            tag1: None,
            tag2: None,
            search: None,
            all: false,
            apply: false,
        }))
    );
}

#[test]
fn parse_command_rejects_invalid_table_import_options() {
    let url = "https://example.com/tables.json";
    assert!(parse_command(["table", "import"]).is_err());
    assert!(parse_command(["table", "import", url, "--tag1"]).is_err());
    assert!(parse_command(["table", "import", url, "--tag1", "--apply"]).is_err());
    assert!(parse_command(["table", "import", url, "--tag1", "SP", "--tag1", "DP"]).is_err());
    assert!(parse_command(["table", "import", url, "--unknown"]).is_err());
    assert!(parse_command(["table", "import", url, "--apply"]).is_err());
    assert!(parse_command(["table", "import", url, "--all", "--all"]).is_err());
    assert!(parse_command(["table", "import", url, "--apply", "--dry-run"]).is_err());
    assert!(parse_command(["table", "import", url, "--all", "--dry-run"]).is_ok());
}

#[test]
fn parse_command_routes_app_flags() {
    assert!(matches!(
        parse_command(["--boot-play-sample"]).unwrap(),
        Command::Run(opts) if opts.boot_play_sample
    ));
    assert!(matches!(
        parse_command(["--boot-result-sample"]).unwrap(),
        Command::Run(opts) if opts.boot_result_sample
    ));
    assert!(matches!(parse_command([] as [&str; 0]).unwrap(), Command::Run(_)));
}

#[test]
fn parse_command_routes_ir_upload_local_flags() {
    assert_eq!(
        parse_command([
            "ir",
            "upload-local",
            "--limit=123",
            "--provider",
            "bmz-official",
            "--all",
            "--resend",
            "--include-course-stages",
            "--include-replay",
        ])
        .unwrap(),
        Command::Ir(IrCommand::UploadLocal {
            provider: Some("bmz-official".to_string()),
            limit: 123,
            dry_run: false,
            sync: true,
            all: true,
            resend: true,
            include_course_stages: true,
            include_replay: true,
        })
    );
}

#[test]
fn parse_command_accepts_rian_login_id() {
    assert_eq!(
        parse_command([
            "ir",
            "login",
            "--provider",
            "rian-ir",
            "--id",
            "player",
            "--password",
            "secret",
        ])
        .unwrap(),
        Command::Ir(IrCommand::Login {
            email: "player".to_string(),
            password: Some("secret".to_string()),
            base_url: None,
            provider: "rian-ir".to_string(),
        })
    );
}

#[test]
fn parse_command_rejects_invalid_ir_upload_local_flags() {
    assert!(parse_command(["ir", "upload-local", "--limit", "0"]).is_err());
    assert!(parse_command(["ir", "upload-local", "--limit", "abc"]).is_err());
    assert!(parse_command(["ir", "upload-local", "--provider"]).is_err());
    assert!(parse_command(["ir", "upload-local", "--all", "--dry-run"]).is_err());
    assert!(parse_command(["ir", "upload-local", "--all", "--no-sync"]).is_err());
    assert!(parse_command(["ir", "upload-local", "--unknown"]).is_err());
}

#[test]
fn parse_command_routes_ir_download_scores_flags() {
    assert_eq!(
        parse_command([
            "ir",
            "download-scores",
            "--dry-run",
            "--limit",
            "25",
            "--provider=bmz-official",
        ])
        .unwrap(),
        Command::Ir(IrCommand::DownloadScores {
            provider: Some("bmz-official".to_string()),
            limit: 25,
            dry_run: true,
        })
    );
}

#[test]
fn parse_command_rejects_invalid_ir_download_scores_flags() {
    assert!(parse_command(["ir", "download-scores", "--limit", "0"]).is_err());
    assert!(parse_command(["ir", "download-scores", "--provider"]).is_err());
    assert!(parse_command(["ir", "download-scores", "--unknown"]).is_err());
}

#[test]
fn parse_command_routes_ir_attest_submitted_flags() {
    assert_eq!(
        parse_command(["ir", "attest-submitted", "--provider=bmz", "--all"]).unwrap(),
        Command::Ir(IrCommand::AttestSubmitted {
            provider: Some("bmz".to_string()),
            sync: true,
            all: true,
        })
    );
    assert!(parse_command(["ir", "attest-submitted", "--all", "--no-sync"]).is_err());
}

#[test]
fn parse_command_routes_ir_cleanup_imported_flags() {
    assert_eq!(
        parse_command(["ir", "cleanup-imported", "--provider=bmz", "--apply"]).unwrap(),
        Command::Ir(IrCommand::CleanupImported { provider: Some("bmz".to_string()), apply: true })
    );
    assert!(parse_command(["ir", "cleanup-imported", "--provider"]).is_err());
    assert!(parse_command(["ir", "cleanup-imported", "--unknown"]).is_err());
}

#[test]
fn parse_command_routes_ir_cleanup_duplicate() {
    assert_eq!(
        parse_command(["ir", "cleanup-duplicate", "42", "--provider=bmz", "--apply"]).unwrap(),
        Command::Ir(IrCommand::CleanupDuplicate {
            history_id: 42,
            provider: Some("bmz".to_string()),
            apply: true,
        })
    );
    assert_eq!(
        parse_command(["ir", "cleanup-duplicate", "7", "--provider", "bmz", "--apply"]).unwrap(),
        Command::Ir(IrCommand::CleanupDuplicate {
            history_id: 7,
            provider: Some("bmz".to_string()),
            apply: true,
        })
    );
}

#[test]
fn parse_command_rejects_invalid_ir_cleanup_duplicate() {
    assert!(parse_command(["ir", "cleanup-duplicate"]).is_err());
    assert!(parse_command(["ir", "cleanup-duplicate", "0", "--apply"]).is_err());
    assert!(parse_command(["ir", "cleanup-duplicate", "-1", "--apply"]).is_err());
    assert!(parse_command(["ir", "cleanup-duplicate", "abc", "--apply"]).is_err());
    assert!(parse_command(["ir", "cleanup-duplicate", "1"]).is_err());
    assert!(parse_command(["ir", "cleanup-duplicate", "1", "--provider"]).is_err());
    assert!(parse_command(["ir", "cleanup-duplicate", "1", "--unknown", "--apply"]).is_err());
    assert!(parse_command(["ir", "cleanup-duplicate", "1", "extra", "--apply"]).is_err());
}

#[test]
fn parse_command_rejects_unknown_table_subcommand() {
    assert!(parse_command(["table", "remove"]).is_err());
    assert!(parse_command(["table"]).is_err());
    assert!(parse_command(["table", "add"]).is_err());
}

#[test]
fn help_describes_everything_scan_overrides() {
    let help = app_help_text();

    assert!(help.contains("songs load [PATH|NAME] [--everything|--no-everything]"));
    assert!(help.contains("songs load --everything"));
}

#[test]
fn parse_command_routes_songs_subcommands() {
    assert_eq!(
        parse_command(["songs", "add", "/bms"]).unwrap(),
        Command::Songs(SongsCommand::Add {
            path: "/bms".to_string(),
            recursive: true,
            enabled: true,
        })
    );
    assert_eq!(
        parse_command(["songs", "add", "/bms", "--no-recursive", "--disabled"]).unwrap(),
        Command::Songs(SongsCommand::Add {
            path: "/bms".to_string(),
            recursive: false,
            enabled: false,
        })
    );
    assert_eq!(parse_command(["songs", "list"]).unwrap(), Command::Songs(SongsCommand::List));
    assert_eq!(
        parse_command(["songs", "load"]).unwrap(),
        Command::Songs(SongsCommand::Load { target: None, use_everything: None })
    );
    assert_eq!(
        parse_command(["songs", "load", "my-folder"]).unwrap(),
        Command::Songs(SongsCommand::Load {
            target: Some("my-folder".to_string()),
            use_everything: None,
        })
    );
    assert_eq!(
        parse_command(["songs", "load", "--everything", "my-folder"]).unwrap(),
        Command::Songs(SongsCommand::Load {
            target: Some("my-folder".to_string()),
            use_everything: Some(true),
        })
    );
    assert_eq!(
        parse_command(["songs", "reload"]).unwrap(),
        Command::Songs(SongsCommand::Reload { target: None, use_everything: None })
    );
    assert_eq!(
        parse_command(["songs", "reload", "/bms", "--no-everything"]).unwrap(),
        Command::Songs(SongsCommand::Reload {
            target: Some("/bms".to_string()),
            use_everything: Some(false),
        })
    );
    assert!(parse_command(["songs", "load", "--unknown"]).is_err());
    assert!(parse_command(["songs", "load", "one", "two"]).is_err());
    assert!(parse_command(["songs", "load", "--everything", "--no-everything"]).is_err());
}

#[test]
fn parse_command_routes_course_subcommands() {
    assert_eq!(
        parse_command(["course", "import", "/course"]).unwrap(),
        Command::Course(CourseCommand::Import { path: "/course".to_string() })
    );
    assert_eq!(parse_command(["course", "list"]).unwrap(), Command::Course(CourseCommand::List));
}

#[test]
fn parse_command_routes_replay_import() {
    assert!(matches!(
        parse_command(["replay", "import", "/player"]).unwrap(),
        Command::Replay(ReplayCommand::Import { device: None, .. })
    ));
    assert!(matches!(
        parse_command(["replay", "import", "/player", "--keyboard"]).unwrap(),
        Command::Replay(ReplayCommand::Import {
            device: Some(bmz_core::input::InputDeviceKind::Keyboard),
            ..
        })
    ));
    assert_eq!(
        parse_command(["replay", "import", "/player", "--overwrite", "--controller"]).unwrap(),
        Command::Replay(ReplayCommand::Import {
            path: "/player".to_string(),
            overwrite: true,
            device: Some(bmz_core::input::InputDeviceKind::Controller),
        })
    );
    assert!(matches!(
        parse_command(["replay", "import", "/player", "--midi"]).unwrap(),
        Command::Replay(ReplayCommand::Import {
            device: Some(bmz_core::input::InputDeviceKind::Midi),
            ..
        })
    ));
    assert!(parse_command(["replay", "import", "/player", "--midi", "--controller"]).is_err());
    assert!(parse_command(["replay", "import", "/player", "--keyboard", "--controller"]).is_err());
    assert!(parse_command(["replay", "import", "/player", "--unknown"]).is_err());
    assert!(parse_command(["replay", "import", "/player", "/other"]).is_err());
}

#[test]
fn parse_command_routes_data_rebase_paths() {
    let rebase = |from: &str, to: Option<&str>, apply: bool| {
        Command::Data(DataCommand::RebasePaths {
            from: from.to_string(),
            to: to.map(str::to_string),
            apply,
        })
    };
    // 既定は確認だけで書き換えない。
    assert_eq!(
        parse_command(["data", "rebase-paths", "/old"]).unwrap(),
        rebase("/old", None, false)
    );
    assert_eq!(
        parse_command(["data", "rebase-paths", "--apply", "/old", "/new"]).unwrap(),
        rebase("/old", Some("/new"), true)
    );
    assert_eq!(
        parse_command(["data", "rebase-paths", "/old", "--dry-run"]).unwrap(),
        rebase("/old", None, false)
    );
    assert!(parse_command(["data", "rebase-paths"]).is_err());
    assert!(parse_command(["data", "rebase-paths", "/a", "/b", "/c"]).is_err());
    assert!(parse_command(["data", "rebase-paths", "/old", "--apply", "--dry-run"]).is_err());
    assert!(parse_command(["data", "rebase-paths", "/old", "--force"]).is_err());
    assert!(parse_command(["data", "rebase-paths", ""]).is_err());
    assert!(parse_command(["data", "move"]).is_err());
    assert!(parse_command(["data"]).is_err());
}

#[test]
fn parse_command_routes_profile_subcommands() {
    assert_eq!(parse_command(["profile", "list"]).unwrap(), Command::Profile(ProfileCommand::List));
    assert_eq!(
        parse_command(["profile", "current"]).unwrap(),
        Command::Profile(ProfileCommand::Current)
    );
    assert_eq!(
        parse_command(["profile", "use", "alt"]).unwrap(),
        Command::Profile(ProfileCommand::Use { id: "alt".to_string() })
    );
    assert_eq!(
        parse_command(["profile", "create", "alt", "--name", "Alt", "--activate"]).unwrap(),
        Command::Profile(ProfileCommand::Create {
            id: "alt".to_string(),
            display_name: Some("Alt".to_string()),
            activate: true,
        })
    );
    assert_eq!(
        parse_command(["profile", "copy", "default", "alt", "--display-name", "Alt Copy",])
            .unwrap(),
        Command::Profile(ProfileCommand::Copy {
            source_id: "default".to_string(),
            target_id: "alt".to_string(),
            display_name: Some("Alt Copy".to_string()),
            activate: false,
        })
    );
}

#[test]
fn parse_command_rejects_invalid_profile_subcommands() {
    assert!(parse_command(["profile"]).is_err());
    assert!(parse_command(["profile", "create"]).is_err());
    assert!(parse_command(["profile", "copy", "default"]).is_err());
    assert!(parse_command(["profile", "use"]).is_err());
    assert!(parse_command(["profile", "delete", "default"]).is_err());
}

#[test]
fn parse_command_rejects_unknown_course_subcommand() {
    assert!(parse_command(["course", "remove"]).is_err());
    assert!(parse_command(["course"]).is_err());
    assert!(parse_command(["course", "import"]).is_err());
}

#[test]
fn parse_command_rejects_unknown_songs_subcommand() {
    assert!(parse_command(["songs", "remove"]).is_err());
    assert!(parse_command(["songs"]).is_err());
    assert!(parse_command(["songs", "add"]).is_err());
}

#[test]
fn help_text_lists_songs_subcommands() {
    let help = app_help_text();
    assert!(help.contains("songs add"));
    assert!(help.contains("songs list"));
    assert!(help.contains("songs load"));
    assert!(help.contains("songs reload"));
}

#[test]
fn app_options_parse_renderer_arg() {
    let options = AppOptions::parse_args(["--renderer", "vulkan"]).unwrap();
    assert_eq!(options.renderer, Some(RendererBackend::Vulkan));

    let options = AppOptions::parse_args(["--renderer=metal"]).unwrap();
    assert_eq!(options.renderer, Some(RendererBackend::Metal));

    assert!(AppOptions::parse_args(["--renderer", "invalid"]).is_err());
}

#[test]
fn app_options_parse_boot_replay_slot_arg() {
    let options = AppOptions::parse_args(["--boot-replay", "2"]).unwrap();
    assert_eq!(options.boot_replay_slot, Some(1));

    let options = AppOptions::parse_args(["--boot-replay", "4"]).unwrap();
    assert_eq!(options.boot_replay_slot, Some(3));
}

#[test]
fn app_options_parse_boot_replay_equals_form() {
    let options = AppOptions::parse_args(["--boot-replay=1"]).unwrap();
    assert_eq!(options.boot_replay_slot, Some(0));
}

#[test]
fn app_options_reject_boot_replay_out_of_range() {
    assert!(AppOptions::parse_args(["--boot-replay", "0"]).is_err());
    assert!(AppOptions::parse_args(["--boot-replay", "5"]).is_err());
    assert!(AppOptions::parse_args(["--boot-replay"]).is_err());
    assert!(AppOptions::parse_args(["--boot-replay", "abc"]).is_err());
}

#[test]
fn help_text_lists_boot_replay() {
    let help = app_help_text();
    assert!(help.contains("--boot-replay"));
}

#[test]
fn app_options_parse_boot_course_replay_id() {
    let options = AppOptions::parse_args(["--boot-course-replay", "42"]).unwrap();
    assert_eq!(options.boot_course_replay_id, Some(42));

    let options = AppOptions::parse_args(["--boot-course-replay=7"]).unwrap();
    assert_eq!(options.boot_course_replay_id, Some(7));
}

#[test]
fn app_options_reject_invalid_boot_course_replay_id() {
    assert!(AppOptions::parse_args(["--boot-course-replay"]).is_err());
    assert!(AppOptions::parse_args(["--boot-course-replay", "0"]).is_err());
    assert!(AppOptions::parse_args(["--boot-course-replay", "-1"]).is_err());
    assert!(AppOptions::parse_args(["--boot-course-replay", "abc"]).is_err());
}

#[test]
fn help_text_lists_boot_course_replay() {
    let help = app_help_text();
    assert!(help.contains("--boot-course-replay"));
}

#[test]
fn app_options_parse_boot_course_id() {
    let options = AppOptions::parse_args(["--boot-course", "42"]).unwrap();
    assert_eq!(options.boot_course_id, Some(42));

    let options = AppOptions::parse_args(["--boot-course=7"]).unwrap();
    assert_eq!(options.boot_course_id, Some(7));
}

#[test]
fn app_options_reject_invalid_boot_course_id() {
    assert!(AppOptions::parse_args(["--boot-course"]).is_err());
    assert!(AppOptions::parse_args(["--boot-course", "0"]).is_err());
    assert!(AppOptions::parse_args(["--boot-course", "-1"]).is_err());
    assert!(AppOptions::parse_args(["--boot-course", "abc"]).is_err());
}

#[test]
fn help_text_lists_boot_course() {
    let help = app_help_text();
    assert!(help.contains("--boot-course "));
}

#[test]
fn parse_command_routes_course_history() {
    assert_eq!(
        parse_command(["course", "history", "42"]).unwrap(),
        Command::Course(CourseCommand::History { course_id: 42, limit: 10 }),
    );
    assert_eq!(
        parse_command(["course", "history", "42", "--limit", "5"]).unwrap(),
        Command::Course(CourseCommand::History { course_id: 42, limit: 5 }),
    );
    assert_eq!(
        parse_command(["course", "history", "42", "--limit=20"]).unwrap(),
        Command::Course(CourseCommand::History { course_id: 42, limit: 20 }),
    );
}

#[test]
fn parse_command_rejects_invalid_course_history() {
    assert!(parse_command(["course", "history"]).is_err());
    assert!(parse_command(["course", "history", "0"]).is_err());
    assert!(parse_command(["course", "history", "-1"]).is_err());
    assert!(parse_command(["course", "history", "abc"]).is_err());
    assert!(parse_command(["course", "history", "1", "--limit"]).is_err());
    assert!(parse_command(["course", "history", "1", "--limit=0"]).is_err());
    assert!(parse_command(["course", "history", "1", "--unknown"]).is_err());
}

#[test]
fn help_text_lists_course_history() {
    let help = app_help_text();
    assert!(help.contains("course history"));
}

#[test]
fn parse_command_routes_course_attempt() {
    assert_eq!(
        parse_command(["course", "attempt", "7"]).unwrap(),
        Command::Course(CourseCommand::Attempt { score_id: 7 }),
    );
}

#[test]
fn parse_command_rejects_invalid_course_attempt() {
    assert!(parse_command(["course", "attempt"]).is_err());
    assert!(parse_command(["course", "attempt", "0"]).is_err());
    assert!(parse_command(["course", "attempt", "-1"]).is_err());
    assert!(parse_command(["course", "attempt", "abc"]).is_err());
    assert!(parse_command(["course", "attempt", "1", "--unknown"]).is_err());
}

#[test]
fn help_text_lists_course_attempt() {
    let help = app_help_text();
    assert!(help.contains("course attempt"));
}
#[test]
fn latency_stall_test_is_explicit_and_defaults_off() {
    assert!(!AppOptions::default().latency_stall_test);
    assert!(AppOptions::parse_args(["--latency-stall-test"]).unwrap().latency_stall_test);
    assert!(dev_help_text().contains("--latency-stall-test"));
}

#[test]
fn simulated_device_loss_is_explicit_and_bounded() {
    assert_eq!(AppOptions::default().simulate_device_loss_secs, None);
    for args in [&["--simulate-device-loss", "5"][..], &["--simulate-device-loss=5"][..]] {
        assert_eq!(AppOptions::parse_args(args).unwrap().simulate_device_loss_secs, Some(5));
    }
    for value in ["0", "3601", "-1", "soon"] {
        assert!(AppOptions::parse_args(["--simulate-device-loss", value]).is_err());
    }
    assert!(AppOptions::parse_args(["--simulate-device-loss"]).is_err());
    assert!(dev_help_text().contains("--simulate-device-loss"));
}

#[test]
fn event_loop_probe_is_explicit_and_does_not_enable_stalls() {
    assert!(!AppOptions::default().latency_event_loop_probe);
    let options = AppOptions::parse_args(["--latency-event-loop-probe"]).unwrap();
    assert!(options.latency_event_loop_probe);
    assert!(!options.latency_stall_test);
    let options =
        AppOptions::parse_args(["--latency-event-loop-probe", "--latency-stall-test"]).unwrap();
    assert!(options.latency_event_loop_probe && options.latency_stall_test);
    assert!(dev_help_text().contains("--latency-event-loop-probe"));
}

#[test]
fn legacy_wayland_presentation_is_only_an_explicit_comparison_override() {
    assert!(!AppOptions::default().latency_legacy_wayland_present);
    let options = AppOptions::parse_args(["--latency-legacy-wayland-present"]).unwrap();
    assert!(options.latency_legacy_wayland_present);
    assert!(!options.latency_stall_test);
    assert!(!options.latency_event_loop_probe);
    assert!(dev_help_text().contains("--latency-legacy-wayland-present"));
}

#[test]
fn only_plain_gui_runs_show_startup_error_dialogs() {
    let dialogs = |args: &[&str]| parse_cli_command(args.iter().copied()).unwrap().command;
    assert!(dialogs(&[]).shows_startup_error_dialogs());
    assert!(dialogs(&["--boot-play-sample"]).shows_startup_error_dialogs());
    for args in [
        &["--boot-play-sample", "--smoke-exit-after-frames", "3"][..],
        &["--smoke-exit-on-result"],
        &["--smoke-screenshot", "capture.png"],
        &["profile", "list"],
        &["songs", "list"],
    ] {
        assert!(!dialogs(args).shows_startup_error_dialogs(), "{args:?}");
    }
}
