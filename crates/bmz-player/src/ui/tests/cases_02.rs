use super::*;

#[test]
fn bundled_skin_origin_is_hidden_when_catalog_has_no_user_candidates() {
    let app_paths = AppPaths::from_dirs(
        PathBuf::from("resources"),
        PathBuf::from("profile-data"),
        PathBuf::from("profile-data/cache"),
        PathBuf::from("profile-data/logs"),
    );
    let mut catalog = SkinCatalog::default();
    catalog.select.push(SkinCandidate {
        name: "Default".to_string(),
        path: "resource:skins/default/select.json".to_string(),
        origin: SkinCandidateOrigin::Bundled,
    });

    assert!(!show_bundled_skin_origin(&app_paths, &catalog));
}

#[test]
fn sync_ir_provider_roles_keeps_only_primary_role() {
    let mut ir_config = IrConfig {
        primary_provider: "bmz-dev".to_string(),
        providers: vec![
            IrProviderConfig {
                provider: "bmz".to_string(),
                provider_key: "bmz".to_string(),
                base_url: "https://bmz-player.hyrorre.workers.dev".to_string(),
                enabled: true,
                account_display_name: String::new(),
                account_id: String::new(),
                send_policy: IrSendPolicyConfig::default(),
                role: IrProviderRoleConfig::Primary,
                last_login_at: None,
                last_success_at: None,
            },
            IrProviderConfig {
                provider: "bmz".to_string(),
                provider_key: "bmz-dev".to_string(),
                base_url: "http://localhost:3000".to_string(),
                enabled: true,
                account_display_name: String::new(),
                account_id: String::new(),
                send_policy: IrSendPolicyConfig::default(),
                role: IrProviderRoleConfig::SubmitOnly,
                last_login_at: None,
                last_success_at: None,
            },
        ],
        ..IrConfig::default()
    };

    assert!(sync_ir_provider_roles(&mut ir_config));
    assert_eq!(ir_config.providers[0].role, IrProviderRoleConfig::SubmitOnly);
    assert_eq!(ir_config.providers[1].role, IrProviderRoleConfig::Primary);

    ir_config.primary_provider.clear();
    assert!(sync_ir_provider_roles(&mut ir_config));
    assert_eq!(ir_config.providers[0].role, IrProviderRoleConfig::SubmitOnly);
    assert_eq!(ir_config.providers[1].role, IrProviderRoleConfig::SubmitOnly);
}

#[test]
fn sync_ir_provider_roles_accepts_bms_ir_as_primary() {
    let mut bms_ir = IrProviderConfig::bms_ir();
    bms_ir.provider_key = crate::ir::bms_ir::BMS_IR_PROVIDER.to_string();
    bms_ir.enabled = true;
    bms_ir.role = IrProviderRoleConfig::Primary;
    let mut ir_config = IrConfig {
        primary_provider: crate::ir::bms_ir::BMS_IR_PROVIDER.to_string(),
        providers: vec![bms_ir],
        ..IrConfig::default()
    };

    assert!(!sync_ir_provider_roles(&mut ir_config));
    assert_eq!(ir_config.primary_provider, crate::ir::bms_ir::BMS_IR_PROVIDER);
    assert_eq!(ir_config.providers[0].role, IrProviderRoleConfig::Primary);
}

#[test]
fn clamp_panel_layout_fits_high_dpi_1920x1080_logical_viewport() {
    // 1920x1080 物理ウィンドウ @ 2x → egui 論理 960x540 相当。
    let constrain = egui::Rect::from_min_size(egui::pos2(16.0, 16.0), egui::vec2(928.0, 508.0));
    // egui 0.34 既定 style 付近の chrome 高さ (frame + title bar)。
    let chrome = egui::vec2(12.0, 58.0);
    let (default_inner, max_inner, pos) =
        clamp_panel_layout(constrain, chrome, 440.0, 560.0, egui::pos2(16.0, 480.0));

    let outer = default_inner + chrome;
    assert!(outer.x <= constrain.width() + 0.01);
    assert!(outer.y <= constrain.height() + 0.01);
    assert!(pos.x + outer.x <= constrain.max.x + 0.01);
    assert!(pos.y + outer.y <= constrain.max.y + 0.01);
    assert_eq!(pos, egui::pos2(16.0, 16.0));
    assert!(default_inner.y < 560.0);
    assert_eq!(max_inner, egui::vec2(916.0, 450.0));
}

