use super::*;

#[test]
fn backup_progress_moves_during_discovery_then_fills_by_checked_backups() {
    let ctx = egui::Context::default();
    let text = Localizer::new(crate::i18n::AppLocale::Ja);
    let mut state = MergeUi { job: Some(Job::FindBackups), ..Default::default() };
    let frame = |state: &mut MergeUi, time, caption: String| {
        let output = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| {
            state.show_progress(ui, text);
        });
        assert!(
            output.shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Text(t) if t.galley.job.text == caption)
            }),
            "{caption}"
        );
        let color = ctx.global_style().visuals.selection.bg_fill;
        output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == color && r.rect.height() == 6.0 => Some(r.rect),
                _ => None,
            })
            .expect("visible progress fill")
    };
    state.backup_search.folders.store(12, Ordering::Relaxed);
    state.backup_search.files.store(30, Ordering::Relaxed);
    let searching =
        tr!(text, "merge-backups-finding", "folders" => group(12), "files" => group(30));
    let left = frame(&mut state, 0.0, searching.clone());
    let right = frame(&mut state, 1.0, searching);
    assert_eq!(left.width(), right.width());
    assert!(right.left() > left.right());
    state.backup_search.total.set(4).unwrap();
    let measuring = |done| {
        tr!(text, "merge-backups-measuring", "done" => group(done),
        "total" => group(4), "files" => group(30))
    };
    state.backup_search.measured.store(1, Ordering::Relaxed);
    let quarter = frame(&mut state, 2.0, measuring(1));
    state.backup_search.measured.store(3, Ordering::Relaxed);
    let three_quarters = frame(&mut state, 3.0, measuring(3));
    assert_eq!(quarter.left(), three_quarters.left());
    assert_eq!(three_quarters.width(), 3.0 * quarter.width());
}

fn merge_config(roots: &[PathEntry], prefer: &[PathBuf]) -> AppConfig {
    let mut config = AppConfig::default();
    config.songs.roots = roots.to_vec();
    config.downloads.merge_prefer_roots = prefer.to_vec();
    config
}

