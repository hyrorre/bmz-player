use super::*;

const PAGE_COUNT: usize = 22;
const MENU_WINDOW_ID: &str = "settings_workspace";

fn menu_collapse_id() -> egui::Id {
    egui::Id::new(MENU_WINDOW_ID).with("collapsing")
}

impl EguiLayer {
    #[cfg(all(test, windows))]
    pub(crate) fn open_import_tab_for_test(&mut self, replay: bool) {
        self.open_advanced_settings();
        let mut navigation = SettingsNavigation::load(&self.ctx);
        navigation.page = SettingsPage::Import;
        navigation.subpages[SettingsPage::Import as usize] = usize::from(replay);
        navigation.store(&self.ctx);
    }

    pub(crate) fn video_export_visible(&self) -> bool {
        self.visible
            && SettingsNavigation::load(&self.ctx).page == SettingsPage::VideoExport
            && egui::collapsing_header::CollapsingState::load(&self.ctx, menu_collapse_id())
                .is_none_or(|state| state.is_open())
    }
}

pub(super) fn open_menu_window(ctx: &egui::Context, visible: &mut bool) {
    PlayModeTab::reset(ctx);
    *visible = true;
    let id = menu_collapse_id();
    if let Some(mut collapse) = egui::collapsing_header::CollapsingState::load(ctx, id) {
        collapse.set_open(true);
        collapse.store(ctx);
        // Show the full page on the first frame, even after closing mid-animation.
        ctx.animate_bool_with_time(id, true, 0.0);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum SettingsPage {
    #[default]
    General,
    Profile,
    Audio,
    Video,
    InputDevices,
    KeyConfig,
    Play,
    Select,
    Skin,
    Library,
    Integration,
    Import,
    Tables,
    Ir,
    Licenses,
    Downloads,
    SongMerge,
    CourseEditor,
    RandomTrainer,
    VideoExport,
    Debug,
    /// 開発用の接続先を指定して起動したときだけ一覧に出す。
    Arena,
}

impl SettingsPage {
    pub(super) fn editable_during_play(self) -> bool {
        matches!(
            self,
            Self::General
                | Self::Audio
                | Self::Video
                | Self::Integration
                | Self::RandomTrainer
                | Self::Debug
        )
    }

    /// 設定ではなく、サイドバーの「ツール」欄に並べるページ。
    pub(super) fn is_tool(self) -> bool {
        matches!(
            self,
            Self::Downloads
                | Self::SongMerge
                | Self::CourseEditor
                | Self::RandomTrainer
                | Self::VideoExport
                | Self::Debug
                | Self::Arena
        )
    }

    /// 本文が自前のスクロール領域を持ち、ウィンドウ側の ScrollArea で包まないページ。
    fn owns_scroll(self) -> bool {
        matches!(self, Self::CourseEditor | Self::VideoExport | Self::Debug)
    }

    /// 入力をその場で保存するページ。コース作成は「保存」で保存し、
    /// 動画出力の入力は BMZ Player の終了まで保持するだけなので、自動保存の案内を出さない。
    fn saves_automatically(self) -> bool {
        !matches!(self, Self::CourseEditor | Self::VideoExport | Self::Arena)
    }

    const ALL: [Self; PAGE_COUNT] = [
        Self::General,
        Self::Profile,
        Self::Audio,
        Self::Video,
        Self::InputDevices,
        Self::KeyConfig,
        Self::Play,
        Self::Select,
        Self::Skin,
        Self::Library,
        Self::Tables,
        Self::Ir,
        Self::Integration,
        Self::Import,
        Self::Licenses,
        Self::Downloads,
        Self::SongMerge,
        Self::CourseEditor,
        Self::RandomTrainer,
        Self::VideoExport,
        Self::Arena,
        Self::Debug,
    ];

    fn label(self, text: Localizer) -> String {
        text.text(match self {
            Self::General => "settings-nav-general",
            Self::Profile => "settings-nav-profile",
            Self::Audio => "settings-nav-audio",
            Self::Video => "settings-nav-video",
            Self::InputDevices => "settings-input-title",
            Self::KeyConfig => "profile-key-config-title",
            Self::Play => "settings-nav-play",
            Self::Select => "settings-nav-select",
            Self::Skin => "settings-nav-skin",
            Self::Library => "settings-nav-library",
            Self::Integration => "settings-nav-integration",
            Self::Import => "settings-nav-import",
            Self::Tables => "settings-tables-title",
            Self::Ir => "profile-ir-title",
            Self::Licenses => "menu-licenses",
            Self::Downloads => "downloads-title",
            Self::SongMerge => "merge-title",
            Self::CourseEditor => "menu-course-editor",
            Self::RandomTrainer => "menu-random-trainer",
            Self::VideoExport => "chart-tools-export",
            Self::Arena => "settings-nav-arena",
            Self::Debug => "menu-debug",
        })
    }

    fn subpages(self) -> &'static [&'static str] {
        match self {
            Self::Import => &["settings-score-import-title", "settings-nav-replay-import"],
            _ => &[],
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct SettingsNavigation {
    pub(super) page: SettingsPage,
    /// アリーナのページを一覧に出すか。
    pub(super) arena: bool,
    subpages: [usize; PAGE_COUNT],
}

impl SettingsNavigation {
    pub(super) fn show_arena(ctx: &egui::Context, show: bool) {
        let mut navigation = Self::load(ctx);
        if navigation.arena != show {
            navigation.arena = show;
            navigation.store(ctx);
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct SettingsFeedback {
    dirty: std::collections::HashMap<SettingsPage, (bool, bool)>,
    error: Option<String>,
    last_change: f64,
    retry_after: f64,
    errors: [Option<String>; 2],
}

impl SettingsFeedback {
    fn load(ctx: &egui::Context) -> Self {
        ctx.data_mut(|data| data.get_temp(egui::Id::new("settings_feedback")).unwrap_or_default())
    }

    fn store(&self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("settings_feedback"), self.clone()));
    }

    pub(super) fn changed(ctx: &egui::Context, app: bool, profile: bool) {
        if !app && !profile {
            return;
        }
        let mut feedback = Self::load(ctx);
        let dirty = feedback.dirty.entry(SettingsNavigation::load(ctx).page).or_default();
        dirty.0 |= app;
        dirty.1 |= profile;
        feedback.last_change = ctx.input(|input| input.time);
        feedback.store(ctx);
    }

    #[cfg(test)]
    fn has_changes(&self, page: SettingsPage) -> bool {
        self.dirty.get(&page).is_some_and(|&(app, profile)| app || profile)
    }

    fn finish_save(&mut self, app: bool, result: Result<(), String>) {
        let index = usize::from(!app);
        match result {
            Ok(()) => {
                self.errors[index] = None;
                for dirty in self.dirty.values_mut() {
                    if app {
                        dirty.0 = false;
                    } else {
                        dirty.1 = false;
                    }
                }
            }
            Err(error) => self.errors[index] = Some(error),
        }
        self.error = self.errors.iter().flatten().next().cloned();
    }

    pub(super) fn autosave(ctx: &egui::Context, closed: bool) -> (bool, bool) {
        let mut feedback = Self::load(ctx);
        let now = ctx.input(|input| input.time);
        if now < feedback.retry_after || (!closed && now - feedback.last_change < 0.5) {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
            return (false, false);
        }
        let pending = feedback.dirty.values().fold((false, false), |a, b| (a.0 || b.0, a.1 || b.1));
        if pending.0 || pending.1 {
            feedback.retry_after = now + 5.0;
            feedback.store(ctx);
        }
        pending
    }

    pub(super) fn has_pending(ctx: &egui::Context) -> bool {
        Self::load(ctx).dirty.values().any(|&(app, profile)| app || profile)
    }

    pub(super) fn profile_changed(ctx: &egui::Context, profile_id: &str) {
        let id = egui::Id::new("settings_feedback_profile");
        let changed = ctx.data_mut(|data| {
            let previous = data.get_temp::<String>(id);
            data.insert_temp(id, profile_id.to_owned());
            previous.as_deref() != Some(profile_id)
        });
        if changed {
            Self::default().store(ctx);
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct SettingsDiff {
    pub(super) app: bool,
    pub(super) obs: bool,
    pub(super) profile: bool,
    pub(super) table_sources: bool,
}

/// 設定タブ描画前後の変更検知を、毎フレームの JSON 変換や不要な複製なしで行う。
#[derive(Default)]
pub(super) struct SettingsDiffTracker {
    app: Option<AppConfig>,
    profile: Option<ProfileConfig>,
    #[cfg(test)]
    clone_count: usize,
}

impl SettingsDiffTracker {
    pub(super) fn clear(&mut self) {
        self.app = None;
        self.profile = None;
    }

    pub(super) fn sync_before(&mut self, app: &AppConfig, profile: &ProfileConfig) {
        match &mut self.app {
            Some(cached) => {
                if !cached.persisted_eq(app) {
                    cached.clone_from(app);
                    #[cfg(test)]
                    {
                        self.clone_count += 1;
                    }
                }
            }
            None => {
                self.app = Some(app.clone());
                #[cfg(test)]
                {
                    self.clone_count += 1;
                }
            }
        }
        match &mut self.profile {
            Some(cached) => {
                if !cached.persisted_eq(profile) {
                    cached.clone_from(profile);
                    #[cfg(test)]
                    {
                        self.clone_count += 1;
                    }
                }
            }
            None => {
                self.profile = Some(profile.clone());
                #[cfg(test)]
                {
                    self.clone_count += 1;
                }
            }
        }
    }

    pub(super) fn finish(&mut self, app: &AppConfig, profile: &ProfileConfig) -> SettingsDiff {
        let (app_changed, obs_changed, table_sources_changed) = match &mut self.app {
            Some(before) => {
                let app_changed = !before.persisted_eq(app);
                let obs_changed = app_changed && before.obs != app.obs;
                let table_sources_changed =
                    app_changed && before.tables.sources != app.tables.sources;
                if app_changed {
                    before.clone_from(app);
                    #[cfg(test)]
                    {
                        self.clone_count += 1;
                    }
                }
                (app_changed, obs_changed, table_sources_changed)
            }
            None => (false, false, false),
        };
        let profile_changed = match &mut self.profile {
            Some(before) => {
                let changed = !before.persisted_eq(profile);
                if changed {
                    before.clone_from(profile);
                    #[cfg(test)]
                    {
                        self.clone_count += 1;
                    }
                }
                changed
            }
            None => false,
        };
        SettingsDiff {
            app: app_changed,
            obs: obs_changed,
            profile: profile_changed,
            table_sources: table_sources_changed,
        }
    }

    #[cfg(test)]
    pub(super) fn clone_count(&self) -> usize {
        self.clone_count
    }
}

impl EguiLayer {
    /// 成功した保存先の保留状態を消し、失敗した保存先は再試行できるよう保持する。
    pub(crate) fn settings_save_finished(&mut self, app: bool, result: Result<(), String>) {
        if !app && result.is_ok() {
            self.profile_manager.summaries.invalidate();
        }
        let mut feedback = SettingsFeedback::load(&self.ctx);
        feedback.finish_save(app, result);
        if feedback.error.is_none() {
            feedback.retry_after = 0.0;
        }
        feedback.store(&self.ctx);
    }
}

impl SettingsNavigation {
    pub(super) fn load(ctx: &egui::Context) -> Self {
        ctx.data_mut(|data| data.get_temp(egui::Id::new("settings_navigation")).unwrap_or_default())
    }

    pub(super) fn store(&self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("settings_navigation"), self.clone()));
    }

    pub(super) fn select(ctx: &egui::Context, page: SettingsPage) {
        let mut state = Self::load(ctx);
        state.page = page;
        state.store(ctx);
    }

    fn subpage(&self) -> usize {
        self.subpages[self.page as usize]
    }

    pub(super) fn score_import_selected(&self) -> bool {
        self.page == SettingsPage::Import && self.subpage() == 0
    }

    pub(super) fn accepts_key_capture(&self) -> bool {
        self.page == SettingsPage::KeyConfig
    }
}

/// 設定セクションを選択中のページにだけ描画する。非表示のセクションは実行しない。
/// ID は翻訳された見出しに依存せず、既存の widget namespace を維持する。
pub(super) struct SettingsSection {
    page: SettingsPage,
    subpage: usize,
    title: String,
    scope: String,
    id: egui::Id,
}

impl SettingsSection {
    pub(super) fn new(page: SettingsPage, title: impl Into<String>) -> Self {
        Self {
            page,
            subpage: 0,
            title: title.into(),
            scope: String::new(),
            id: egui::Id::new(page),
        }
    }

    pub(super) fn scope(mut self, scope: String) -> Self {
        self.scope = scope;
        self
    }

    pub(super) fn id_salt(mut self, id: impl std::hash::Hash) -> Self {
        self.id = egui::Id::new(id);
        self
    }

    pub(super) fn subpage(mut self, subpage: usize) -> Self {
        self.subpage = subpage;
        self
    }

    pub(super) fn show(&self, ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
        let state = SettingsNavigation::load(ui.ctx());
        if state.page != self.page || state.subpage() != self.subpage {
            return;
        }
        ui.push_id(self.id, |ui| {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.strong(&self.title);
                ui.weak(&self.scope);
            });
            ui.separator();
            contents(ui);
            ui.add_space(12.0);
        });
    }
}

/// F1 の「BMZ メニュー」。設定ページとツールページを1つのウィンドウにまとめ、
/// 自動保存の状態とナビゲーションをスクロール領域の外に配置する。
pub(super) fn build_menu_window(
    ctx: &egui::Context,
    open: &mut bool,
    profile_name: &str,
    text: Localizer,
    course_stage_result: bool,
    contents: impl FnOnce(&mut egui::Ui, SettingsPage),
) -> bool {
    let window = localized_sized_panel_window(
        MENU_WINDOW_ID,
        tr!(text, "menu-title"),
        ctx,
        open,
        900.0,
        650.0,
        egui::pos2(220.0, 32.0),
    )
    .collapsible(true);
    window.show(ctx, |ui| {
        ui.label(format!("{}: {profile_name}", tr!(text, "settings-nav-profile")));
        ui.separator();
        let mut navigation = SettingsNavigation::load(ctx);
        if !navigation.arena && navigation.page == SettingsPage::Arena {
            navigation.page = SettingsPage::General;
        }
        let arena = navigation.arena;
        let listed = |page: SettingsPage| arena || page != SettingsPage::Arena;
        let body_height = (ui.available_height() - 60.0).max(40.0);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), body_height),
            egui::Layout::left_to_right(egui::Align::Min),
            |ui| {
                // 狭い画面ではカテゴリ選択を本文上部の ComboBox に移す。
                let compact = ui.available_width() < 640.0;
                if !compact {
                    ui.allocate_ui_with_layout(
                        egui::vec2(170.0, body_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("settings_sidebar")
                                .max_height((body_height - 64.0).max(0.0))
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.set_width(160.0);
                                    for page in SettingsPage::ALL {
                                        if page == SettingsPage::Licenses || page.is_tool() {
                                            continue;
                                        }
                                        let label = page.label(text);
                                        ui.selectable_value(&mut navigation.page, page, label);
                                    }
                                    ui.separator();
                                    ui.weak(tr!(text, "menu-tools"));
                                    for page in SettingsPage::ALL {
                                        if page.is_tool() && listed(page) {
                                            let label = page.label(text);
                                            ui.selectable_value(&mut navigation.page, page, label);
                                        }
                                    }
                                });
                            ui.separator();
                            build_manual_button(ui, text);
                            ui.selectable_value(
                                &mut navigation.page,
                                SettingsPage::Licenses,
                                SettingsPage::Licenses.label(text),
                            );
                        },
                    );
                    ui.separator();
                }
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), body_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        if compact {
                            ui.horizontal_wrapped(|ui| {
                                egui::ComboBox::from_id_salt("settings_category")
                                    .selected_text(navigation.page.label(text))
                                    .show_ui(ui, |ui| {
                                        for page in
                                            SettingsPage::ALL.into_iter().filter(|p| listed(*p))
                                        {
                                            ui.selectable_value(
                                                &mut navigation.page,
                                                page,
                                                page.label(text),
                                            );
                                        }
                                    });
                                build_manual_button(ui, text);
                            });
                        } else {
                            ui.heading(navigation.page.label(text));
                        }
                        let subpages = navigation.page.subpages();
                        if !subpages.is_empty() {
                            let subpage = &mut navigation.subpages[navigation.page as usize];
                            egui::ComboBox::from_id_salt(("settings_subpage", navigation.page))
                                .selected_text(text.text(subpages[*subpage]))
                                .show_ui(ui, |ui| {
                                    for (index, key) in subpages.iter().enumerate() {
                                        ui.selectable_value(subpage, index, text.text(key));
                                    }
                                });
                        }
                        navigation.store(ctx);
                        // スクロール領域自身はページ間で同じ矩形・同じ ID を
                        // 保持する。ページごとの差分は内側の名前空間へ閉じ込め、
                        // スクロール領域そのものの ID 変更診断を発生させない。
                        let content_id =
                            ("settings_content_body", navigation.page, navigation.subpage());
                        let contents = |ui: &mut egui::Ui| {
                            if course_stage_result && navigation.page != SettingsPage::Debug {
                                ui.label(tr!(text, "settings-disabled-during-course-stage-result"));
                            } else {
                                contents(ui, navigation.page);
                            }
                        };
                        let owns_scroll = navigation.page.owns_scroll()
                            || (navigation.page == SettingsPage::Skin
                                && ui.available_height() >= 380.0);
                        if owns_scroll {
                            ui.push_id(content_id, contents);
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("settings_content")
                                .auto_shrink([false, false])
                                .max_height(ui.available_height())
                                .show(ui, |ui| {
                                    ui.push_id(content_id, contents);
                                });
                        }
                    },
                );
            },
        );
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            let feedback = SettingsFeedback::load(ctx);
            if let Some(error) = &feedback.error {
                ui.colored_label(egui::Color32::LIGHT_RED, tr!(text, "settings-save-failed"))
                    .on_hover_text(error);
            } else if navigation.page.saves_automatically() {
                ui.small(tr!(text, "settings-autosave-help"));
            }
        });
    });
    // egui still paints the body while closing. The title bar updates this state
    // before show returns, so input capture can end on the actual click.
    *open
        && egui::collapsing_header::CollapsingState::load(ctx, menu_collapse_id())
            .is_some_and(|state| state.is_open())
}