#[test]
fn clamp_panel_layout_keeps_preferred_size_on_large_viewport() {
    let constrain = egui::Rect::from_min_size(egui::pos2(16.0, 16.0), egui::vec2(1888.0, 1048.0));
    let chrome = egui::vec2(12.0, 58.0);
    let (default_inner, max_inner, pos) =
        clamp_panel_layout(constrain, chrome, 440.0, 560.0, egui::pos2(16.0, 480.0));

    assert_eq!(default_inner, egui::vec2(440.0, 560.0));
    assert_eq!(max_inner, egui::vec2(1876.0, 990.0));
    // outer 高さ 618 のため y=480 では下端がはみ出す → 446 へクランプ。
    assert_eq!(pos, egui::pos2(16.0, 446.0));
}

#[test]
fn apply_settings_list_action_moves_and_removes_entries() {
    let mut items = vec!["a", "b", "c"];

    apply_settings_list_action(&mut items, SettingsListAction::MoveDown(0));
    assert_eq!(items, vec!["b", "a", "c"]);

    apply_settings_list_action(&mut items, SettingsListAction::MoveUp(2));
    assert_eq!(items, vec!["b", "c", "a"]);

    apply_settings_list_action(&mut items, SettingsListAction::Remove(1));
    assert_eq!(items, vec!["b", "a"]);
}

#[test]
fn apply_settings_list_action_moves_entry_to_index() {
    let mut items = vec!["a", "b", "c", "d"];

    apply_settings_list_action(&mut items, SettingsListAction::MoveTo { from: 0, to: 2 });
    assert_eq!(items, vec!["b", "c", "a", "d"]);

    apply_settings_list_action(&mut items, SettingsListAction::MoveTo { from: 3, to: 1 });
    assert_eq!(items, vec!["b", "d", "c", "a"]);
}

#[test]
fn apply_settings_list_action_ignores_invalid_moves() {
    let mut items = vec!["a", "b"];

    apply_settings_list_action(&mut items, SettingsListAction::MoveUp(0));
    apply_settings_list_action(&mut items, SettingsListAction::MoveDown(1));
    apply_settings_list_action(&mut items, SettingsListAction::MoveTo { from: 0, to: 2 });
    apply_settings_list_action(&mut items, SettingsListAction::MoveTo { from: 2, to: 0 });
    apply_settings_list_action(&mut items, SettingsListAction::Remove(2));

    assert_eq!(items, vec!["a", "b"]);
}

#[test]
fn directory_open_targets_expose_app_paths_and_current_profile() {
    let root = unique_test_dir("bmz-ui-directory-targets");
    let app_paths = AppPaths::from_dirs(
        root.join("resources"),
        root.join("data"),
        root.join("cache"),
        root.join("logs"),
    );
    let profile_root = app_paths.profiles_dir.join("default");

    let targets = directory_open_targets(&app_paths, &profile_root);
    let labels = targets.iter().map(|target| target.label).collect::<Vec<_>>();
    let paths = targets.iter().map(|target| target.path.clone()).collect::<Vec<_>>();

    assert_eq!(
        labels,
        vec![
            "storage-data",
            "storage-profile",
            "storage-replays",
            "storage-logs",
            "storage-cache",
            "storage-resources",
        ]
    );
    let profile_paths = crate::paths::resolve_profile_paths(&app_paths, "default").unwrap();
    assert_eq!(
        paths,
        vec![
            app_paths.data_dir.clone(),
            profile_paths.root_dir.clone(),
            profile_paths.replay_dir.clone(),
            app_paths.logs_dir.clone(),
            app_paths.cache_dir.clone(),
            app_paths.resource_dir.clone(),
        ]
    );
    for target in &targets {
        assert_ne!(
            Localizer::new(AppLocale::En).text(target.label),
            target.label,
            "missing catalog text"
        );
    }
}

