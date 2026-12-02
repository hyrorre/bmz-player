use super::*;

#[test]
fn preview_and_apply_all_ready_folders_from_the_batch_panel() {
    let dir = tempfile::tempdir().unwrap();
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
    let roots = [PathEntry { path: display_path(&songs), enabled: true, recursive: true }];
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
    let click = |state: &mut MergeUi, key: &str| {
        let mut frame = |events| {
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |panel| {
                state.show_batch(panel, &paths, &roots, text)
            })
        };
        let label = text.text(key);
        let pos = frame(vec![])
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(s) if s.galley.job.text == label => {
                    Some(s.pos + egui::vec2(2., 2.))
                }
                _ => None,
            })
            .expect("visible batch action");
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
        assert!(state.pending.is_some());
        let start = std::time::Instant::now();
        while state.pending.is_some() {
            let _ = state.poll();
            assert!(start.elapsed() < std::time::Duration::from_secs(30));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(state.error.is_none(), "{:?}", state.error);
    };
    click(&mut ui, "merge-batch-preview");
    assert_eq!(ui.batch.as_ref().unwrap().summary().ready, 2);
    assert!(http.join("a/normal.bms").exists());
    click(&mut ui, "merge-batch-apply");
    assert!(ui.batch_changed);
    assert_eq!(ui.batch.as_ref().unwrap().summary().applied, 2);
    assert!(!http.join("a").exists() && !http.join("b").exists());
}