fn build_manual_button(ui: &mut egui::Ui, text: Localizer) {
    manual_link_button(
        ui,
        text,
        tr!(text, "menu-open-manual"),
        manual_url(text.locale()),
        "bmz_menu_manual_open_error",
    );
}

/// マニュアルのページをブラウザーで開くボタン。開けなかった理由をボタンの後ろに出す。
pub(super) fn manual_link_button(
    ui: &mut egui::Ui,
    text: Localizer,
    label: String,
    url: String,
    error_id: &str,
) {
    let error_id = egui::Id::new(error_id);
    if ui.button(label).on_hover_text(&url).clicked() {
        let error = crate::song_download::open_browser_urls(std::slice::from_ref(&url))
            .err()
            .map(|error| format!("{error:#}"));
        if let Some(error) = &error {
            tracing::warn!(%error, %url, "failed to open manual");
        }
        ui.data_mut(|data| data.insert_temp(error_id, error));
    }
    if let Some(error) = ui.data(|data| data.get_temp::<Option<String>>(error_id)).flatten() {
        ui.colored_label(
            egui::Color32::LIGHT_RED,
            tr!(text, "menu-manual-open-failed", "error" => error),
        );
    }
}

pub(super) fn setting_help(
    ui: &mut egui::Ui,
    text: Localizer,
    setting_label: &str,
    description_key: &str,
) {
    setting_help_with(ui, text, setting_label, |ui| {
        ui.add(egui::Label::new(text.text(description_key)).wrap());
    });
}

