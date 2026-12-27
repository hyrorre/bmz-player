#[derive(Clone)]
pub(in crate::ui) struct SkinEditorState {
    pub(in crate::ui) slot: SkinSlot,
    pub(in crate::ui) search: String,
}

impl Default for SkinEditorState {
    fn default() -> Self {
        Self { slot: SkinSlot::Select, search: String::new() }
    }
}

impl SkinEditorState {
    pub(in crate::ui) fn load(ctx: &egui::Context) -> Self {
        ctx.data_mut(|data| data.get_temp(egui::Id::new("skin_editor")).unwrap_or_default())
    }
    fn store(&self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("skin_editor"), self.clone()));
        ctx.data_mut(|data| {
            data.insert_temp(egui::Id::new(("skin_preferences", self.slot)), self.search.clone())
        });
    }

    pub(super) fn query(&self) -> SkinSearch {
        SkinSearch(self.search.trim().to_lowercase())
    }
}

pub(super) struct SkinSearch(String);

impl SkinSearch {
    pub(super) fn matches(&self, name: &str) -> bool {
        self.0.is_empty() || name.to_lowercase().contains(&self.0)
    }

    pub(super) fn exact(&self, name: &str) -> bool {
        !self.0.is_empty() && name.to_lowercase() == self.0
    }

    // Keep original indices for widget IDs. Finish matching before the UI can edit
    // selections, and skip both the allocation and the predicate for an empty query.
    pub(super) fn rows<'a, T>(
        &self,
        rows: &'a [T],
        matches: impl Fn(&T) -> bool,
    ) -> FilteredRows<'a, T> {
        let visible = (!self.0.is_empty()).then(|| rows.iter().map(matches).collect::<Vec<_>>());
        FilteredRows { rows, visible }
    }
}

pub(super) struct FilteredRows<'a, T> {
    rows: &'a [T],
    visible: Option<Vec<bool>>,
}

impl<T> FilteredRows<'_, T> {
    pub(super) fn any(&self) -> bool {
        self.visible.as_ref().map_or(!self.rows.is_empty(), |mask| mask.contains(&true))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (usize, &T)> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(index, _)| self.visible.as_ref().is_none_or(|mask| mask[*index]))
    }
}

impl EguiLayer {
    pub(crate) fn take_skin_catalog_refresh(&self) -> bool {
        self.ctx
            .data_mut(|data| data.remove_temp::<bool>(egui::Id::new("skin_catalog_refresh")))
            .unwrap_or(false)
    }

    pub(crate) fn take_qwilight_lane_covers_changed(&self) -> bool {
        self.ctx
            .data_mut(|data| {
                data.remove_temp::<bool>(egui::Id::new(super::QWILIGHT_LANE_COVERS_CHANGED_ID))
            })
            .unwrap_or(false)
    }

    pub(crate) fn skin_settings_path<'a>(&self, skin: &'a SkinConfig) -> Option<&'a str> {
        if !self.visible || SettingsNavigation::load(&self.ctx).page != SettingsPage::Skin {
            return None;
        }
        Some(skin_slot_path(skin, SkinEditorState::load(&self.ctx).slot))
    }
}