fn click_merge_button(
    state: &mut MergeUi,
    ctx: &egui::Context,
    paths: &AppPaths,
    roots: &[PathEntry],
    text: Localizer,
    label: &str,
) {
    let mut frame = |events| {
        ctx.run_ui(egui::RawInput { events, ..Default::default() }, |panel| {
            state.show(panel, paths, &merge_config(roots, &[]), true, text)
        })
    };
    // A new modal is laid out invisibly on its first frame.
    let pos = (0..3)
        .find_map(|_| {
            frame(vec![]).shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(s) if s.galley.job.text == label => {
                    Some(s.pos + egui::vec2(2., 2.))
                }
                _ => None,
            })
        })
        .unwrap_or_else(|| panic!("visible label: {label}"));
    for pressed in [true, false] {
        frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
    let start = std::time::Instant::now();
    while state.pending.is_some() {
        let _ = state.poll();
        assert!(start.elapsed() < std::time::Duration::from_secs(30));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(state.error.is_none(), "{:?}", state.error);
}

#[test]
fn bulk_merge_previews_applies_after_confirmation_and_restores_the_whole_batch() {
    let dir = crate::test_dir::canonical_tempdir("bmz-merge-ui-");
    let paths = AppPaths::from_dirs(
        dir.path().into(),
        dir.path().join("data"),
        dir.path().join("cache"),
        dir.path().join("logs"),
    );
    paths.ensure_dirs().unwrap();
    let songs = dir.path().join("songs");
    let http = songs.join("http");
    let insane = songs.join("INSANE");
    for folder in [http.join("a"), http.join("b"), insane.join("base")] {
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("normal.bms"), b"#TITLE Base\n#WAV01 kit.wav\n#00111:01\n")
            .unwrap();
        std::fs::write(folder.join("kit.wav"), b"kit").unwrap();
    }
    let roots = [PathEntry {
        path: display_path(&songs),
        enabled: true,
        recursive: true,
        disable_ir: false,
    }];
    crate::storage::migration::migrate_library_db(&paths.library_db).unwrap();
    let mut db = LibraryDatabase::open(&paths.library_db).unwrap();
    operations::scan_folder(&mut db, &songs).unwrap();
    let ctx = egui::Context::default();
    let text = Localizer::new(crate::i18n::AppLocale::En);
    let mut ui = MergeUi {
        batch_source: display_path(&http),
        batch_destination: display_path(&insane),
        ..Default::default()
    };
    let click = |state: &mut MergeUi, label: &str| {
        click_merge_button(state, &ctx, &paths, &roots, text, label)
    };
    click(&mut ui, &text.text("merge-batch-preview"));
    assert_eq!(ui.batch.as_ref().unwrap().summary().ready, 2);
    // Changing the tie-break folders drops a preview that was not applied.
    let prefer = [insane.clone()];
    let _ = ctx.run_ui(egui::RawInput::default(), |panel| {
        ui.show(panel, &paths, &merge_config(&roots, &prefer), true, text)
    });
    assert!(ui.batch.is_none());
    click(&mut ui, &text.text("merge-batch-preview"));
    assert_eq!(ui.batch.as_ref().unwrap().summary().ready, 2);
    assert!(http.join("a/normal.bms").exists());
    click(&mut ui, "a");
    assert!(ui.batch_selected.is_some(), "a table row opens its details");
    click(&mut ui, &text.text("merge-batch-apply"));
    assert!(ui.confirm.is_some() && ui.batch.as_ref().unwrap().summary().applied == 0);
    click(&mut ui, &text.text("merge-batch-confirm-apply"));
    assert!(ui.batch_changed);
    let batch = ui.batch.as_ref().unwrap();
    assert_eq!(batch.summary().applied, 2);
    assert!(batch.manifest.is_some());
    assert!(!http.join("a").exists() && !http.join("b").exists());
    click(&mut ui, &text.text("merge-batch-restore-all"));
    assert!(matches!(ui.confirm, Some(Confirm::Restore { count: 2, .. })));
    click(&mut ui, &text.text("merge-batch-confirm-restore"));
    let report = ui.restore_report.as_ref().unwrap();
    assert_eq!((report.restored.len(), report.failed.len()), (2, 0));
    assert_eq!(ui.batch.as_ref().unwrap().summary().restored, 2);
    assert!(http.join("a/normal.bms").exists() && http.join("b/normal.bms").exists());
    // Merge again, then delete the backups after reviewing their count and size.
    operations::scan_folder(&mut db, &songs).unwrap();
    click(&mut ui, &text.text("merge-batch-preview"));
    click(&mut ui, &text.text("merge-batch-apply"));
    click(&mut ui, &text.text("merge-batch-confirm-apply"));
    assert_eq!(ui.batch.as_ref().unwrap().summary().applied, 2);
    let previous = ui.batch.as_ref().unwrap().manifest.clone().unwrap();
    let previous_entries = batch::load_manifest(&previous).unwrap().entries;
    // The next run has the same source and destination roots as the previous run.
    let newest = http.join("c");
    std::fs::create_dir(&newest).unwrap();
    for name in ["normal.bms", "kit.wav"] {
        std::fs::copy(insane.join("base").join(name), newest.join(name)).unwrap();
    }
    operations::scan_folder(&mut db, &newest).unwrap();
    click(&mut ui, &text.text("merge-batch-preview"));
    click(&mut ui, &text.text("merge-batch-apply"));
    click(&mut ui, &text.text("merge-batch-confirm-apply"));
    assert_eq!(ui.batch.as_ref().unwrap().summary().applied, 1);
    click(&mut ui, &text.text("merge-backups-batch-delete"));
    assert!(matches!(ui.confirm, Some(Confirm::DeleteBackups)));
    assert_eq!(ui.found_backups.as_ref().unwrap().slots.len(), 1);
    click(&mut ui, &text.text("merge-backups-confirm"));
    let report = ui.backup_report.as_ref().unwrap();
    assert_eq!((report.deleted.len(), report.failed.len()), (1, 0));
    assert!(ui.batch.as_ref().unwrap().entries.iter().all(|entry| entry.backup.is_none()));
    assert_eq!(batch::load_manifest(&previous).unwrap().pending(), 2);
    for entry in previous_entries {
        assert_eq!(std::fs::read(Path::new(&entry.backup).join("kit.wav")).unwrap(), b"kit");
    }
    let restored =
        batch::restore(&paths, &roots, &previous, None, true, |_, _| {}, &AtomicBool::default())
            .unwrap();
    assert_eq!((restored.restored.len(), restored.failed.len()), (2, 0));
    for dir in ["a", "b"] {
        assert_eq!(
            std::fs::read(http.join(dir).join("normal.bms")).unwrap(),
            std::fs::read(insane.join("base/normal.bms")).unwrap()
        );
    }
    let left = std::fs::read_dir(http.join(crate::song_merge::BACKUPS)).map_or(0, |d| d.count());
    assert_eq!(left, 0);
    click(&mut ui, &text.text("merge-backups-batch-delete"));
    assert!(ui.found_backups.as_ref().unwrap().slots.is_empty());
    click(&mut ui, &text.text("common-close"));
    assert!(ui.confirm.is_none());

    // Older builds did not mark a backup individually restored outside the batch.
    let record = ui.batch.as_ref().unwrap().manifest.clone().unwrap();
    let mut legacy: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    legacy["entries"][0].as_object_mut().unwrap().remove("deleted");
    std::fs::write(&record, serde_json::to_vec(&legacy).unwrap()).unwrap();
    click(&mut ui, &text.text("merge-backups-batch-delete"));
    assert_eq!(ui.found_backups.as_ref().unwrap().missing.len(), 1);
    click(&mut ui, &tr!(text, "merge-backups-dismiss-missing", "count" => group(1)));
    let recorded = batch::load_manifest(&record).unwrap();
    assert!(recorded.entries[0].dismissed && !recorded.entries[0].restored);
    assert_eq!(recorded.pending(), 0);
}