#[test]
fn directory_open_targets_show_relative_overrides_as_absolute_paths() {
    // BMZ_DATA_DIR=./custom-data などの相対指定は AppPaths に相対のまま残る。
    let app_paths = AppPaths::from_dirs(
        PathBuf::from("./custom resources"),
        PathBuf::from("./custom-data"),
        PathBuf::from("custom-cache"),
        PathBuf::from("custom-logs"),
    );
    let profile_root = app_paths.profiles_dir.join("default");
    let cwd = std::env::current_dir().unwrap();

    let targets = directory_open_targets(&app_paths, &profile_root);

    for target in &targets {
        assert!(target.path.is_absolute(), "{}: {}", target.label, target.path.display());
        assert!(target.path.starts_with(&cwd), "{}: {}", target.label, target.path.display());
        assert!(!target.path.exists(), "test paths must not exist: {}", target.path.display());
    }
    assert_eq!(targets[0].path, cwd.join("custom-data"));
    assert_eq!(targets[1].path, cwd.join("custom-data/profiles/default"));
    assert_eq!(targets[2].path, cwd.join("custom-data/profiles/default/replay"));
    assert_eq!(targets[3].path, cwd.join("custom-logs"));
    assert_eq!(targets[4].path, cwd.join("custom-cache"));
    assert_eq!(targets[5].path, cwd.join("custom resources"));
}

#[test]
fn linux_package_update_guidance_follows_the_data_location() {
    let temp = unique_test_dir("bmz-ui-linux-tar-guidance");
    let root = temp.join("bmz-player-v1.0.0-linux-x64");
    std::fs::create_dir_all(root.join("data")).unwrap();
    let text = Localizer::new(AppLocale::En);
    let tar = crate::distribution::Distribution {
        kind: DistributionKind::LinuxTar,
        update: UpdateMethod::ManualArchive,
        package_root: Some(root.clone()),
    };
    let xdg = temp.join("xdg/bmz-player");
    assert_eq!(distribution_label(&tar, &xdg, text), "Linux tar.gz");
    assert!(update_guidance(&tar, &xdg, text).unwrap().contains("carries over"));
    assert_eq!(distribution_label(&tar, &root.join("data"), text), "Linux tar.gz (portable)");
    assert!(
        update_guidance(&tar, &root.join("data"), text).unwrap().contains("move the data folder")
    );

    // BMZ_DATA_DIR=./custom-data を展開先から指定した場合も、展開先の中として案内する。
    let inside = update_guidance_from(&tar, Path::new("./custom-data"), &root, text).unwrap();
    assert!(inside.contains("inside the package folder"), "{inside}");
    assert!(inside.contains(&root.join("custom-data").display().to_string()), "{inside}");
    assert_eq!(distribution_label(&tar, &root.join("custom-data"), text), "Linux tar.gz");
    // BMZ_DATA_DIR=. / ./resources では配布ファイルと混ざるので、フォルダごとの移動を案内しない。
    for overlapping in [".", "./resources"] {
        let guidance = update_guidance_from(&tar, Path::new(overlapping), &root, text).unwrap();
        assert!(guidance.contains("Do not move this folder as a whole"), "{guidance}");
        assert!(guidance.contains("move only the user data"), "{guidance}");
        assert!(!guidance.contains("move the storage folder"), "{guidance}");
    }
    let outside = update_guidance_from(&tar, Path::new("custom-data"), &xdg, text).unwrap();
    assert!(outside.contains("same absolute path"), "{outside}");
    assert!(outside.contains("no user data or downloaded charts remain"), "{outside}");

    // アプリ内で更新できる tar.gz では、保存先の下に手動の手順ではなく置き換わる範囲を出す。
    // 更新ファイルがないときの更新ダイアログは、引き続き手動の手順を案内する。
    assert_eq!(storage_update_note(&tar, &xdg, text), update_guidance(&tar, &xdg, text));
    let in_app = crate::distribution::Distribution { update: UpdateMethod::InApp, ..tar.clone() };
    let note = storage_update_note(&in_app, &xdg, text).unwrap();
    assert!(note.contains("Check for updates"), "{note}");
    assert!(note.contains("replaces only the package files"), "{note}");
    assert!(update_guidance(&in_app, &xdg, text).unwrap().contains("carries over"));

    let flatpak = crate::distribution::Distribution {
        kind: DistributionKind::LinuxFlatpak,
        update: UpdateMethod::Flatpak,
        package_root: None,
    };
    let flatpak_guidance = update_guidance(&flatpak, &xdg, text).unwrap();
    assert!(flatpak_guidance.contains("flatpak install --reinstall"), "{flatpak_guidance}");
    assert!(update_method_label(UpdateMethod::Flatpak, text).starts_with("Reinstall"));

    let other = crate::distribution::Distribution {
        kind: DistributionKind::Other,
        update: UpdateMethod::Manual,
        package_root: None,
    };
    assert_eq!(update_guidance(&other, &xdg, text), None);
}