/// 選択した1スロットのスキンを編集する。
pub(in crate::ui) fn build_skin_panel(
    ui: &mut egui::Ui,
    skin: &mut SkinConfig,
    skin_meta: &SkinConfigMeta,
    skin_catalog: &SkinCatalog,
    app_paths: &AppPaths,
    path_cache: &mut SkinUiPathCache,
    text: Localizer,
) -> SkinPanelActions {
    let save_clicked = false;
    let reset_clicked = false;
    let mut reload = SkinReloadRequest::default();
    if SettingsNavigation::load(ui.ctx()).page != SettingsPage::Skin {
        return SkinPanelActions { save: false, reset: false, reload };
    }
    let show_bundled_origin = show_bundled_skin_origin_cached(app_paths, skin_catalog, path_cache);
    let mut editor = SkinEditorState::load(ui.ctx());
    let user_root = app_paths.data_dir.join("skins");
    let user_root = std::path::absolute(&user_root).unwrap_or(user_root);
    ui.label(tr!(text, "skin-install-help"));
    ui.label(user_root.display().to_string());
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr!(text, "skin-open-user-folder")).clicked() {
            let error = std::fs::create_dir_all(&user_root)
                .map_err(|error| error.to_string())
                .and_then(|()| open_directory(&user_root, text))
                .err();
            ui.ctx().data_mut(|data| {
                data.insert_temp(egui::Id::new("skin_folder_error"), error);
            });
        }
        if ui.button(tr!(text, "skin-refresh-list")).clicked() {
            ui.ctx().data_mut(|data| {
                data.insert_temp(egui::Id::new("skin_catalog_refresh"), true);
            });
            path_cache.clear();
        }
        if ui.button(tr!(text, "skin-retry")).clicked() {
            request_skin_reload(&mut reload, editor.slot, false);
            ui.ctx().data_mut(|data| {
                data.insert_temp(egui::Id::new("skin_catalog_refresh"), true);
            });
            path_cache.clear();
        }
    });
    if let Some(error) = ui.ctx().data_mut(|data| {
        data.get_temp::<Option<String>>(egui::Id::new("skin_folder_error")).flatten()
    }) {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    ui.separator();
    let previous_slot = editor.slot;
    let groups: &[(&str, &[SkinSlot])] = &[
        (
            "skin-target-common",
            &[SkinSlot::Select, SkinSlot::Decide, SkinSlot::Result, SkinSlot::CourseResult],
        ),
        (
            "skin-target-play",
            &[
                SkinSlot::Play4,
                SkinSlot::Play5,
                SkinSlot::Play6,
                SkinSlot::Play7,
                SkinSlot::Play8,
                SkinSlot::Play9,
                SkinSlot::Play10,
                SkinSlot::Play14,
                SkinSlot::Play24,
                SkinSlot::Play48,
            ],
        ),
        ("skin-target-battle", &[SkinSlot::Battle5, SkinSlot::Battle7, SkinSlot::Battle24]),
    ];
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("skin_target")
            .selected_text(skin_scene_label(editor.slot, text))
            .show_ui(ui, |ui| {
                for (heading, slots) in groups {
                    ui.strong(text.text(heading));
                    for &slot in *slots {
                        ui.selectable_value(&mut editor.slot, slot, skin_scene_label(slot, text));
                    }
                    ui.separator();
                }
            });
        let candidates = slot_candidates(skin_catalog, editor.slot);
        if skin_path_combo(ui, skin, editor.slot, app_paths, candidates, show_bundled_origin, text)
        {
            request_skin_reload(&mut reload, editor.slot, true);
        }
    });
    if editor.slot != previous_slot {
        let search = ui.ctx().data_mut(|data| {
            data.get_temp(egui::Id::new(("skin_preferences", editor.slot))).unwrap_or_default()
        });
        editor.search = search;
    }
    if editor.slot != previous_slot || reload.any() {
        path_cache.clear();
        // このフレームのメタデータは変更前の対象に対応する。古い定義で
        // options / offsets を正規化せず、次フレームのロードを待つ。
        editor.store(ui.ctx());
        ui.label(tr!(text, "skin-loading-settings"));
        ui.ctx().request_repaint();
        return SkinPanelActions { save: false, reset: false, reload };
    }
    let selected_path = skin_slot_path(skin, editor.slot);
    if let Some(load_error) = &skin_meta.load_error
        && load_error.path == selected_path
    {
        ui.colored_label(ui.visuals().error_fg_color, tr!(text, "skin-load-error"));
        ui.label(&load_error.error);
        if !load_error.definitions_loaded {
            // Without the skin's own definitions, normalizing would drop its saved options.
            editor.store(ui.ctx());
            return SkinPanelActions { save: false, reset: false, reload };
        }
        // An option can make the body fail (e.g. one that reads files the skin wrote).
        ui.label(tr!(text, "skin-load-error-options"));
        ui.separator();
    }
    ui.add(
        egui::TextEdit::singleline(&mut editor.search)
            .hint_text(tr!(text, "skin-search"))
            .desired_width(f32::INFINITY),
    );
    editor.store(ui.ctx());
    ui.separator();
    egui::ScrollArea::vertical()
        .id_salt(("skin_details", editor.slot, &editor.search))
        .auto_shrink([false, false])
        .max_height(ui.available_height().max(40.0))
        .show(ui, |ui| {
            let mut defaults = SkinNumericConfig::default();
            let numeric = skin.numeric.get_mut(&editor.slot).unwrap_or(&mut defaults);
            // Borrow each slot's independent settings together with its matching definitions.
            macro_rules! edit_slot {
                ($path:ident, $options:ident, $files:ident, $offsets:ident) => {
                    build_scene_skin_defs_with_reload(
                        &mut reload,
                        ui,
                        editor.slot,
                        &skin_meta.$path,
                        &skin.$path,
                        app_paths,
                        path_cache,
                        &skin.external_access,
                        SkinEditorValues {
                            options: &mut skin.$options,
                            files: &mut skin.$files,
                            offsets: &mut skin.$offsets,
                            numeric,
                        },
                        text,
                    )
                };
            }
            match editor.slot {
                SkinSlot::Select => {
                    edit_slot!(select, select_options, select_files, select_offsets)
                }
                SkinSlot::Decide => {
                    edit_slot!(decide, decide_options, decide_files, decide_offsets)
                }
                SkinSlot::Play4 => edit_slot!(play4, play4_options, play4_files, play4_offsets),
                SkinSlot::Play5 => edit_slot!(play5, play5_options, play5_files, play5_offsets),
                SkinSlot::Play6 => edit_slot!(play6, play6_options, play6_files, play6_offsets),
                SkinSlot::Play7 => edit_slot!(play7, play7_options, play7_files, play7_offsets),
                SkinSlot::Play8 => edit_slot!(play8, play8_options, play8_files, play8_offsets),
                SkinSlot::Play9 => edit_slot!(play9, play9_options, play9_files, play9_offsets),
                SkinSlot::Play10 => {
                    edit_slot!(play10, play10_options, play10_files, play10_offsets)
                }
                SkinSlot::Play14 => {
                    edit_slot!(play14, play14_options, play14_files, play14_offsets)
                }
                SkinSlot::Play24 => {
                    edit_slot!(play24, play24_options, play24_files, play24_offsets)
                }
                SkinSlot::Play48 => {
                    edit_slot!(play48, play48_options, play48_files, play48_offsets)
                }
                SkinSlot::Battle5 => {
                    edit_slot!(battle5, battle5_options, battle5_files, battle5_offsets)
                }
                SkinSlot::Battle7 => {
                    edit_slot!(battle7, battle7_options, battle7_files, battle7_offsets)
                }
                SkinSlot::Battle24 => {
                    edit_slot!(battle24, battle24_options, battle24_files, battle24_offsets)
                }
                SkinSlot::Result => {
                    edit_slot!(result, result_options, result_files, result_offsets)
                }
                SkinSlot::CourseResult => edit_slot!(
                    course_result,
                    course_result_options,
                    course_result_files,
                    course_result_offsets
                ),
            }
            if numeric.is_default() {
                skin.numeric.remove(&editor.slot);
            } else if !defaults.is_default() {
                skin.numeric.insert(editor.slot, defaults);
            }
        });
    SkinPanelActions { save: save_clicked, reset: reset_clicked, reload }
}

