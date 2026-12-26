fn push_preferred_merge_root(
    roots: &mut Vec<std::path::PathBuf>,
    value: Option<&String>,
) -> Result<()> {
    let value = value
        .filter(|s| !s.trim().is_empty() && !s.starts_with("--"))
        .context("missing --prefer-root path")?;
    let path = std::path::PathBuf::from(value);
    crate::config::app_config::validate_preferred_root(&path)?;
    roots.push(path);
    Ok(())
}

pub fn parse_command<I, S>(args: I) -> Result<Command>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    Ok(parse_cli_command(args)?.command)
}

pub fn parse_cli_command<I, S>(args: I) -> Result<ParsedCommand>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    let (args, profile_id, mut warnings) = extract_global_profile(args)?;
    let (args, mut play, window, print) = super::overrides::extract(args)?;
    let mut command = match args.first().map(|s| s.as_str()) {
        Some("audio-probe") => super::audio_probe::parse(&args[1..]).map(Command::AudioProbe),
        Some("monitors") => {
            if args.len() != 2 || args[1] != "list" {
                bail!("Use: monitors list");
            }
            Ok(Command::Monitors)
        }
        Some("export") => super::export::parse(&args[1..]).map(Command::Export),
        Some("table") => {
            let rest = &args[1..];
            match rest.first().map(|s| s.as_str()) {
                Some("add") => {
                    let url = rest
                        .get(1)
                        .ok_or_else(|| anyhow::anyhow!("table add requires a URL"))?
                        .clone();
                    Ok(Command::Table(TableCommand::Add { url }))
                }
                Some("list") => Ok(Command::Table(TableCommand::List)),
                Some("fetch") => {
                    let url = rest.get(1).cloned();
                    Ok(Command::Table(TableCommand::Fetch { url }))
                }
                Some("import") => parse_table_import_options(&rest[1..])
                    .map(|options| Command::Table(TableCommand::Import(options))),
                Some(sub) => {
                    bail!("unknown table subcommand: {sub}. Use: add, list, fetch, import")
                }
                None => bail!("table requires a subcommand: add, list, fetch, import"),
            }
        }
        Some("songs") => {
            let rest = &args[1..];
            match rest.first().map(|s| s.as_str()) {
                Some("add") => {
                    let flags = &rest[1..];
                    let path = flags
                        .iter()
                        .find(|s| !s.starts_with('-'))
                        .ok_or_else(|| anyhow::anyhow!("songs add requires a PATH"))?
                        .clone();
                    let recursive = !flags.iter().any(|s| s == "--no-recursive");
                    let enabled = !flags.iter().any(|s| s == "--disabled");
                    Ok(Command::Songs(SongsCommand::Add { path, recursive, enabled }))
                }
                Some("list") => Ok(Command::Songs(SongsCommand::List)),
                Some("load") => {
                    let (target, use_everything) = parse_songs_scan_args(&rest[1..])?;
                    Ok(Command::Songs(SongsCommand::Load { target, use_everything }))
                }
                Some("reload") => {
                    let (target, use_everything) = parse_songs_scan_args(&rest[1..])?;
                    Ok(Command::Songs(SongsCommand::Reload { target, use_everything }))
                }
                Some("download-plan") => {
                    let [package, hash, flags @ ..] = &rest[1..] else {
                        bail!("Use: songs download-plan PACKAGE HASH [--org-md5 MD5] [--dry-run]")
                    };
                    let mut flags = flags.iter();
                    let mut parents = Vec::new();
                    let mut prefer_roots = Vec::new();
                    while let Some(flag) = flags.next() {
                        match flag.as_str() {
                            "--dry-run" => {}
                            "--prefer-root" => {
                                push_preferred_merge_root(&mut prefer_roots, flags.next())?
                            }
                            "--org-md5" => {
                                let s = flags.next().context("missing parent MD5")?;
                                parents.push(crate::storage::common::hash_to_hex(
                                    &crate::storage::common::hex_to_hash::<16>(s)?,
                                ));
                            }
                            _ => bail!("unknown download-plan option: {flag}"),
                        }
                    }
                    Ok(Command::Songs(SongsCommand::DownloadPlan {
                        package: package.clone(),
                        hash: hash.clone(),
                        parents,
                        prefer_roots,
                    }))
                }
                Some("duplicates") => {
                    let root = match &rest[1..] {
                        [] => None,
                        [flag, root] if flag == "--root" => Some(root.clone()),
                        _ => bail!("Use: songs duplicates [--root PATH]"),
                    };
                    Ok(Command::Songs(SongsCommand::Duplicates { root }))
                }
                Some("merge") => {
                    let [source, destination, flags @ ..] = &rest[1..] else {
                        bail!(
                            "Use: songs merge SOURCE DEST [--prefer-root PATH] [--dry-run|--apply]"
                        )
                    };
                    let mut flags = flags.iter();
                    let mut apply = None;
                    let mut both_directions = false;
                    let mut prefer_roots = Vec::new();
                    while let Some(flag) = flags.next() {
                        match flag.as_str() {
                            "--both-directions" if !both_directions => both_directions = true,
                            "--dry-run" | "--apply" if apply.is_none() => {
                                apply = Some(flag == "--apply")
                            }
                            "--prefer-root" => {
                                push_preferred_merge_root(&mut prefer_roots, flags.next())?
                            }
                            _ => bail!("unexpected merge option: {flag}"),
                        }
                    }
                    anyhow::ensure!(
                        !(both_directions && apply == Some(true)),
                        "--both-directions requires dry-run"
                    );
                    Ok(Command::Songs(SongsCommand::Merge {
                        both_directions,
                        source: source.clone(),
                        destination: destination.clone(),
                        apply: apply.unwrap_or(false),
                        prefer_roots,
                    }))
                }
                Some("merge-batch") => {
                    let [source, destination, flags @ ..] = &rest[1..] else {
                        bail!(
                            "Use: songs merge-batch SOURCE_ROOT DEST_ROOT [--duplicates-only] [--prefer-root PATH] [--dry-run|--apply]"
                        );
                    };
                    anyhow::ensure!(
                        !source.starts_with("--")
                            && !destination.starts_with("--")
                            && !source.trim().is_empty()
                            && !destination.trim().is_empty(),
                        "expected source and destination folders"
                    );
                    let mut apply = None;
                    let mut duplicates_only = false;
                    let mut prefer_roots = Vec::new();
                    let mut flags = flags.iter();
                    while let Some(flag) = flags.next() {
                        match flag.as_str() {
                            "--dry-run" | "--apply" if apply.is_none() => {
                                apply = Some(flag == "--apply")
                            }
                            "--duplicates-only" if !duplicates_only => duplicates_only = true,
                            "--prefer-root" => {
                                push_preferred_merge_root(&mut prefer_roots, flags.next())?
                            }
                            _ => bail!("unexpected merge-batch option: {flag}"),
                        }
                    }
                    Ok(Command::Songs(SongsCommand::MergeBatch {
                        source: source.clone(),
                        destination: destination.clone(),
                        duplicates_only,
                        apply: apply.unwrap_or(false),
                        prefer_roots,
                    }))
                }
                Some("restore-merge") => {
                    let (args, apply) = match rest.last().map(String::as_str) {
                        Some("--apply") => (&rest[1..rest.len() - 1], true),
                        Some("--dry-run") => (&rest[1..rest.len() - 1], false),
                        _ => (&rest[1..], false),
                    };
                    let [backup] = args else {
                        bail!("Use: songs restore-merge BACKUP [--dry-run|--apply]");
                    };
                    Ok(Command::Songs(SongsCommand::RestoreMerge { backup: backup.clone(), apply }))
                }
                Some("restore-merge-batch") => {
                    let (args, apply) = match rest.last().map(String::as_str) {
                        Some("--apply") => (&rest[1..rest.len() - 1], true),
                        Some("--dry-run") => (&rest[1..rest.len() - 1], false),
                        _ => (&rest[1..], false),
                    };
                    let [record] = args else {
                        bail!("Use: songs restore-merge-batch RECORD [--dry-run|--apply]");
                    };
                    anyhow::ensure!(!record.starts_with("--"), "expected a merge record file");
                    Ok(Command::Songs(SongsCommand::RestoreMergeBatch {
                        record: record.clone(),
                        apply,
                    }))
                }
                Some("encoding") => {
                    let chart = rest.get(1).filter(|_| rest.len() <= 3).ok_or_else(|| {
                        anyhow::anyhow!("Use: songs encoding <CHART|SHA256> [ENCODING|auto]")
                    })?;
                    Ok(Command::Songs(SongsCommand::Encoding {
                        chart: chart.clone(),
                        label: rest.get(2).cloned(),
                    }))
                }
                Some(sub) => {
                    bail!(
                        "unknown songs subcommand: {sub}. Use: add, list, load, reload, encoding, duplicates, merge, merge-batch, restore-merge, restore-merge-batch, download-plan"
                    )
                }
                None => bail!(
                    "songs requires a subcommand: add, list, load, reload, encoding, duplicates, merge, merge-batch, restore-merge, restore-merge-batch, download-plan"
                ),
            }
        }
        Some("course") => {
            let rest = &args[1..];
            match rest.first().map(|s| s.as_str()) {
                Some("import") => {
                    let path = rest
                        .get(1)
                        .ok_or_else(|| anyhow::anyhow!("course import requires a PATH"))?
                        .clone();
                    Ok(Command::Course(CourseCommand::Import { path }))
                }
                Some("list") => Ok(Command::Course(CourseCommand::List)),
                Some("history") => {
                    let id_str = rest
                        .get(1)
                        .ok_or_else(|| anyhow::anyhow!("course history requires a COURSE_ID"))?;
                    let course_id = parse_course_history_id(id_str)?;
                    // Optional `--limit N` flag; default 10.
                    let limit = parse_course_history_limit(&rest[2..])?;
                    Ok(Command::Course(CourseCommand::History { course_id, limit }))
                }
                Some("attempt") => {
                    let id_str = rest
                        .get(1)
                        .ok_or_else(|| anyhow::anyhow!("course attempt requires a SCORE_ID"))?;
                    let score_id = parse_course_attempt_id(id_str)?;
                    if rest.len() > 2 {
                        bail!("unknown flag for course attempt: {}", rest[2]);
                    }
                    Ok(Command::Course(CourseCommand::Attempt { score_id }))
                }
                Some(sub) => {
                    bail!("unknown course subcommand: {sub}. Use: import, list, history, attempt")
                }
                None => bail!("course requires a subcommand: import, list, history, attempt"),
            }
        }
        Some("replay") => {
            let rest = &args[1..];
            match rest.first().map(|s| s.as_str()) {
                Some("import") => {
                    let flags = &rest[1..];
                    let paths =
                        flags.iter().filter(|arg| !arg.starts_with('-')).collect::<Vec<_>>();
                    let path = paths
                        .first()
                        .ok_or_else(|| anyhow::anyhow!("replay import requires a PATH"))?
                        .to_string();
                    if paths.len() > 1 {
                        bail!("replay import accepts only one PATH, got: {}", paths[1]);
                    }
                    use bmz_core::input::InputDeviceKind;
                    let mut device = None;
                    for flag in flags.iter().filter(|arg| arg.starts_with('-')) {
                        let kind = match flag.as_str() {
                            "--overwrite" => continue,
                            "--keyboard" => InputDeviceKind::Keyboard,
                            "--controller" => InputDeviceKind::Controller,
                            "--midi" => InputDeviceKind::Midi,
                            _ => bail!("unknown replay import flag: {flag}"),
                        };
                        if device.replace(kind).is_some_and(|previous| previous != kind) {
                            bail!("--keyboard, --controller and --midi are mutually exclusive");
                        }
                    }
                    Ok(Command::Replay(ReplayCommand::Import {
                        path,
                        overwrite: flags.iter().any(|arg| arg == "--overwrite"),
                        device,
                    }))
                }
                Some(sub) => bail!("unknown replay subcommand: {sub}. Use: import"),
                None => bail!("replay requires a subcommand: import"),
            }
        }
        Some("profile") => parse_profile_command(&args[1..]),
        Some("data") => parse_data_command(&args[1..]),
        Some("ir") => parse_ir_command(&args[1..]),
        _ => {
            let (options, option_warnings) = AppOptions::parse_args_with_warnings(args)?;
            warnings.extend(option_warnings);
            Ok(Command::Run(options))
        }
    }?;
    match &mut command {
        Command::Run(options) => {
            if options.viewer_stop && (!window.is_empty() || !play.is_empty() || print) {
                bail!("viewer stop does not accept playback or window overrides");
            }
            let target = options.boot_play_path.is_some()
                || options.boot_replay_file.is_some()
                || options.boot_play_sample
                || options.boot_course_id.is_some()
                || options.boot_course_replay_id.is_some();
            if !target && !play.is_empty() {
                warnings.push("no chart target: ignoring play overrides".into());
                play = Default::default();
            }
            if (options.boot_replay_slot.is_some()
                || options.boot_replay_file.is_some()
                || options.boot_course_replay_id.is_some())
                && play.affects_replay()
            {
                bail!(
                    "replay does not accept arrangement, seed, gauge, GAS or auto-scratch overrides"
                );
            }
            options.boot_bms_random_seed = play.seed;
            options.play_overrides = play;
            options.window_overrides = window;
            options.print_effective_options = print;
        }
        Command::Export(options) => {
            if !window.is_empty() {
                bail!("video export does not accept window options");
            }
            if options.replay_slot.is_some() && play.affects_replay() {
                bail!(
                    "replay does not accept arrangement, seed, gauge, GAS or auto-scratch overrides"
                );
            }
            options.seed = play.seed.or(options.seed);
            options.play_overrides = play;
            options.print_effective_options = print;
        }
        _ if !play.is_empty() || !window.is_empty() || print => {
            bail!("play/window overrides require a playback or export command")
        }
        _ => {}
    }
    if profile_id.is_some() && !command_uses_profile(&command) {
        warnings.push(format!(
            "{VIEWER_PROFILE_ARG} does not affect this command; ignoring the profile override"
        ));
    }
    Ok(ParsedCommand { command, profile_id, warnings })
}