#[test]
fn manual_url_uses_ir_locale_prefix_except_japanese() {
    assert_eq!(manual_url(AppLocale::Ja), "https://bmz-player.hyrorre.workers.dev/manual");
    assert_eq!(manual_url(AppLocale::En), "https://bmz-player.hyrorre.workers.dev/en/manual");
    assert_eq!(manual_url(AppLocale::ZhTw), "https://bmz-player.hyrorre.workers.dev/zh-TW/manual");
}

#[test]
fn combined_license_notice_uses_packaged_notice_files() {
    let root = unique_test_dir("bmz-ui-license-packaged");
    let resource_dir = root.join("resources");
    let license_dir = resource_dir.join("licenses");
    fs::create_dir_all(&license_dir).unwrap();
    fs::write(license_dir.join("third-party-notices.txt"), "packaged third party").unwrap();
    fs::write(license_dir.join("rust-dependency-licenses.txt"), "packaged rust report").unwrap();
    let app_paths =
        AppPaths::from_dirs(resource_dir, root.join("data"), root.join("cache"), root.join("logs"));

    let notice = combined_license_notice_text_with_repo_root(&app_paths, &root);

    assert!(notice.contains("packaged third party"));
    assert!(notice.contains("packaged rust report"));
    assert!(!notice.contains("The generated Rust dependency license report was not found."));
}

#[test]
fn combined_license_notice_uses_local_rust_report_for_development() {
    let root = unique_test_dir("bmz-ui-license-local");
    let resource_dir = root.join("resources");
    let license_dir = resource_dir.join("licenses");
    fs::create_dir_all(&license_dir).unwrap();
    fs::write(license_dir.join("third-party-notices.txt"), "packaged third party").unwrap();
    fs::write(root.join("rust-dependency-licenses.txt"), "local rust report").unwrap();
    let app_paths =
        AppPaths::from_dirs(resource_dir, root.join("data"), root.join("cache"), root.join("logs"));

    let notice = combined_license_notice_text_with_repo_root(&app_paths, &root);

    assert!(notice.contains("packaged third party"));
    assert!(notice.contains("local rust report"));
    assert!(!notice.contains("The generated Rust dependency license report was not found."));
}

#[test]
fn combined_license_notice_explains_missing_rust_report() {
    let root = unique_test_dir("bmz-ui-license-missing");
    let app_paths = AppPaths::from_dirs(
        root.join("resources"),
        root.join("data"),
        root.join("cache"),
        root.join("logs"),
    );

    let notice = combined_license_notice_text_with_repo_root(&app_paths, &root);

    assert!(notice.contains("BMZ Player Third-Party Notices"));
    assert!(notice.contains("The generated Rust dependency license report was not found."));
    assert!(notice.contains("cargo-about generate --workspace --locked --fail"));
}

#[test]
fn glob_candidates_lists_files_matching_simple_pattern() {
    let root = unique_test_dir("bmz-ui-glob");
    fs::create_dir_all(root.join("parts")).unwrap();
    fs::write(root.join("parts/a.png"), []).unwrap();
    fs::write(root.join("parts/b.png"), []).unwrap();
    fs::write(root.join("parts/c.txt"), []).unwrap();

    let candidates = glob_candidates(&root, "parts/*.png");

    assert_eq!(candidates.len(), 2);
    assert!(candidates.contains(&"parts/a.png".to_string()));
    assert!(candidates.contains(&"parts/b.png".to_string()));
}