#[allow(clippy::too_many_arguments)]
fn build_scene_skin_defs_with_reload(
    reload: &mut SkinReloadRequest,
    ui: &mut egui::Ui,
    slot: SkinSlot,
    defs: &SceneSkinDefs,
    skin_path: &str,
    app_paths: &AppPaths,
    path_cache: &mut SkinUiPathCache,
    access: &BTreeMap<String, crate::config::profile_config::SkinAccessGrant>,
    values: SkinEditorValues<'_>,
    text: Localizer,
) {
    let edit = build_scene_skin_defs(
        ui,
        slot,
        defs,
        skin_path,
        SkinUiAccess { paths: app_paths, grants: access },
        path_cache,
        values,
        text,
    );
    if edit.changed {
        request_skin_reload(reload, slot, edit.offsets_changed);
    }
}
use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn labeled_skin(root: &Path) -> (SceneSkinDefs, SkinConfig, AppPaths) {
        let dir = root.join("skins/demo");
        fs::create_dir_all(dir.join("indicator")).unwrap();
        for name in ["a.png", "b.png"] {
            fs::write(dir.join("indicator").join(name), []).unwrap();
        }
        let json = serde_json::json!({
            "type": 5, "w": 640, "h": 480,
            "property": [{"name": "judge_indicator", "def": "off", "item": [
                {"name": "off", "op": 984}, {"name": "above", "op": 991}
            ]}],
            "filepath": [{"name": "indicator", "path": "indicator/*.png"}],
            "offset": [{"name": "offset", "id": 101, "x": true}],
            "propertyLabels": {"judge_indicator": {
                "name": {"en": "Judgment", "zh-HK": " ", "zh-TW": "Judgment TW"},
                "items": {"off": {}, "above": {"en": "Above", "zh-HK": "", "zh-TW": "Above TW"}}
            }, "empty": {}},
            "filepathLabels": {"indicator": {
                "name": {"en": "Picture", "zh-HK": " ", "zh-TW": "Picture TW"},
                "items": {"indicator/a.png": {"en": "Shared"}, "indicator/b.png": {
                    "en": "Shared", "zh-HK": "", "zh-TW": "Picture B TW"
                }}
            }, "empty": {"name": {}, "items": {}}},
            "offsetLabels": {"offset": {"en": "Position X", "zh-HK": " ", "zh-TW": "Position TW"}, "empty": {}}
        });
        let json_path = dir.join("skin.json");
        fs::write(&json_path, json.to_string()).unwrap();
        let doc = SkinDocument::load_beatoraja_json(&json_path).unwrap();
        let skin = SkinConfig {
            select: "data:skins/demo/skin.json".into(),
            select_options: BTreeMap::from([("judge_indicator".into(), "above".into())]),
            // Legacy basename remains saved, but uses the canonical candidate's label.
            select_files: BTreeMap::from([("indicator".into(), "b.png".into())]),
            select_offsets: vec![SkinOffsetConfig {
                name: Some("offset".into()),
                id: 101,
                x: 7,
                ..Default::default()
            }],
            ..Default::default()
        };
        let paths =
            AppPaths::from_dirs(root.into(), root.into(), root.join("cache"), root.join("logs"));
        (SceneSkinDefs::from_document(Some(&doc)), skin, paths)
    }

    #[test]
    fn skin_panel_searches_labels_and_saved_values_without_editing_the_profile() {
        let temp = tempfile::tempdir().unwrap();
        let (mut defs, mut skin, paths) = labeled_skin(temp.path());
        assert_eq!(defs.item_label("judge_indicator", "off", AppLocale::En), "off");
        assert_eq!(
            defs.filepath_item_label("indicator", "indicator/missing.png", AppLocale::Ja),
            "missing.png"
        );
        assert_eq!(defs.offset_label("offset", AppLocale::Ja), "offset");
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Skin);
        let mut random_file = defs.filepath[0].clone();
        random_file.name = "texture".into();
        defs.filepath.push(random_file);
        skin.select_files.insert("texture".into(), RANDOM_FILE_SELECTION.into());
        let meta = SkinConfigMeta { select: defs, ..Default::default() };
        let before = toml::to_string(&skin).unwrap();
        let mut path_cache = SkinUiPathCache::default();
        let mut frame = |locale, search: &str| {
            SkinEditorState { slot: SkinSlot::Select, search: search.into() }.store(&ctx);
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 1600.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let actions = build_skin_panel(
                        ui,
                        &mut skin,
                        &meta,
                        &SkinCatalog::default(),
                        &paths,
                        &mut path_cache,
                        Localizer::new(locale),
                    );
                    assert!(!actions.reload.any());
                },
            );
            assert_eq!(toml::to_string(&skin).unwrap(), before);
            output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for (locale, search, expected) in [
            (AppLocale::En, "", vec!["Judgment", "Above", "Picture", "Shared", "Position X"]),
            (
                AppLocale::ZhHk,
                "",
                vec!["Judgment TW", "Above TW", "Picture TW", "Picture B TW", "Position TW"],
            ),
            (AppLocale::En, "judge_indicator", vec!["Judgment", "Above"]),
            (AppLocale::En, "Above", vec!["Judgment", "Above"]),
            (AppLocale::En, "indicator/b.png", vec!["Picture", "Shared"]),
            (AppLocale::Ja, "ランダム", vec!["indicator", "b.png", "texture"]),
            (AppLocale::Ja, "  rAnDoM ", vec!["indicator", "b.png", "texture"]),
            (AppLocale::En, "random", vec!["Picture", "Shared", "texture"]),
            (AppLocale::En, "Shared", vec!["Picture", "Shared"]),
            (AppLocale::En, "Position X", vec!["Position X"]),
            (AppLocale::En, "offset", vec!["Position X"]),
        ] {
            let labels = frame(locale, search);
            assert!(
                !labels.iter().any(|label| label == "No matching settings."),
                "{search}: {labels:?}"
            );
            for label in expected {
                assert!(
                    labels.iter().any(|actual| actual == label),
                    "{search}: missing {label:?} in {labels:?}"
                );
            }
        }
        for search in ["ラン", "ン", "ran", "an", "do"] {
            let labels = frame(AppLocale::Ja, search);
            assert!(labels.iter().any(|s| s == "texture"), "{search}: {labels:?}");
            assert!(!labels.iter().any(|s| s == "indicator"), "{search}: {labels:?}");
        }
        let labels = frame(AppLocale::En, "not-in-any-row");
        assert!(labels.iter().any(|s| s == "No matching settings."), "{labels:?}");
    }

    #[test]
    fn saved_file_labels_only_request_candidates_for_legacy_values() {
        let temp = tempfile::tempdir().unwrap();
        let (defs, _, _) = labeled_skin(temp.path());
        let text = Localizer::new(AppLocale::En);
        let no_scan = || panic!("unexpected file enumeration");
        for (name, value, expected) in [
            ("indicator", RANDOM_FILE_SELECTION, "Random"),
            ("indicator", "", "None"),
            ("untranslated", "folder/b.png", "b.png"),
            ("indicator", "indicator/b.png", "Shared"),
        ] {
            assert_eq!(filepath_value_label(&defs, name, value, no_scan, text), expected);
        }
        let candidates = || vec!["indicator/b.png".into()].into();
        assert_eq!(filepath_value_label(&defs, "indicator", "b.png", candidates, text), "Shared");
    }

    #[test]
    fn lr2_translated_rows_cycle_distinct_saved_values_with_the_same_label() {
        let temp = tempfile::tempdir().unwrap();
        let (defs, mut skin, paths) = labeled_skin(temp.path());
        let before = toml::to_string(&skin).unwrap();
        let target = Lr2SkinTarget::from_button(175).unwrap();
        let rows = |skin: &SkinConfig, locale| {
            lr2_skin_items(target, &defs, skin, &paths, Localizer::new(locale))
        };
        let en = rows(&skin, AppLocale::En);
        assert_eq!(en.len(), 2); // general offsets stay in F1, not LR2 navigation
        assert_eq!((&*en[0].name, &*en[0].value), ("Judgment", "Above"));
        assert_eq!((&*en[1].name, &*en[1].value), ("Picture", "Shared"));
        let hk = rows(&skin, AppLocale::ZhHk);
        assert_eq!((&*hk[0].name, &*hk[0].value), ("Judgment TW", "Above TW"));
        assert_eq!((&*hk[1].name, &*hk[1].value), ("Picture TW", "Picture B TW"));
        assert_eq!(toml::to_string(&skin).unwrap(), before);
        assert!(lr2_cycle_skin_item(target, &defs, &mut skin, &paths, 0, 1));
        assert_eq!(skin.select_options["judge_indicator"], "off");
        assert!(lr2_cycle_skin_item(target, &defs, &mut skin, &paths, 1, 1));
        assert_eq!(skin.select_files["indicator"], RANDOM_FILE_SELECTION);
        assert_eq!(rows(&skin, AppLocale::En)[1].value, "Random");
        assert!(lr2_cycle_skin_item(target, &defs, &mut skin, &paths, 1, 1));
        assert_eq!(skin.select_files["indicator"], "indicator/a.png");
        assert_eq!(rows(&skin, AppLocale::En)[1].value, "Shared");
        assert!(lr2_cycle_skin_item(target, &defs, &mut skin, &paths, 1, 1));
        assert_eq!(skin.select_files["indicator"], "indicator/b.png");
        assert_eq!(rows(&skin, AppLocale::En)[1].value, "Shared");
        let saved: SkinConfig = toml::from_str(&toml::to_string(&skin).unwrap()).unwrap();
        assert_eq!(saved.select_files, skin.select_files);
        assert_eq!(saved.select_options, skin.select_options);
        assert_eq!(saved.select_offsets, skin.select_offsets);
    }

    #[test]
    fn skin_option_edits_keep_settings_visible_across_frames() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Skin);
        SkinEditorState { search: "Layout".into(), ..Default::default() }.store(&ctx);
        let paths =
            AppPaths::from_dirs("resources".into(), "data".into(), "cache".into(), "logs".into());
        let mut skin = SkinConfig::default();
        let meta = SkinConfigMeta {
            select: SceneSkinDefs {
                property: vec![SkinPropertyDef {
                    name: "Layout".into(),
                    def: "On".into(),
                    category: String::new(),
                    item: vec![
                        bmz_render::skin::SkinPropertyItemDef { name: "On".into(), op: 1 },
                        bmz_render::skin::SkinPropertyItemDef { name: "Off".into(), op: 2 },
                    ],
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        for selected in ["On", "Off", "On"] {
            skin.select_options.insert("Layout".into(), selected.into());
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 1600.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let actions = build_skin_panel(
                        ui,
                        &mut skin,
                        &meta,
                        &SkinCatalog::default(),
                        &paths,
                        &mut SkinUiPathCache::default(),
                        Localizer::new(AppLocale::En),
                    );
                    assert!(!actions.reload.any());
                },
            );
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.job.text == "Layout")));
            assert_eq!(skin.select_options["Layout"], selected);
            assert_eq!(SkinEditorState::load(&ctx).search, "Layout");
        }
    }

    #[test]
    fn failed_skin_keeps_selected_path_and_all_customization() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Skin);
        let mut skin =
            SkinConfig { select: "data:skins/missing/select.json".into(), ..Default::default() };
        skin.select_options.insert("Custom".into(), "Saved".into());
        skin.select_files.insert("Font".into(), "custom.ttf".into());
        skin.select_offsets
            .push(SkinOffsetConfig { name: Some("Saved offset".into()), ..Default::default() });
        skin.history.insert(
            skin_slot_history_key(SkinSlot::Select, &skin.select),
            SkinHistoryEntryConfig {
                options: BTreeMap::from([("Custom".into(), "Previous".into())]),
                files: skin.select_files.clone(),
                offsets: skin.select_offsets.clone(),
                ..Default::default()
            },
        );
        let before = skin.clone();
        // An installed fallback's definitions must not normalize the failed skin's options.
        let meta = SkinConfigMeta {
            load_error: Some(SkinLoadErrorMeta {
                path: skin.select.clone(),
                error: "missing file".into(),
                definitions_loaded: false,
            }),
            select: SceneSkinDefs::from_play_document(None),
            ..Default::default()
        };
        let paths =
            AppPaths::from_dirs("resources".into(), "data".into(), "cache".into(), "logs".into());
        for _ in 0..2 {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                let actions = build_skin_panel(
                    ui,
                    &mut skin,
                    &meta,
                    &SkinCatalog::default(),
                    &paths,
                    &mut SkinUiPathCache::default(),
                    Localizer::new(AppLocale::En),
                );
                assert!(!actions.reload.any());
            });
            assert_eq!(
                serde_json::to_value(&skin).unwrap(),
                serde_json::to_value(&before).unwrap()
            );
        }
    }

    /// ModernChic fails to load with options that read files the skin wrote.
    /// Its header still loads, so the options stay editable to turn them off.
    #[test]
    fn skin_body_failure_keeps_its_own_options_editable() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Skin);
        let mut skin =
            SkinConfig { select: "data:skins/broken/select.luaskin".into(), ..Default::default() };
        skin.select_options.insert("Detail mode".into(), "On".into());
        let meta = SkinConfigMeta {
            load_error: Some(SkinLoadErrorMeta {
                path: skin.select.clone(),
                error: "runtime error".into(),
                definitions_loaded: true,
            }),
            select: SceneSkinDefs {
                property: vec![SkinPropertyDef {
                    name: "Detail mode".into(),
                    def: "Off".into(),
                    category: String::new(),
                    item: vec![
                        bmz_render::skin::SkinPropertyItemDef { name: "Off".into(), op: 1 },
                        bmz_render::skin::SkinPropertyItemDef { name: "On".into(), op: 2 },
                    ],
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let paths =
            AppPaths::from_dirs("resources".into(), "data".into(), "cache".into(), "logs".into());
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 1600.0),
                )),
                ..Default::default()
            },
            |ui| {
                let actions = build_skin_panel(
                    ui,
                    &mut skin,
                    &meta,
                    &SkinCatalog::default(),
                    &paths,
                    &mut SkinUiPathCache::default(),
                    Localizer::new(AppLocale::En),
                );
                assert!(!actions.reload.any());
            },
        );
        let texts = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(texts.contains(&"runtime error"), "{texts:?}");
        assert!(texts.contains(&"Detail mode"), "{texts:?}");
        assert_eq!(skin.select_options["Detail mode"], "On");
    }

    #[test]
    fn editing_one_skin_does_not_initialize_other_slots() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Skin);
        SkinEditorState { slot: SkinSlot::Play7, ..Default::default() }.store(&ctx);
        let defs = SceneSkinDefs {
            property: vec![SkinPropertyDef {
                category: String::new(),
                name: "Lane".into(),
                def: "On".into(),
                item: vec![bmz_render::skin::SkinPropertyItemDef { name: "On".into(), op: 1 }],
            }],
            ..Default::default()
        };
        let meta = SkinConfigMeta { play7: defs.clone(), play14: defs, ..Default::default() };
        let mut skin = SkinConfig::default();
        let paths =
            AppPaths::from_dirs("resources".into(), "data".into(), "cache".into(), "logs".into());
        let mut reload = SkinReloadRequest::default();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            reload.union(
                build_skin_panel(
                    ui,
                    &mut skin,
                    &meta,
                    &SkinCatalog::default(),
                    &paths,
                    &mut SkinUiPathCache::default(),
                    Localizer::new(AppLocale::En),
                )
                .reload,
            );
        });
        assert_eq!(skin.play7_options.get("Lane").map(String::as_str), Some("On"));
        assert!(skin.play14_options.is_empty());
        assert!(reload.play7);
        assert!(!reload.play14);
    }

    #[test]
    fn skin_search_reuses_matches_and_keeps_original_row_indices() {
        let rows = ["first", "second", "third"];
        let empty = SkinEditorState::default().query();
        assert_eq!(empty.rows(&rows, |_| panic!("empty search")).iter().count(), 3);
        let query = SkinEditorState { search: "d".into(), ..Default::default() }.query();
        let calls = std::cell::Cell::new(0);
        let filtered = query.rows(&rows, |row| {
            calls.set(calls.get() + 1);
            query.matches(row)
        });
        assert!(filtered.any());
        assert_eq!(filtered.iter().map(|(i, _)| i).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(calls.get(), rows.len());
    }

    #[test]
    fn skin_search_is_case_insensitive_and_supports_japanese() {
        let mut editor = SkinEditorState { search: " lane ".into(), ..Default::default() };
        assert!(editor.query().matches("LANE Cover"));
        assert!(!editor.query().matches("Background"));
        editor.search = "判定".into();
        assert!(editor.query().matches("判定文字"));
        assert!(!editor.query().matches("背景"));
    }

    #[test]
    fn skin_numeric_editor_drags_clamps_and_resets_with_the_notes_anchor() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Skin);
        SkinEditorState { slot: SkinSlot::Play7, search: String::new() }.store(&ctx);
        let paths =
            AppPaths::from_dirs("resources".into(), "data".into(), "cache".into(), "logs".into());
        let document: SkinDocument = serde_json::from_value(serde_json::json!({
            "type": 0, "number": [{"name": "Line", "category": "Lane", "min": 5, "max": 24, "def": 12}]
        })).unwrap();
        let meta = SkinConfigMeta {
            play7: SceneSkinDefs::from_play_document(Some(&document)),
            ..Default::default()
        };
        let mut skin = SkinConfig::default();
        skin.numeric.entry(SkinSlot::Play7).or_default().notes_offset_center =
            NotesOffsetCenter::Top;
        let text = Localizer::new(AppLocale::En);
        let frame = |skin: &mut SkinConfig, events| {
            let mut reload = false;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 1800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let actions = build_skin_panel(
                        ui,
                        skin,
                        &meta,
                        &SkinCatalog::default(),
                        &paths,
                        &mut SkinUiPathCache::default(),
                        text,
                    );
                    reload |= actions.reload.play7;
                },
            );
            let labels: HashMap<_, _> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => {
                        Some((text.galley.job.text.clone(), text.pos + text.galley.size() * 0.5))
                    }
                    _ => None,
                })
                .collect();
            (labels, reload)
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (labels, _) = frame(&mut skin, vec![]);
        for label in ["Line", "Custom numbers", "Notes Offset Center", "Top"] {
            assert!(labels.contains_key(label), "missing {label}");
        }
        let start = labels["12"];
        let end = start + egui::vec2(80.0, 0.0);
        frame(&mut skin, vec![egui::Event::PointerMoved(start), button(start, true)]);
        let (_, changed) = frame(&mut skin, vec![egui::Event::PointerMoved(end)]);
        let (labels, _) = frame(&mut skin, vec![button(end, false)]);
        assert!(changed);
        assert_eq!(skin.numeric(SkinSlot::Play7).number["Line"], 24);
        let reset = labels[&text.text("skin-reset-defaults")];
        frame(&mut skin, vec![egui::Event::PointerMoved(reset), button(reset, true)]);
        assert!(frame(&mut skin, vec![button(reset, false)]).1);
        assert!(skin.numeric.is_empty());
        let (labels, _) = frame(&mut skin, vec![]);
        assert!(labels.contains_key("12") && labels.contains_key("Skin default"));
    }

    #[test]
    fn skin_editor_displays_options_files_and_offsets_together() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Skin);
        let paths =
            AppPaths::from_dirs("resources".into(), "data".into(), "cache".into(), "logs".into());
        let defs = SceneSkinDefs {
            property: vec![SkinPropertyDef {
                category: String::new(),
                name: "Lane".into(),
                def: "On".into(),
                item: vec![bmz_render::skin::SkinPropertyItemDef { name: "On".into(), op: 1 }],
            }],
            filepath: vec![SkinFilepathDef {
                category: String::new(),
                name: "Notes".into(),
                path: "notes/*.png".into(),
                def: String::new(),
            }],
            offset: vec![SkinOffsetDef {
                category: String::new(),
                name: "Judge".into(),
                id: 32,
                x: true,
                y: false,
                w: false,
                h: false,
                r: false,
                a: false,
            }],
            ..Default::default()
        };
        let meta = SkinConfigMeta { select: defs, ..Default::default() };
        let text = Localizer::new(AppLocale::En);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 1600.0),
                )),
                ..Default::default()
            },
            |ui| {
                build_skin_panel(
                    ui,
                    &mut SkinConfig::default(),
                    &meta,
                    &SkinCatalog::default(),
                    &paths,
                    &mut SkinUiPathCache::default(),
                    text,
                );
            },
        );
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect();
        for key in ["skin-options", "skin-file-selection", "skin-section-offsets"] {
            assert!(labels.contains(&text.text(key).as_str()), "missing skin section: {key}");
        }
    }

    #[test]
    fn compact_skin_editor_keeps_global_save_visible() {
        let ctx = egui::Context::default();
        SettingsNavigation::select(&ctx, SettingsPage::Skin);
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 360.0));
        let paths =
            AppPaths::from_dirs("resources".into(), "data".into(), "cache".into(), "logs".into());
        let mut skin = SkinConfig::default();
        let mut saw_save = false;
        for _ in 0..3 {
            let output = ctx.run_ui(
                egui::RawInput { screen_rect: Some(viewport), ..Default::default() },
                |ui| {
                    build_menu_window(
                        ui.ctx(),
                        &mut true,
                        "Default",
                        Localizer::new(AppLocale::En),
                        false,
                        |ui, _| {
                            build_skin_panel(
                                ui,
                                &mut skin,
                                &SkinConfigMeta::default(),
                                &SkinCatalog::default(),
                                &paths,
                                &mut SkinUiPathCache::default(),
                                Localizer::new(AppLocale::En),
                            );
                        },
                    );
                },
            );
            for shape in output.shapes {
                if let egui::Shape::Text(text) = shape.shape
                    && text.galley.job.text == "Changes are saved automatically."
                {
                    saw_save = true;
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    assert!(viewport.contains_rect(rect), "save outside viewport: {rect:?}");
                    assert!(shape.clip_rect.contains_rect(rect), "save clipped: {rect:?}");
                }
            }
        }
        assert!(saw_save);
    }

    #[test]
    fn build_skin_panel_skips_origin_check_off_skin_page_and_caches_it_on_skin_page() {
        let ctx = egui::Context::default();
        let paths =
            AppPaths::from_dirs("resources".into(), "data".into(), "cache".into(), "logs".into());
        let mut skin = SkinConfig::default();
        let mut path_cache = SkinUiPathCache::default();
        let text = Localizer::new(AppLocale::En);

        SettingsNavigation::select(&ctx, SettingsPage::Select);
        for _ in 0..3 {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                build_skin_panel(
                    ui,
                    &mut skin,
                    &SkinConfigMeta::default(),
                    &SkinCatalog::default(),
                    &paths,
                    &mut path_cache,
                    text,
                );
            });
        }
        assert_eq!(path_cache.bundled_origin_checks(), 0);

        SettingsNavigation::select(&ctx, SettingsPage::Skin);
        for _ in 0..3 {
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                build_skin_panel(
                    ui,
                    &mut skin,
                    &SkinConfigMeta::default(),
                    &SkinCatalog::default(),
                    &paths,
                    &mut path_cache,
                    text,
                );
            });
        }
        assert_eq!(path_cache.bundled_origin_checks(), 1);

        path_cache.clear();
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            build_skin_panel(
                ui,
                &mut skin,
                &SkinConfigMeta::default(),
                &SkinCatalog::default(),
                &paths,
                &mut path_cache,
                text,
            );
        });
        assert_eq!(path_cache.bundled_origin_checks(), 2);
    }
}