fn extract_global_profile(args: Vec<String>) -> Result<(Vec<String>, Option<String>, Vec<String>)> {
    let mut remaining = Vec::with_capacity(args.len());
    let mut profile_id = None;
    let mut warnings = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let value = if arg == VIEWER_PROFILE_ARG {
            index += 1;
            Some(
                args.get(index)
                    .ok_or_else(|| anyhow::anyhow!("{VIEWER_PROFILE_ARG} requires a profile id"))?
                    .as_str(),
            )
        } else {
            arg.strip_prefix("--profile=")
        };
        if let Some(value) = value {
            crate::paths::validate_profile_id(value)?;
            if profile_id.is_some() {
                warnings.push(format!(
                    "multiple {VIEWER_PROFILE_ARG} options were specified; using the last profile ({value})"
                ));
            }
            profile_id = Some(value.to_string());
        } else {
            remaining.push(arg.clone());
        }
        index += 1;
    }
    Ok((remaining, profile_id, warnings))
}

fn command_uses_profile(command: &Command) -> bool {
    match command {
        Command::Run(options) => !options.viewer_stop,
        Command::Export(_) => true,
        Command::Course(CourseCommand::History { .. } | CourseCommand::Attempt { .. })
        | Command::Replay(_)
        | Command::Ir(_) => true,
        Command::Monitors
        | Command::AudioProbe(_)
        | Command::Table(_)
        | Command::Songs(_)
        | Command::Course(CourseCommand::Import { .. } | CourseCommand::List)
        | Command::Profile(_)
        | Command::Data(_) => false,
    }
}

