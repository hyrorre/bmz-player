use super::*;

/// `build_storage_tools` を 1 フレーム描く。
fn storage_tools_frame(
    ctx: &egui::Context,
    cache_dir: &Path,
    state: &mut Option<Box<CacheCleanupUi>>,
    text: Localizer,
) {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
    let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
    let _ = ctx.run_ui(input, |ui| build_storage_tools(ui, cache_dir, state, text));
}

#[test]
fn troubleshooting_link_opens_the_troubleshooting_page_of_each_manual() {
    assert_eq!(
        troubleshooting_url(AppLocale::Ja),
        "https://bmz-player.hyrorre.workers.dev/manual/troubleshooting"
    );
    assert_eq!(
        troubleshooting_url(AppLocale::ZhHk),
        "https://bmz-player.hyrorre.workers.dev/zh-HK/manual/troubleshooting"
    );
    // マニュアルの URL はファイル名の番号を除いた部分（`07-troubleshooting.md` なら
    // `troubleshooting`）。どの言語の原稿にもそのページがあることを確かめる。
    let manual = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../manual");
    for locale in AppLocale::SUPPORTED {
        let pages = fs::read_dir(manual.join(locale.code())).unwrap();
        let found = pages.flatten().any(|page| {
            let name = page.file_name();
            let name = name.to_string_lossy();
            name.split_once('-').is_some_and(|(order, slug)| {
                order.chars().all(|c| c.is_ascii_digit()) && slug == "troubleshooting.md"
            })
        });
        assert!(found, "manual/{} has no troubleshooting page", locale.code());
    }
}

#[test]
fn clearing_the_cache_runs_in_the_background_and_reports_what_was_freed() {
    let cache = unique_test_dir("bmz-ui-cache-cleanup");
    let assets = cache.join(crate::song_archive::ASSET_CACHE_DIR).join("source").join("gen");
    fs::create_dir_all(&assets).unwrap();
    fs::write(assets.join("preview.ogg"), vec![0u8; 2048]).unwrap();
    fs::write(cache.join("kept.txt"), "not ours").unwrap();

    let ctx = egui::Context::default();
    let text = Localizer::new(AppLocale::En);
    let mut state = Some(Box::new(start_cache_cleanup(&cache).unwrap()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while matches!(state.as_deref(), Some(CacheCleanupUi::Running(_))) {
        assert!(std::time::Instant::now() < deadline, "cache cleanup did not finish");
        storage_tools_frame(&ctx, &cache, &mut state, text);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    match state.as_deref() {
        Some(CacheCleanupUi::Done(result)) => {
            assert_eq!(result.removed_bytes, 2048);
            assert!(result.failures.is_empty(), "{:?}", result.failures);
        }
        other => panic!("unexpected state: {other:?}"),
    }
    assert!(!cache.join(crate::song_archive::ASSET_CACHE_DIR).exists());
    assert!(cache.join("kept.txt").is_file());
    // 結果は閉じるまで出したままにする。
    storage_tools_frame(&ctx, &cache, &mut state, text);
    assert!(matches!(state.as_deref(), Some(CacheCleanupUi::Done(_))));
}

#[test]
fn a_cleanup_thread_that_stopped_is_reported_as_a_failure() {
    let (sender, receiver) = std::sync::mpsc::channel();
    drop(sender);
    let mut state = Some(Box::new(CacheCleanupUi::Running(receiver)));
    storage_tools_frame(
        &egui::Context::default(),
        Path::new("unused"),
        &mut state,
        Localizer::new(AppLocale::Ja),
    );
    match state.as_deref() {
        Some(CacheCleanupUi::Done(result)) => assert_eq!(result.failures.len(), 1),
        other => panic!("unexpected state: {other:?}"),
    }
}