/// The ⓘ button of [`setting_help`] with a description drawn by the caller.
pub(super) fn setting_help_with(
    ui: &mut egui::Ui,
    text: Localizer,
    setting_label: &str,
    description: impl Fn(&mut egui::Ui),
) {
    let font = egui::FontSelection::Default
        .resolve_with_fallback(ui.style(), egui::TextStyle::Button.into());
    let icon = if ui.fonts_mut(|fonts| fonts.has_glyph(&font, 'ⓘ')) { "ⓘ" } else { "[i]" };
    let button = ui.small_button(icon);
    let mut args = FluentArgs::new();
    args.set("setting", setting_label);
    let accessible_label = text.format("settings-open-item-help", &args);
    button.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, button.enabled(), &accessible_label)
    });
    let show_description = |ui: &mut egui::Ui| {
        ui.set_max_width(320.0);
        description(ui);
    };
    let popup = egui::Popup::from_toggle_button_response(&button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(show_description);
    if popup.is_none() {
        button.on_hover_ui(show_description);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_help_shows_description_while_hovered() {
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let key = "profile-play-session-mode-help";
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 480.0));
        let frame = |time, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    time: Some(time),
                    screen_rect: Some(viewport),
                    ..Default::default()
                },
                |ui| setting_help(ui, text, "Session mode", key),
            )
        };
        let initial = frame(0.0, Vec::new());
        let icon = initial
            .shapes
            .iter()
            .find_map(|shape| {
                if let egui::Shape::Text(label) = &shape.shape
                    && matches!(label.galley.text(), "ⓘ" | "[i]")
                {
                    return Some(label.pos + label.galley.rect.center().to_vec2());
                }
                None
            })
            .expect("help icon");
        let description = text.text(key);
        let has_tooltip = |output: &egui::FullOutput| {
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(label) if label.galley.text() == description)
            })
        };

        assert!(!has_tooltip(&initial));
        let _ = frame(0.1, vec![egui::Event::PointerMoved(icon)]);
        let _ = frame(1.0, Vec::new());
        assert!(has_tooltip(&frame(2.0, Vec::new())));
        assert!(!egui::Popup::is_any_open(&ctx));
        assert!(!has_tooltip(&frame(3.0, vec![egui::Event::PointerMoved(viewport.max)])));
    }

    #[test]
    fn setting_help_opens_with_keyboard_and_escape_keeps_the_bmz_menu_open() {
        use crate::ui::runtime::{MenuEscape, menu_escape_action};

        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let frame = |events| {
            let _ = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                setting_help(ui, text, "Session mode", "profile-play-session-mode-help");
            });
        };
        let press = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };

        frame(Vec::new());
        assert!(!egui::Popup::is_any_open(&ctx));
        frame(vec![press(egui::Key::Tab)]);
        frame(vec![press(egui::Key::Enter)]);
        assert!(egui::Popup::is_any_open(&ctx));
        // Escape arrives before the next egui pass, just after the popup opened.
        assert!(!ctx.any_popup_open());
        let action = menu_escape_action(&ctx, true, false);
        assert_eq!(action, MenuEscape::KeptForPopup);
        assert!(action.handled());
        frame(vec![press(egui::Key::Escape)]);
        assert!(!egui::Popup::is_any_open(&ctx));
    }

    #[test]
    fn autosave_debounces_changes_flushes_on_close_and_retries_failures() {
        let ctx = egui::Context::default();
        let frame = |time: f64, changed: (bool, bool), closed: bool| {
            let mut pending = (false, false);
            let _ = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| {
                SettingsFeedback::changed(ui.ctx(), changed.0, changed.1);
                pending = SettingsFeedback::autosave(ui.ctx(), closed);
            });
            pending
        };
        assert_eq!(frame(0.0, (true, false), false), (false, false));
        assert!(SettingsFeedback::has_pending(&ctx));
        assert_eq!(frame(0.3, (false, true), false), (false, false));
        assert_eq!(frame(0.7, (false, false), false), (false, false));
        assert_eq!(frame(0.9, (false, false), false), (true, true));
        let mut feedback = SettingsFeedback::load(&ctx);
        feedback.finish_save(true, Err("Disk full".into()));
        feedback.finish_save(false, Ok(()));
        feedback.store(&ctx);
        assert_eq!(frame(1.0, (false, false), true), (false, false));
        assert_eq!(frame(6.0, (false, false), false), (true, false));
        SettingsFeedback::default().store(&ctx);
        assert_eq!(frame(7.0, (false, true), true), (false, true));
        let mut feedback = SettingsFeedback::load(&ctx);
        feedback.finish_save(false, Ok(()));
        feedback.store(&ctx);
        assert_eq!(frame(13.0, (false, false), false), (false, false));
        assert!(!SettingsFeedback::has_pending(&ctx));
    }

    #[test]
    fn failed_save_keeps_changes_when_the_other_config_saves_successfully() {
        let mut feedback = SettingsFeedback::default();
        feedback.dirty.insert(SettingsPage::Audio, (true, true));
        feedback.finish_save(true, Err("Disk full".into()));
        feedback.finish_save(false, Ok(()));
        assert_eq!(feedback.dirty[&SettingsPage::Audio], (true, false));
        assert_eq!(feedback.error.as_deref(), Some("Disk full"));
        assert!(feedback.has_changes(SettingsPage::Audio));
        feedback.finish_save(true, Ok(()));
        assert!(!feedback.has_changes(SettingsPage::Audio));
        assert!(feedback.error.is_none());
    }

    #[test]
    fn hidden_sections_do_not_run_and_subpage_selection_survives_navigation() {
        let ctx = egui::Context::default();
        let navigation = SettingsNavigation { page: SettingsPage::KeyConfig, ..Default::default() };
        navigation.store(&ctx);
        assert!(navigation.accepts_key_capture());
        SettingsNavigation::select(&ctx, SettingsPage::Audio);
        assert!(!SettingsNavigation::load(&ctx).accepts_key_capture());
        SettingsNavigation::select(&ctx, SettingsPage::KeyConfig);
        assert!(SettingsNavigation::load(&ctx).accepts_key_capture());
        let mut visible = false;
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            SettingsSection::new(SettingsPage::Audio, "hidden")
                .show(ui, |_| panic!("hidden section ran"));
            SettingsSection::new(SettingsPage::InputDevices, "devices")
                .show(ui, |_| panic!("wrong subpage ran"));
            SettingsSection::new(SettingsPage::KeyConfig, "bindings").show(ui, |_| visible = true);
        });
        assert!(visible);
    }

    #[test]
    fn course_stage_result_locks_menu_pages_until_the_course_result() {
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let mut open = true;
        let mut render = |page, course_stage_result| {
            SettingsNavigation::select(&ctx, page);
            let mut built = false;
            let _ = ctx.run_ui(
                egui::RawInput { screen_rect: Some(screen_rect), ..Default::default() },
                |_| {
                    build_menu_window(
                        &ctx,
                        &mut open,
                        "Test",
                        text,
                        course_stage_result,
                        |_, page| {
                            assert_eq!(page, SettingsNavigation::load(&ctx).page);
                            built = true;
                        },
                    );
                },
            );
            assert!(open);
            built
        };

        assert!(render(SettingsPage::Play, false));
        for page in SettingsPage::ALL {
            assert_eq!(render(page, true), page == SettingsPage::Debug, "{page:?}");
        }
        assert!(render(SettingsPage::Play, false));
    }

    #[test]
    fn settings_window_keeps_autosave_status_inside_viewport_with_long_content() {
        for size in [egui::vec2(480.0, 480.0), egui::vec2(1280.0, 800.0)] {
            let ctx = egui::Context::default();
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut saw_save_button = false;
            for _ in 0..3 {
                let output = ctx.run_ui(
                    egui::RawInput { screen_rect: Some(rect), ..Default::default() },
                    |ui| {
                        build_menu_window(
                            ui.ctx(),
                            &mut true,
                            "Test",
                            Localizer::new(AppLocale::En),
                            false,
                            |ui, _| {
                                for _ in 0..100 {
                                    ui.label("A setting with explanatory text");
                                }
                            },
                        );
                    },
                );
                let save = output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if text.galley.job.text == "Changes are saved automatically." =>
                    {
                        Some((shape.clip_rect, text.galley.rect.translate(text.pos.to_vec2())))
                    }
                    _ => None,
                });
                // Window の初回 sizing pass には描画がないことがある。
                if let Some((clip, button)) = save {
                    saw_save_button = true;
                    assert!(rect.contains_rect(button), "save button outside viewport: {button:?}");
                    assert!(clip.contains_rect(button), "save button clipped: {button:?}");
                }
            }
            assert!(saw_save_button, "save button was not rendered");
            let window =
                ctx.memory(|memory| memory.area_rect(egui::Id::new("settings_workspace"))).unwrap();
            assert!(rect.contains_rect(window), "window outside viewport: {window:?}");
        }
    }

    #[test]
    fn tool_pages_follow_settings_and_manual_sits_above_licenses() {
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let keys = [
            "settings-nav-general",
            "settings-nav-import",
            "menu-tools",
            "downloads-title",
            "menu-debug",
            "menu-open-manual",
            "menu-licenses",
        ];
        let mut tops = [None; 7];
        for _ in 0..3 {
            let output = ctx.run_ui(
                egui::RawInput { screen_rect: Some(rect), ..Default::default() },
                |ui| {
                    build_menu_window(ui.ctx(), &mut true, "Default", text, false, |_, _| {});
                },
            );
            for shape in output.shapes {
                if let egui::Shape::Text(label) = shape.shape
                    && let Some(index) =
                        keys.iter().position(|key| label.galley.job.text == text.text(key))
                {
                    tops[index] = Some(label.pos.y);
                }
            }
        }
        let tops = tops.map(|top| top.expect("sidebar entry is visible"));
        assert!(
            tops.windows(2).all(|pair| pair[0] < pair[1]),
            "unexpected sidebar order: {tops:?}"
        );
    }

    #[test]
    fn ir_and_integration_pages_stack_sections_without_subpages() {
        // 送信キューは IR 設定の下、Discord / OBS / スクリーンショットは縦に並べる。
        for page in [SettingsPage::Ir, SettingsPage::Integration] {
            assert!(page.subpages().is_empty(), "{page:?} should not have a subpage picker");
            assert!(!page.owns_scroll(), "{page:?} should scroll as one page");
        }
    }

    #[test]
    fn license_navigation_stays_at_the_bottom_of_the_sidebar() {
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let mut license_rect = None;
        let mut save_rect = None;
        for _ in 0..3 {
            let output = ctx.run_ui(
                egui::RawInput { screen_rect: Some(rect), ..Default::default() },
                |ui| {
                    build_menu_window(ui.ctx(), &mut true, "Default", text, false, |_, _| {});
                },
            );
            for shape in output.shapes {
                if let egui::Shape::Text(label) = shape.shape {
                    let rect = label.galley.rect.translate(label.pos.to_vec2());
                    if label.galley.job.text == text.text("menu-licenses") {
                        license_rect = Some(rect);
                    }
                    if label.galley.job.text == text.text("settings-autosave-help") {
                        save_rect = Some(rect);
                    }
                }
            }
        }
        let license = license_rect.expect("license navigation is visible");
        let save = save_rect.expect("save button is visible");
        assert!(license.top() > 400.0, "license should be pinned below the category list");
        assert!(license.bottom() < save.top(), "license should be above the footer");
    }

    #[test]
    fn title_bar_button_collapses_and_restores_the_menu_page() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let text = Localizer::new(AppLocale::En);
        let id = egui::Id::new("settings_workspace");
        SettingsNavigation::select(&ctx, SettingsPage::KeyConfig);
        let mut open = true;
        let mut frame = |time, events| {
            let mut page = None;
            let mut expanded = false;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    expanded =
                        build_menu_window(ui.ctx(), &mut open, "Default", text, false, |_, p| {
                            page = Some(p);
                        });
                },
            );
            assert!(open, "the collapse button must leave the menu open");
            (expanded, page)
        };
        for time in [0.0, 0.02, 0.04] {
            assert_eq!(frame(time, Vec::new()), (true, Some(SettingsPage::KeyConfig)));
        }
        let window = ctx.memory(|memory| memory.area_rect(id)).unwrap();
        let button = window.min + egui::vec2(14.0, 14.0);
        let click = |pressed| egui::Event::PointerButton {
            pos: button,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(0.06, vec![egui::Event::PointerMoved(button), click(true)]);
        assert_eq!(frame(0.08, vec![click(false)]), (false, Some(SettingsPage::KeyConfig)));
        frame(0.10, Vec::new());
        assert_eq!(frame(0.30, Vec::new()), (false, None));
        let collapsed = ctx.memory(|memory| memory.area_rect(id)).unwrap();
        assert!(!collapsed.contains(window.center()));

        frame(0.32, vec![click(true)]);
        assert!(frame(0.34, vec![click(false)]).0);
        frame(0.36, Vec::new());
        assert_eq!(frame(0.54, Vec::new()), (true, Some(SettingsPage::KeyConfig)));
    }

    #[test]
    fn opening_settings_while_the_menu_is_collapsed_shows_the_page_immediately() {
        assert_opening_collapsed_menu_shows_page(false);
    }

    #[test]
    fn reopening_a_menu_closed_while_collapsed_shows_the_saved_page_immediately() {
        assert_opening_collapsed_menu_shows_page(true);
    }

    fn assert_opening_collapsed_menu_shows_page(close_first: bool) {
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let id = egui::Id::new(MENU_WINDOW_ID);
        SettingsNavigation::select(&ctx, SettingsPage::KeyConfig);
        let collapsed = egui::collapsing_header::CollapsingState::load_with_default_open(
            &ctx,
            menu_collapse_id(),
            false,
        );
        collapsed.store(&ctx);
        let mut open = true;
        let frame = |open: &mut bool, events| {
            let mut page = None;
            let mut expanded = false;
            let _ = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    expanded = build_menu_window(ui.ctx(), open, "Default", text, false, |_, p| {
                        page = Some(p)
                    });
                },
            );
            (expanded, page)
        };

        for _ in 0..3 {
            assert_eq!(frame(&mut open, vec![]), (false, None));
        }
        let title = ctx.memory(|memory| memory.area_rect(id)).unwrap();
        assert!(open);
        if close_first {
            let button = title.right_top() + egui::vec2(-14.0, 14.0);
            let click = |pressed| egui::Event::PointerButton {
                pos: button,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(&mut open, vec![egui::Event::PointerMoved(button), click(true)]);
            frame(&mut open, vec![click(false)]);
            assert!(!open);
        }

        open_menu_window(&ctx, &mut open);
        assert_eq!(frame(&mut open, vec![]), (true, Some(SettingsPage::KeyConfig)));
        let reopened = ctx.memory(|memory| memory.area_rect(id)).unwrap();
        assert!(reopened.height() > title.height() + 100.0);
    }

    #[test]
    fn switching_settings_pages_scopes_content_widget_ids() {
        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let text = Localizer::new(AppLocale::En);
        let mut open = true;
        let render = |ctx: &egui::Context, open: &mut bool| {
            ctx.run_ui(egui::RawInput { screen_rect: Some(rect), ..Default::default() }, |_| {
                build_menu_window(ctx, open, "Default", text, false, |ui, _| {
                    let rect = ui.available_rect_before_wrap();
                    let _ = ui.interact(
                        egui::Rect::from_min_size(rect.min, egui::vec2(200.0, 22.0)),
                        // 各ページの本文は同じウィジェット ID を使う。本文の親 ID
                        // がページ単位で分離されていれば、ページ切り替え時に
                        // egui の「矩形の ID 変更」診断は発生しない。
                        egui::Id::new("settings-page-first-widget"),
                        egui::Sense::click(),
                    );
                });
            })
        };
        for page in [
            SettingsPage::Library,
            SettingsPage::Tables,
            SettingsPage::Ir,
            SettingsPage::Library,
            SettingsPage::KeyConfig,
            SettingsPage::Downloads,
            SettingsPage::SongMerge,
            SettingsPage::CourseEditor,
            SettingsPage::RandomTrainer,
            SettingsPage::Debug,
        ] {
            SettingsNavigation::select(&ctx, page);
            let output = render(&ctx, &mut open);
            let red_rects = output
                .shapes
                .iter()
                .filter(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) => {
                        rect.fill == egui::Color32::TRANSPARENT
                            && rect.stroke.color == egui::Color32::RED
                            && rect.stroke.width == 2.0
                    }
                    _ => false,
                })
                .count();
            assert_eq!(red_rects, 0, "unexpected diagnostic red rectangles on {page:?}");
        }
    }

    #[test]
    fn e3_only_edit_requests_profile_save_and_survives_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.toml");
        let app = AppConfig::default();
        let mut profile = ProfileConfig::new_default("default", "Default", 1);
        let mut tracker = SettingsDiffTracker::default();
        for enabled in [true, false] {
            tracker.sync_before(&app, &profile);
            profile.play.pre_start_e3_quick_retry = enabled;
            assert_eq!(
                tracker.finish(&app, &profile),
                SettingsDiff { profile: true, ..Default::default() }
            );
            crate::config::save::save_profile_config(&path, &profile).unwrap();
            profile = crate::config::load::load_profile_config(&path).unwrap();
            assert_eq!(profile.play.pre_start_e3_quick_retry, enabled);
        }
    }

    #[test]
    fn settings_diff_tracker_avoids_cloning_unchanged_frames_and_matches_persisted_fields() {
        let mut tracker = SettingsDiffTracker::default();
        let mut app = AppConfig::default();
        let mut profile = ProfileConfig::new_default("default", "Default", 1);

        // Initial frame clones both configs once.
        tracker.sync_before(&app, &profile);
        assert_eq!(tracker.finish(&app, &profile), SettingsDiff::default());
        assert_eq!(tracker.clone_count(), 2);

        // Unchanged frames neither report diffs nor allocate clones.
        for _ in 0..5 {
            tracker.sync_before(&app, &profile);
            assert_eq!(tracker.finish(&app, &profile), SettingsDiff::default());
        }
        assert_eq!(tracker.clone_count(), 2);

        // Non-persisted fields are ignored just like serde_json::to_value.
        tracker.sync_before(&app, &profile);
        app.input.gamepad_slot_runtime_device_ids = [Some(42), None];
        app.downloads.legacy_save_dir = "legacy".into();
        profile.active_play_mode = bmz_core::key_mode::InputKeyMode::K14;
        profile.input.analog_scratch_timeout_ms = 999;
        profile.skin.legacy_offsets.push(SkinOffsetConfig::default());
        profile.ui.language = "ja-JP".into();
        let mut canonical_profile = profile.clone();
        canonical_profile.ui.language = "ja".into();
        assert!(profile.persisted_eq(&canonical_profile));
        assert_eq!(
            serde_json::to_value(&profile).unwrap(),
            serde_json::to_value(&canonical_profile).unwrap()
        );
        // Reset language so only skipped fields differ from the snapshot.
        profile.ui.language = AppLocale::system_default().code().to_owned();
        assert_eq!(tracker.finish(&app, &profile), SettingsDiff::default());
        assert_eq!(tracker.clone_count(), 2);

        // External changes before sync_before do not trigger UI diff.
        app.select.scroll_duration_low_ms = 250;
        tracker.sync_before(&app, &profile);
        assert_eq!(tracker.finish(&app, &profile), SettingsDiff::default());
        assert_eq!(tracker.clone_count(), 3);

        // Non-OBS app change sets app=true, obs=false.
        tracker.sync_before(&app, &profile);
        app.select.scroll_duration_high_ms = 30;
        assert_eq!(
            tracker.finish(&app, &profile),
            SettingsDiff { app: true, ..Default::default() }
        );

        // OBS change sets app=true and obs=true.
        tracker.sync_before(&app, &profile);
        app.obs.enabled = !app.obs.enabled;
        assert_eq!(
            tracker.finish(&app, &profile),
            SettingsDiff { app: true, obs: true, ..Default::default() }
        );

        // Profile change sets profile=true.
        tracker.sync_before(&app, &profile);
        profile.select.random_select = true;
        assert_eq!(
            tracker.finish(&app, &profile),
            SettingsDiff { profile: true, ..Default::default() }
        );

        tracker.sync_before(&app, &profile);
        app.tables.sources.swap(0, 1);
        assert_eq!(
            tracker.finish(&app, &profile),
            SettingsDiff { app: true, table_sources: true, ..Default::default() }
        );
        assert_eq!(tracker.finish(&app, &profile), SettingsDiff::default());

        // NaN floats remain stable across unchanged frames.
        profile.lane.classic_hispeed_step = f32::NAN;
        profile.normalize_play_mode_configs();
        let steps = profile.play_mode.get_mut("9k").unwrap().adjustments.as_mut().unwrap();
        steps.hispeed_change_ratio = f32::NAN;
        steps.floating_hispeed_step = f32::NAN;
        profile.lane.hispeed = f32::NAN;
        profile.play.assist.scroll_rate = f64::NAN;
        tracker.sync_before(&app, &profile);
        assert_eq!(tracker.finish(&app, &profile), SettingsDiff::default());
        let clones_after_nan_sync = tracker.clone_count();
        tracker.sync_before(&app, &profile);
        assert_eq!(tracker.finish(&app, &profile), SettingsDiff::default());
        assert_eq!(tracker.clone_count(), clones_after_nan_sync);
        profile
            .play_mode
            .get_mut("9k")
            .unwrap()
            .adjustments
            .as_mut()
            .unwrap()
            .hispeed_change_ratio = 0.25;
        assert!(tracker.finish(&app, &profile).profile);
    }
}