#[test]
fn glob_candidates_strips_beatoraja_filter_suffix() {
    let root = unique_test_dir("bmz-ui-glob");
    fs::create_dir_all(root.join("parts/lanecover_lift")).unwrap();
    fs::write(root.join("parts/lanecover_lift/default.png"), []).unwrap();
    fs::write(root.join("parts/lanecover_lift/TYPE-M.png"), []).unwrap();

    let candidates = glob_candidates(&root, "parts/lanecover_lift/*.png|lanecover|");

    assert_eq!(candidates.len(), 2);
    assert!(candidates.contains(&"parts/lanecover_lift/TYPE-M.png".to_string()));
    assert!(candidates.contains(&"parts/lanecover_lift/default.png".to_string()));
}

#[test]
fn glob_candidates_use_lua_skin_library_context_for_sibling_packages() {
    let library_root_dir = unique_test_dir("bmz-ui-package-glob");
    let library_root = library_root_dir.join("skins");
    let entry_dir = library_root.join("GenericTheme-master/play");
    let extension = library_root.join("Hub/extension/sample");
    fs::create_dir_all(&entry_dir).unwrap();
    fs::create_dir_all(&extension).unwrap();
    let entry = entry_dir.join("Hub_play7.luaskin");
    fs::write(&entry, "return { type = 0 }").unwrap();
    fs::write(extension.join("parts.png"), []).unwrap();
    let package = bmz_skin::SkinPathContext::new(&entry, [library_root]).unwrap();
    let context = SkinUiPathContext::package(&entry_dir, package);

    assert_eq!(
        glob_candidates_for_skin(&context, "../../Hub/extension/*|1|"),
        vec!["../../Hub/extension/sample".to_string()]
    );
    assert_eq!(
        glob_candidates_for_skin(&context, "skin/Hub/extension/*/parts.png"),
        vec!["skin/Hub/extension/sample/parts.png".to_string()]
    );
}

#[test]
fn normalize_filepath_selection_maps_legacy_basename_to_relative_candidate() {
    let candidates =
        vec!["parts/gauge/default.png".to_string(), "parts/gauge/blue.png".to_string()];

    assert_eq!(
        normalize_filepath_selection("blue.png", &candidates).as_deref(),
        Some("parts/gauge/blue.png")
    );
    assert_eq!(normalize_filepath_selection("old/blue.png", &candidates), None);
}

#[test]
fn filepath_selection_neighbors_include_random_before_glob_candidates() {
    let candidates = vec!["parts/light.png".to_string(), "parts/dark.png".to_string()];

    assert_eq!(
        next_filepath_selection(RANDOM_FILE_SELECTION, &candidates).as_deref(),
        Some("parts/light.png")
    );
    assert_eq!(
        previous_filepath_selection("parts/light.png", &candidates).as_deref(),
        Some(RANDOM_FILE_SELECTION)
    );
    assert_eq!(
        next_filepath_selection("parts/light.png", &candidates).as_deref(),
        Some("parts/dark.png")
    );
    assert_eq!(previous_filepath_selection(RANDOM_FILE_SELECTION, &candidates), None);
    assert_eq!(next_filepath_selection("parts/dark.png", &candidates), None);
}

#[test]
fn filepath_selection_neighbors_accept_legacy_basename() {
    let candidates = vec!["parts/light.png".to_string(), "parts/dark.png".to_string()];

    assert_eq!(
        previous_filepath_selection("dark.png", &candidates).as_deref(),
        Some("parts/light.png")
    );
    assert_eq!(next_filepath_selection("unknown.png", &candidates), None);
}

#[test]
fn property_default_uses_matching_def_name_or_first_item() {
    let prop = SkinPropertyDef {
        category: String::new(),
        name: "Notes".to_string(),
        item: vec![
            bmz_render::skin::SkinPropertyItemDef { name: "Light".to_string(), op: 1 },
            bmz_render::skin::SkinPropertyItemDef { name: "Dark".to_string(), op: 2 },
        ],
        def: "Dark".to_string(),
    };
    assert_eq!(property_default(&prop), "Dark");

    let prop = SkinPropertyDef { def: "Missing".to_string(), ..prop };
    assert_eq!(property_default(&prop), "Light");
}