#[test]
fn library_backup_button_confirms_backups_from_enabled_and_disabled_roots() {
    let temp = crate::test_dir::canonical_tempdir("bmz-merge-ui-");
    let base = temp.path();
    let paths =
        AppPaths::from_dirs(base.into(), base.join("data"), base.join("cache"), base.join("logs"));
    paths.ensure_dirs().unwrap();
    let roots: Vec<_> = [
        ("active", true, true),
        ("disabled", false, true),
        ("shallow", true, false),
        ("offline", false, true),
    ]
    .into_iter()
    .map(|(name, enabled, recursive)| PathEntry {
        path: display_path(&base.join(name)),
        enabled,
        recursive,
        disable_ir: false,
    })
    .collect();
    let backup = |root: &str| {
        base.join(root)
            .join("old")
            .join(crate::song_merge::BACKUPS)
            .join("merge-test/song/keys.wav")
    };
    for root in ["active", "disabled", "shallow", "unregistered"] {
        let file = backup(root);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, root.as_bytes()).unwrap();
    }
    let ctx = egui::Context::default();
    let text = Localizer::new(crate::i18n::AppLocale::Ja);
    let mut ui = MergeUi::default();
    let click =
        |ui: &mut MergeUi, key| click_merge_button(ui, &ctx, &paths, &roots, text, &text.text(key));
    assert_eq!(text.text("merge-backups-delete"), "バックアップを削除…");
    click(&mut ui, "merge-backups-delete");
    let preview = ui.found_backups.as_ref().unwrap();
    assert!(matches!(preview.scope, backups::Scope::Library));
    assert_eq!((preview.slots.len(), preview.locations().len(), preview.bytes()), (2, 2, 14));
    assert_eq!(preview.unreadable.len(), 1);
    click(&mut ui, "common-cancel");
    assert!(backup("active").is_file() && backup("disabled").is_file());
    click(&mut ui, "merge-backups-delete");
    click(&mut ui, "merge-backups-confirm");
    let report = ui.backup_report.as_ref().unwrap();
    assert_eq!((report.deleted.len(), report.bytes, report.failed.len()), (2, 14, 0));
    assert!(!backup("active").exists() && !backup("disabled").exists());
    for root in ["shallow", "unregistered"] {
        assert_eq!(std::fs::read(backup(root)).unwrap(), root.as_bytes());
    }
    click(&mut ui, "merge-backups-delete");
    assert!(ui.found_backups.as_ref().unwrap().slots.is_empty());
}