fn parse_songs_scan_args(args: &[String]) -> Result<(Option<String>, Option<bool>)> {
    let mut target = None;
    let mut use_everything = None;
    for arg in args {
        match arg.as_str() {
            "--everything" => {
                if use_everything == Some(false) {
                    bail!("--everything conflicts with --no-everything");
                }
                use_everything = Some(true);
            }
            "--no-everything" => {
                if use_everything == Some(true) {
                    bail!("--no-everything conflicts with --everything");
                }
                use_everything = Some(false);
            }
            flag if flag.starts_with('-') => bail!("unknown songs scan flag: {flag}"),
            value if target.is_none() => target = Some(value.to_string()),
            value => bail!("songs scan accepts only one PATH or NAME, got: {value}"),
        }
    }
    Ok((target, use_everything))
}

fn parse_table_import_options(args: &[String]) -> Result<TableImportOptions> {
    let Some(url) = args.first().filter(|arg| !arg.starts_with('-')) else {
        bail!("table import requires a URL");
    };
    let mut options = TableImportOptions {
        url: url.clone(),
        tag1: None,
        tag2: None,
        search: None,
        all: false,
        apply: false,
    };
    let mut apply_mode = None;
    let mut index = 1;
    while index < args.len() {
        let flag = args[index].as_str();
        match flag {
            "--tag1" | "--tag2" | "--search" => {
                let value = args
                    .get(index + 1)
                    .filter(|value| !value.starts_with("--") && !value.trim().is_empty())
                    .with_context(|| format!("{flag} requires a value"))?;
                let slot = match flag {
                    "--tag1" => &mut options.tag1,
                    "--tag2" => &mut options.tag2,
                    _ => &mut options.search,
                };
                anyhow::ensure!(slot.is_none(), "{flag} was specified more than once");
                *slot = Some(value.clone());
                index += 1;
            }
            "--all" if !options.all => options.all = true,
            "--all" => bail!("--all was specified more than once"),
            "--dry-run" | "--apply" if apply_mode.is_none() => {
                apply_mode = Some(flag == "--apply");
            }
            "--dry-run" | "--apply" => bail!("{flag} conflicts with another mode option"),
            _ => bail!("unexpected table import option: {flag}"),
        }
        index += 1;
    }
    options.apply = apply_mode.unwrap_or(false);
    let has_filters = options.tag1.is_some() || options.tag2.is_some() || options.search.is_some();
    anyhow::ensure!(
        !options.apply || has_filters || options.all,
        "table import --apply requires --tag1, --tag2, --search, or --all"
    );
    Ok(options)
}