#[test]
fn property_selection_neighbors_follow_item_order_and_stop_at_ends() {
    let prop = SkinPropertyDef {
        category: String::new(),
        name: "Notes".to_string(),
        item: vec![
            bmz_render::skin::SkinPropertyItemDef { name: "Light".to_string(), op: 1 },
            bmz_render::skin::SkinPropertyItemDef { name: "Dark".to_string(), op: 2 },
            bmz_render::skin::SkinPropertyItemDef { name: "Color".to_string(), op: 3 },
        ],
        def: "Dark".to_string(),
    };

    assert_eq!(previous_property_selection(&prop, "Dark"), Some("Light"));
    assert_eq!(next_property_selection(&prop, "Dark"), Some("Color"));
    assert_eq!(previous_property_selection(&prop, "Light"), None);
    assert_eq!(next_property_selection(&prop, "Color"), None);
}

#[test]
fn property_selection_prefers_a_numeric_item_name_to_a_matching_op() {
    let prop: SkinPropertyDef = serde_json::from_str(
        r#"{"name":"Wait","def":"932","item":[
            {"name":"Other","op":2},{"name":"1","op":931},{"name":"2","op":932}
        ]}"#,
    )
    .unwrap();
    assert_eq!(previous_property_selection(&prop, "2"), Some("1"));
    assert_eq!(next_property_selection(&prop, "2"), None);
    assert_eq!(previous_property_selection(&prop, "932"), Some("1"));
    assert_eq!(property_default(&prop), "Other");
}

#[test]
fn property_selection_neighbors_accept_legacy_numeric_selection() {
    let prop = SkinPropertyDef {
        category: String::new(),
        name: "Notes".to_string(),
        item: vec![
            bmz_render::skin::SkinPropertyItemDef { name: "Light".to_string(), op: 1 },
            bmz_render::skin::SkinPropertyItemDef { name: "Dark".to_string(), op: 2 },
            bmz_render::skin::SkinPropertyItemDef { name: "Color".to_string(), op: 3 },
        ],
        def: "Dark".to_string(),
    };

    assert_eq!(previous_property_selection(&prop, "2"), Some("Light"));
    assert_eq!(next_property_selection(&prop, "2"), Some("Color"));
    assert_eq!(next_property_selection(&prop, "unknown"), None);
}

#[test]
fn filepath_default_matches_def_with_or_without_extension_case_insensitive() {
    let filepath = SkinFilepathDef {
        category: String::new(),
        name: "Notes".to_string(),
        path: "notes/*.png".to_string(),
        def: "default".to_string(),
    };
    let candidates = vec!["aaa.png".to_string(), "Default.PNG".to_string()];

    assert_eq!(filepath_default(&filepath, &candidates).as_deref(), Some("Default.PNG"));

    let filepath = SkinFilepathDef { def: "missing".to_string(), ..filepath };
    assert_eq!(filepath_default(&filepath, &candidates).as_deref(), Some("aaa.png"));
}

#[test]
fn the_download_bar_follows_the_extraction_once_it_is_reported() {
    use std::sync::atomic::Ordering::Relaxed;
    let progress = crate::update::DownloadProgress::default();
    assert_eq!(download_dialog_fraction(&progress), None);
    progress.received.store(50, Relaxed);
    progress.total.store(200, Relaxed);
    assert_eq!(download_dialog_fraction(&progress), Some(0.25));
    // Extraction without its own progress (the Windows and Linux updates) keeps the download.
    progress.received.store(200, Relaxed);
    progress.extracting.store(true, Relaxed);
    assert_eq!(download_dialog_fraction(&progress), Some(1.0));
    progress.set_extracted_permille(Some(0));
    assert_eq!(download_dialog_fraction(&progress), Some(0.0));
    progress.set_extracted_permille(Some(50));
    assert_eq!(download_dialog_fraction(&progress), Some(0.05));
    progress.set_extracted_permille(Some(1500));
    assert_eq!(download_dialog_fraction(&progress), Some(1.0));
    progress.set_extracted_permille(None);
    assert_eq!(download_dialog_fraction(&progress), Some(1.0));
}