#[test]
fn individual_merge_compares_on_selection_confirms_and_moves_on_to_the_next_pair() {
    let dir = crate::test_dir::canonical_tempdir("bmz-merge-ui-");
    let paths = AppPaths::from_dirs(
        dir.path().into(),
        dir.path().join("data"),
        dir.path().join("cache"),
        dir.path().join("logs"),
    );
    paths.ensure_dirs().unwrap();
    let songs = dir.path().join("songs");
    let (http, insane) = (songs.join("http"), songs.join("INSANE"));
    for (folder, chart) in [
        (insane.join("base"), "#TITLE Base\n#WAV01 kit.wav\n#00111:01\n"),
        (http.join("a"), "#TITLE Base\n#WAV01 kit.wav\n#00111:01\n"),
        (insane.join("other"), "#TITLE Other\n#WAV01 kit.wav\n#00111:01\n#00211:01\n"),
        (http.join("c"), "#TITLE Other\n#WAV01 kit.wav\n#00111:01\n#00211:01\n"),
    ] {
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("normal.bms"), chart).unwrap();
        std::fs::write(folder.join("kit.wav"), b"kit").unwrap();
    }
    let roots = [PathEntry {
        path: display_path(&songs),
        enabled: true,
        recursive: true,
        disable_ir: false,
    }];
    crate::storage::migration::migrate_library_db(&paths.library_db).unwrap();
    let mut db = LibraryDatabase::open(&paths.library_db).unwrap();
    operations::scan_folder(&mut db, &songs).unwrap();
    let ctx = egui::Context::default();
    let text = Localizer::new(crate::i18n::AppLocale::En);
    let frame = |state: &mut MergeUi, events: Vec<egui::Event>| {
        ctx.run_ui(egui::RawInput { events, ..Default::default() }, |panel| {
            state.show(panel, &paths, &merge_config(&roots, &[]), true, text)
        })
    };
    let refreshes = std::cell::RefCell::new(Vec::new());
    let wait = |state: &mut MergeUi| {
        let start = std::time::Instant::now();
        while state.pending.is_some() {
            if let Some(folder) = state.poll() {
                refreshes.borrow_mut().push(folder);
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(30));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(state.error.is_none(), "{:?}", state.error);
    };
    let click = |state: &mut MergeUi, label: &str| {
        let pos = (0..3)
            .find_map(|_| {
                frame(state, vec![]).shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(s) if s.galley.job.text == label => {
                        Some(s.pos + egui::vec2(2., 2.))
                    }
                    _ => None,
                })
            })
            .unwrap_or_else(|| panic!("visible label: {label}"));
        for pressed in [true, false] {
            frame(
                state,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        wait(state);
    };
    let mut ui = MergeUi { mode: Mode::Pairs, ..Default::default() };
    click(&mut ui, &text.text("merge-search"));
    assert_eq!(ui.pairs.candidates.len(), 2);
    let first = ui.pairs.rows[0].first.clone();
    assert!(first.ends_with("base") && first.contains("INSANE"), "{first}");
    // Selecting a pair compares both directions and picks the recommended one.
    click(&mut ui, &first);
    assert_eq!((ui.pairs.selected, ui.pairs.compared), (Some(0), Some(0)));
    assert_eq!(ui.pairs.directions.len(), 2);
    assert_eq!(ui.pairs.chosen, Some(0), "{:?}", ui.pairs.directions);
    let plan = ui.pairs.plan().unwrap();
    let (source, destination) = (plan.source.clone(), plan.destination.clone());
    click(&mut ui, &text.text("merge-batch-apply"));
    assert!(matches!(ui.confirm, Some(Confirm::PairApply)));
    assert!(source.join("normal.bms").exists(), "nothing changes before confirming");
    click(&mut ui, &text.text("merge-batch-confirm-apply"));
    assert!(ui.pairs.applied.is_some());
    assert!(!source.exists() && destination.join("normal.bms").exists());
    // The merged pair leaves the list, and the next pair is selected and compared.
    assert_eq!(ui.pairs.candidates.len(), 1);
    assert_eq!(ui.pairs.selected, Some(0));
    for _ in 0..3 {
        frame(&mut ui, vec![]);
        wait(&mut ui);
    }
    assert_eq!(ui.pairs.compared, Some(0));
    assert_eq!(ui.pairs.directions.len(), 2);
    let records = paths.data_dir.join("merge-batches");
    std::fs::create_dir_all(&records).unwrap();
    std::fs::write(records.join("batch-corrupt.json"), b"").unwrap();
    click(&mut ui, &text.text("merge-restore"));
    assert!(source.join("normal.bms").exists());
    assert_eq!(refreshes.borrow().last(), Some(&source));
    assert!(ui.pairs.applied.is_none() && ui.pairs.restored.is_some());
    assert!(ui.pairs.candidates.is_empty());
}