fn parse_data_command(rest: &[String]) -> Result<Command> {
    match rest.first().map(String::as_str) {
        Some("rebase-paths") => {
            let mut paths = Vec::new();
            let mut apply = None;
            for arg in &rest[1..] {
                match arg.as_str() {
                    "--dry-run" | "--apply" if apply.is_none() => apply = Some(arg == "--apply"),
                    flag if flag.starts_with('-') => {
                        bail!("unexpected data rebase-paths option: {flag}")
                    }
                    path if path.trim().is_empty() => bail!("data rebase-paths got an empty path"),
                    path => paths.push(path.to_string()),
                }
            }
            let mut paths = paths.into_iter();
            let (Some(from), to, None) = (paths.next(), paths.next(), paths.next()) else {
                bail!("Use: data rebase-paths FROM [TO] [--dry-run|--apply]");
            };
            Ok(Command::Data(DataCommand::RebasePaths { from, to, apply: apply.unwrap_or(false) }))
        }
        Some(sub) => bail!("unknown data subcommand: {sub}. Use: rebase-paths"),
        None => bail!("data requires a subcommand: rebase-paths"),
    }
}

fn parse_profile_command(rest: &[String]) -> Result<Command> {
    match rest.first().map(|s| s.as_str()) {
        Some("list") => Ok(Command::Profile(ProfileCommand::List)),
        Some("current") => Ok(Command::Profile(ProfileCommand::Current)),
        Some("use") => {
            let id = rest
                .get(1)
                .filter(|value| !value.starts_with('-'))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("profile use requires a PROFILE_ID"))?;
            if rest.len() > 2 {
                bail!("unknown flag for profile use: {}", rest[2]);
            }
            Ok(Command::Profile(ProfileCommand::Use { id }))
        }
        Some("create") => {
            let id = rest
                .get(1)
                .filter(|value| !value.starts_with('-'))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("profile create requires a PROFILE_ID"))?;
            let (display_name, activate) = parse_profile_name_and_activate_flags(&rest[2..])?;
            Ok(Command::Profile(ProfileCommand::Create { id, display_name, activate }))
        }
        Some("copy") => {
            let source_id = rest
                .get(1)
                .filter(|value| !value.starts_with('-'))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("profile copy requires a SOURCE_PROFILE_ID"))?;
            let target_id = rest
                .get(2)
                .filter(|value| !value.starts_with('-'))
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("profile copy requires a TARGET_PROFILE_ID"))?;
            let (display_name, activate) = parse_profile_name_and_activate_flags(&rest[3..])?;
            Ok(Command::Profile(ProfileCommand::Copy {
                source_id,
                target_id,
                display_name,
                activate,
            }))
        }
        Some(sub) => {
            bail!("unknown profile subcommand: {sub}. Use: list, current, use, create, copy")
        }
        None => bail!("profile requires a subcommand: list, current, use, create, copy"),
    }
}

fn parse_profile_name_and_activate_flags(flags: &[String]) -> Result<(Option<String>, bool)> {
    let mut display_name = None;
    let mut activate = false;
    let mut iter = flags.iter();
    while let Some(flag) = iter.next() {
        match flag.as_str() {
            "--display-name" | "--name" => {
                let value = iter
                    .next()
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("{flag} requires a value"))?;
                if value.trim().is_empty() {
                    bail!("{flag} requires a non-empty value");
                }
                display_name = Some(value);
            }
            "--activate" => activate = true,
            other => bail!("unknown profile flag: {other}"),
        }
    }
    Ok((display_name, activate))
}
use super::help::{parse_course_attempt_id, parse_course_history_id, parse_course_history_limit};
use super::ir::parse_ir_command;
use super::*;
