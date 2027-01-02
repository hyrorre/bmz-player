/// スキンが宣言する設定可能項目の定義 (1 シーン分)。
///
/// renderer が保持する `SkinDocument` から複製して egui パネルへ渡す。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkinReloadRequest {
    pub select: bool,
    pub decide: bool,
    pub result: bool,
    pub course_result: bool,
    pub play4: bool,
    pub play5: bool,
    pub play6: bool,
    pub play7: bool,
    pub play8: bool,
    pub play9: bool,
    pub play10: bool,
    pub play14: bool,
    pub play24: bool,
    pub play48: bool,
    pub offsets: bool,
}

impl SkinReloadRequest {
    pub fn any_reload(self) -> bool {
        self.select
            || self.decide
            || self.result
            || self.course_result
            || self.play4
            || self.play5
            || self.play6
            || self.play7
            || self.play8
            || self.play9
            || self.play10
            || self.play14
            || self.play24
            || self.play48
    }

    pub fn any(self) -> bool {
        self.any_reload() || self.offsets
    }

    pub fn union(&mut self, other: Self) {
        self.select |= other.select;
        self.decide |= other.decide;
        self.result |= other.result;
        self.course_result |= other.course_result;
        self.play4 |= other.play4;
        self.play5 |= other.play5;
        self.play6 |= other.play6;
        self.play7 |= other.play7;
        self.play8 |= other.play8;
        self.play9 |= other.play9;
        self.play10 |= other.play10;
        self.play14 |= other.play14;
        self.play24 |= other.play24;
        self.play48 |= other.play48;
        self.offsets |= other.offsets;
    }
}

#[derive(Clone, Default)]
pub struct SceneSkinDefs {
    pub property: Vec<SkinPropertyDef>,
    /// Localized display text keyed by property name. Saved values keep the names.
    pub property_labels: HashMap<String, SkinPropertyLabels>,
    pub filepath: Vec<SkinFilepathDef>,
    pub filepath_labels: HashMap<String, SkinPropertyLabels>,
    pub number: Vec<SkinNumberDef>,
    pub offset: Vec<SkinOffsetDef>,
    pub offset_labels: HashMap<String, HashMap<String, String>>,
    /// Skin header name / author (LR2 text 50 / 51 in the embedded skin settings).
    pub name: String,
    pub author: String,
    /// Qwilight play skin: lane cover images can be added to the shared folder.
    pub qwilight: bool,
}

impl SceneSkinDefs {
    /// renderer の `SkinDocument` から設定可能項目の定義を複製する。
    pub fn from_document(document: Option<&SkinDocument>) -> Self {
        match document {
            Some(doc) => Self {
                property: doc.property.clone(),
                property_labels: doc.property_labels.clone(),
                filepath: doc.filepath.clone(),
                filepath_labels: doc.filepath_labels.clone(),
                number: {
                    // skin_config.number is keyed by name. The last declaration wins.
                    let mut seen = std::collections::HashSet::new();
                    let mut numbers: Vec<_> = doc
                        .number
                        .iter()
                        .rev()
                        .filter(|def| seen.insert(&def.name))
                        .cloned()
                        .collect();
                    numbers.reverse();
                    numbers
                },
                offset: doc.offset.clone(),
                offset_labels: doc.offset_labels.clone(),
                name: doc.name.clone(),
                author: doc.author.clone(),
                qwilight: false,
            },
            None => Self::default(),
        }
    }

    /// beatoraja はすべてのプレイ用スキンに共通 offset を追加するため、
    /// BMZ のスキン設定 UI でも play skin だけ同じ項目を常時出す。
    pub fn from_play_document(document: Option<&SkinDocument>) -> Self {
        let mut defs = Self::from_document(document);
        defs.append_play_common_offsets(document.is_some_and(|document| document.lr2));
        defs
    }

    /// Qwilight の変換結果に対応する要素がある共通 offset だけを出す。
    /// Judge Detail（FAST/SLOW 等）と小節線は描画しないため除く。
    pub fn from_qwilight_play_document(document: Option<&SkinDocument>) -> Self {
        let mut defs = Self::from_document(document);
        defs.offset.extend(
            beatoraja_play_common_offsets()
                .into_iter()
                .filter(|offset| QWILIGHT_PLAY_COMMON_OFFSETS.contains(&offset.id)),
        );
        defs.qwilight = true;
        defs
    }

    /// Display name of a property for the UI locale; the saved key otherwise.
    pub fn property_label<'a>(&'a self, property: &'a str, locale: AppLocale) -> &'a str {
        self.property_labels
            .get(property)
            .and_then(|labels| localized_label(&labels.name, locale))
            .unwrap_or(property)
    }

    /// Display name of a property's item for the UI locale; the saved name otherwise.
    pub fn item_label<'a>(&'a self, property: &str, item: &'a str, locale: AppLocale) -> &'a str {
        self.property_labels
            .get(property)
            .and_then(|labels| labels.items.get(item))
            .and_then(|labels| localized_label(labels, locale))
            .unwrap_or(item)
    }

    pub fn filepath_label<'a>(&'a self, filepath: &'a str, locale: AppLocale) -> &'a str {
        self.filepath_labels
            .get(filepath)
            .and_then(|labels| localized_label(&labels.name, locale))
            .unwrap_or(filepath)
    }

    /// `value` is the normalized stored candidate, not just its basename.
    pub fn filepath_item_label<'a>(
        &'a self,
        filepath: &str,
        value: &'a str,
        locale: AppLocale,
    ) -> &'a str {
        self.filepath_labels
            .get(filepath)
            .and_then(|labels| labels.items.get(value))
            .and_then(|labels| localized_label(labels, locale))
            .unwrap_or_else(|| skin_panel::filepath_selection_label(value))
    }

    pub fn offset_label<'a>(&'a self, offset: &'a str, locale: AppLocale) -> &'a str {
        self.offset_labels
            .get(offset)
            .and_then(|labels| localized_label(labels, locale))
            .unwrap_or(offset)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.property.is_empty()
            && self.filepath.is_empty()
            && self.number.is_empty()
            && self.offset.is_empty()
    }

    pub(super) fn append_play_common_offsets(&mut self, lr2: bool) {
        // beatoraja はスキン定義との ID 重複を除外せず、共通 offset を定義列の
        // 末尾へ追加する。runtime の ID map では後勝ちになる一方、設定値は名前で
        // 独立して保持される。
        for mut offset in beatoraja_play_common_offsets() {
            // Match the LR2 loader: a skin can already own ID 30. Expose
            // resizing on that row without copying a named 31 onto it.
            if lr2
                && offset.id == 30
                && !self.offset.iter().any(|def| def.id == 30 && def.name == offset.name)
                && let Some(declared) = self.offset.iter_mut().find(|def| def.id == 30)
            {
                declared.x = true;
                declared.y = true;
                declared.w = true;
                declared.h = true;
                declared.a = true;
                continue;
            }
            if lr2 && matches!(offset.id, 10 | 30) {
                // The LR2 header can also expose rotation and alpha on this row.
                self.offset.retain(|declared| {
                    if declared.id != offset.id || declared.name != offset.name {
                        return true;
                    }
                    offset.r |= declared.r;
                    offset.a |= declared.a;
                    false
                });
            }
            self.offset.push(offset);
        }

        // Bar Line offset は BMZ 独自拡張で、beatoraja の共通 offset とは分けて
        // beatoraja の有効範囲と衝突しない BMZ 専用 ID の定義を補完する。
        let bar_line = bmz_play_bar_line_offset();
        if let Some(existing) =
            self.offset.iter_mut().find(|existing| existing.id == SKIN_OFFSET_BAR_LINE)
        {
            existing.x = true;
            existing.y = true;
            existing.w = true;
            existing.h = true;
            existing.a = true;
        } else {
            self.offset.push(bar_line);
        }
    }

    /// Older editors could save both a custom LR2 offset and the common
    /// Notes offset at 30. Keep both editable without changing the cached header.
    pub(super) fn for_saved_offsets(
        &self,
        slot: SkinSlot,
        offsets: &[SkinOffsetConfig],
    ) -> std::borrow::Cow<'_, Self> {
        let mut defs = std::borrow::Cow::Borrowed(self);
        if slot.is_play()
            && offsets.iter().any(|o| o.id == 30 && o.name.as_deref() == Some("Notes offset"))
            && !self.offset.iter().any(|d| d.id == 30 && d.name == "Notes offset")
            && self.offset.iter().any(|d| d.id == 30 && d.category == "LR2")
        {
            defs.to_mut().offset.push(play_notes_offset());
        }
        defs
    }
}

/// All offset(%) は描画全体へ、Notes / Judge offset は変換時に付けた offset ID で効く。
const QWILIGHT_PLAY_COMMON_OFFSETS: [i32; 3] = [10, 30, 32];

fn localized_label(labels: &HashMap<String, String>, locale: AppLocale) -> Option<&str> {
    locale.fallback_chain().iter().find_map(|locale| {
        labels.get(locale.code()).map(String::as_str).filter(|label| !label.trim().is_empty())
    })
}

fn play_notes_offset() -> SkinOffsetDef {
    SkinOffsetDef {
        category: "beatoraja".to_string(),
        name: "Notes offset".to_string(),
        id: 30,
        x: true,
        y: true,
        w: true,
        h: true,
        r: false,
        a: true,
    }
}

pub(super) fn beatoraja_play_common_offsets() -> [SkinOffsetDef; 4] {
    [
        SkinOffsetDef {
            category: "beatoraja".to_string(),
            name: "All offset(%)".to_string(),
            id: 10,
            x: true,
            y: true,
            w: true,
            h: true,
            r: false,
            a: false,
        },
        play_notes_offset(),
        SkinOffsetDef {
            category: "beatoraja".to_string(),
            name: "Judge offset".to_string(),
            id: 32,
            x: true,
            y: true,
            w: true,
            h: true,
            r: false,
            a: true,
        },
        SkinOffsetDef {
            category: "beatoraja".to_string(),
            name: "Judge Detail offset".to_string(),
            id: 33,
            x: true,
            y: true,
            w: true,
            h: true,
            r: false,
            a: true,
        },
    ]
}

pub(super) fn bmz_play_bar_line_offset() -> SkinOffsetDef {
    SkinOffsetDef {
        category: "bmz".to_string(),
        name: "Bar Line offset".to_string(),
        id: SKIN_OFFSET_BAR_LINE,
        x: true,
        y: true,
        w: true,
        h: true,
        r: false,
        a: true,
    }
}

/// 設定パネルで選択中のスキンの読込失敗。
pub struct SkinLoadErrorMeta {
    /// 失敗したスキンの設定値（パス参照）。
    pub path: String,
    pub error: String,
    /// ヘッダーは読めて、本体の読込だけが失敗した。設定項目はそのスキン自身の
    /// 定義なので、失敗の原因になったオプションを戻せるよう表示する。
    pub definitions_loaded: bool,
}

/// 選曲 / プレイ / リザルト各スキンの設定可能項目。
#[derive(Default)]
pub struct SkinConfigMeta {
    pub load_error: Option<SkinLoadErrorMeta>,
    pub select: SceneSkinDefs,
    pub decide: SceneSkinDefs,
    pub play4: SceneSkinDefs,
    pub play5: SceneSkinDefs,
    pub play6: SceneSkinDefs,
    pub play7: SceneSkinDefs,
    pub play8: SceneSkinDefs,
    pub play9: SceneSkinDefs,
    pub play10: SceneSkinDefs,
    pub play14: SceneSkinDefs,
    pub play24: SceneSkinDefs,
    pub play48: SceneSkinDefs,
    pub battle5: SceneSkinDefs,
    pub battle7: SceneSkinDefs,
    pub battle24: SceneSkinDefs,
    pub result: SceneSkinDefs,
    pub course_result: SceneSkinDefs,
}

#[derive(Debug, Clone, Default)]
pub struct SkinCatalog {
    pub select: Vec<SkinCandidate>,
    pub decide: Vec<SkinCandidate>,
    pub play4: Vec<SkinCandidate>,
    pub play5: Vec<SkinCandidate>,
    pub play6: Vec<SkinCandidate>,
    pub play7: Vec<SkinCandidate>,
    pub play8: Vec<SkinCandidate>,
    pub play9: Vec<SkinCandidate>,
    pub play10: Vec<SkinCandidate>,
    pub play14: Vec<SkinCandidate>,
    pub play24: Vec<SkinCandidate>,
    pub play48: Vec<SkinCandidate>,
    pub battle5: Vec<SkinCandidate>,
    pub battle7: Vec<SkinCandidate>,
    pub battle24: Vec<SkinCandidate>,
    pub result: Vec<SkinCandidate>,
    pub course_result: Vec<SkinCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinCandidate {
    pub name: String,
    pub path: String,
    pub origin: SkinCandidateOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinCandidateOrigin {
    Bundled,
    User,
    External,
}

/// デバッグ表示パネルへ毎フレーム渡すアプリ側の情報。
pub struct DebugInfo {
    /// 現在のシーン種別 ("Select" / "Play" / "Result")。
    pub scene: &'static str,
    /// 右上 FPS オーバーレイと同じ、1 秒間の実測 FPS。
    pub current_fps: u32,
    /// 描画サーフェスの幅 (px)。
    pub width: u32,
    /// 描画サーフェスの高さ (px)。
    pub height: u32,
    /// GPU/OS capabilityのfallbackを反映した実効present mode。
    pub effective_present_mode: Option<&'static str>,
    /// swapchainに許可している最大in-flight frame数。
    pub maximum_frame_latency: Option<u32>,
}

pub enum DownloadUiCommand {
    Cancel(u64),
    Retry(u64),
    CancelQueued,
    Prepare(crate::song_download::BulkDownloadScope),
    Confirm,
    Dismiss,
}

#[derive(Debug, Clone)]
pub enum ProfileManagerAction {
    Switch(String),
    Create { id: String, display_name: Option<String>, activate: bool },
    Copy { source_id: String, id: String, display_name: Option<String>, activate: bool },
}

impl ProfileManagerAction {
    /// Whether the action makes another profile the active one.
    pub fn activates(&self) -> bool {
        match self {
            Self::Switch(_) => true,
            Self::Create { activate, .. } | Self::Copy { activate, .. } => *activate,
        }
    }
}

pub struct SelectCourseBuilderData<'a> {
    pub definition: &'a mut bmz_core::course::CourseDefinition,
    pub chart_titles: &'a ChartTitles,
    pub max_entries: usize,
}

pub use crate::storage::library_db::ChartTitles;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectCourseBuilderAction {
    Remove(usize),
    Move { from: usize, to: usize },
    Undo,
    Save,
    Cancel,
}

#[derive(Debug, Clone, Default)]
pub struct CourseEditorData {
    pub courses: Vec<crate::storage::library_db::StoredCourse>,
    pub charts: Vec<CourseEditorChart>,
    /// Library names for saved stages and charts picked from search.
    pub chart_titles: ChartTitles,
}

#[derive(Debug, Clone)]
pub struct CourseEditorChart {
    pub chart_id: i64,
    pub title: String,
    pub subtitle: String,
    pub artist: String,
    pub play_level: String,
    pub mode: String,
    pub md5: String,
    pub sha256: String,
}

/// The course editor lists at most this many charts for one search.
pub const COURSE_EDITOR_CHART_LIMIT: usize = 200;

#[derive(Debug, Clone)]
pub enum CourseEditorAction {
    Save { local_id: Option<i64>, definition: bmz_core::course::CourseDefinition },
    Delete(i64),
    Export { path: PathBuf, definition: bmz_core::course::CourseDefinition },
    Import { path: PathBuf },
}

/// What the app reports back after running a [`CourseEditorAction`].
#[derive(Debug, Clone, PartialEq)]
pub enum CourseEditorResult {
    Saved {
        id: i64,
        key: String,
    },
    /// The local course with this title was deleted.
    Deleted(String),
    Exported(PathBuf),
    /// This many courses were imported from a JSON file.
    Imported(usize),
    Failed(String),
}

/// The stored course being edited. [`CourseEditorUiState::selected`] is `None` for a new course.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CourseEditorSelection {
    pub(super) id: i64,
    pub(super) local: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CourseEditorTarget {
    Course(i64),
    New,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CourseEditorConfirm {
    /// Unsaved changes would be lost by opening the target.
    Discard(CourseEditorTarget),
    Delete(i64),
}

#[derive(Default)]
pub(super) struct CourseEditorUiState {
    pub(super) selected: Option<CourseEditorSelection>,
    pub(super) draft: Option<bmz_core::course::CourseDefinition>,
    /// The draft as last opened or saved. The draft has unsaved changes while it differs.
    pub(super) baseline: Option<bmz_core::course::CourseDefinition>,
    pub(super) search_query: String,
    /// The result of the last action, shown until the draft changes.
    pub(super) status: Option<CourseEditorResult>,
    pub(super) confirm: Option<CourseEditorConfirm>,
}

#[derive(Debug, Clone, Copy)]
pub enum UpdateDialog<'a> {
    Available(&'a UpdateCandidate),
    Downloading(&'a UpdateCandidate, &'a crate::update::DownloadProgress),
    Ready(&'a UpdateCandidate),
    Preparing(&'a UpdateCandidate),
    Error {
        message: &'a str,
        candidate: Option<&'a UpdateCandidate>,
    },
    UpToDate,
    /// This launch runs `version`, newer than the last launch. `warning` says what the update
    /// left behind.
    Updated {
        version: &'a str,
        warning: Option<&'a str>,
    },
    /// The update to `version` was not applied; the previous version runs.
    UpdateFailed {
        version: &'a str,
        message: &'a str,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateDialogAction {
    Update,
    Install,
    Cancel,
    NotNow,
    SkipRelease,
    OpenReleasePage,
}

#[derive(Clone, Debug)]
pub struct SongScanRequest {
    pub roots: Vec<PathEntry>,
    pub force: bool,
    pub label: String,
}

/// egui の状態管理とフレーム構築を担うレイヤ。
pub struct EguiLayer {
    pub(super) text_focus: bool,
    #[cfg(windows)]
    pub(super) deferred_editor: Vec<egui::Event>,
    #[cfg(windows)]
    pub(super) raw_keys: std::collections::HashSet<egui::Key>,
    pub(super) ctx: egui::Context,
    pub(super) state: egui_winit::State,
    pub(super) last_cursor_icon: Option<egui::CursorIcon>,
    pub(super) cursor_icon_changed: bool,
    /// egui の未指定テキストで最優先する地域別 CJK coverage。
    pub(super) font_coverage: bmz_render::FontCoverage,
    /// OS フォントに依存しない CJK fallback の検索先。
    pub(super) font_search_paths: Vec<PathBuf>,
    /// BMZ メニュー（設定・ツールを統合したウィンドウ）の表示状態。F1 でトグルする。
    pub(super) visible: bool,
    /// 直前フレームに表示していた BMZ メニューのページ。切替時に一覧キャッシュを無効化する。
    pub(super) last_menu_page: Option<SettingsPage>,
    /// 設定タブの変更検知に使う直近スナップショット。
    pub(super) settings_diff: SettingsDiffTracker,
    pub(super) result_panel: ResultPanelState,
    pub(super) merge_folders: Box<super::song_merge::MergeUi>,
    pub(super) download_list: super::download_task_list::DownloadListUi,
    /// デバッグ表示内のログ最低表示レベル。
    pub(super) debug_log_filter: DebugLogFilter,
    /// デバッグ表示内のログを末尾へ追従するか。
    pub(super) debug_log_autoscroll: bool,
    /// 右上 FPS オーバーレイの表示状態。
    pub(super) show_fps: bool,
    /// プロファイル設定内のキー設定UIと入力待受状態。
    pub(super) key_config: EguiKeyConfigUiState,
    /// ローカルのコース/段位作成・編集ページの状態。
    pub(super) course_editor: CourseEditorUiState,
    /// Lua skin の canonicalize をスキン設定 UI の毎フレームで繰り返さないためのキャッシュ。
    pub(super) skin_ui_path_cache: SkinUiPathCache,
    /// ライセンス表示パネルに出す結合済み notice text。
    pub(super) license_notice_text: Option<String>,
    pub(super) update_dialog_active: bool,
    pub(super) select_modal_dialog_active: bool,
    pub(crate) offset_check: OffsetCheckUi,
    pub(super) arena_panel: super::ArenaPanelState,
    pub(super) library_settings: LibrarySettingsState,
    /// 本体設定パネル: 出力デバイス選択用の列挙キャッシュ。
    pub(super) audio_device_picker: AudioDevicePickerState,
    /// 本体設定パネル: OBS scene list 取得状態。
    pub(super) obs_scene_picker: ObsScenePickerState,
    /// プロファイル設定パネル: IR ログインフォームの状態。
    pub(super) ir_login: IrLoginUiState,
    /// プロファイル設定パネル: IR device key 操作用の状態。
    pub(super) ir_device_key: IrDeviceKeyUiState,
    /// プロファイル設定パネル: IR一括操作と送信キュー画面の状態。
    pub(super) ir_manual: IrManualUi,
    /// プロファイル設定パネル: profile 作成 / 複製フォームの状態。
    pub(super) profile_manager: ProfileManagerUiState,
    /// BMZ メニュー: OS のファイルマネージャでディレクトリを開いた直近結果。
    pub(super) directory_open_status: Option<DirectoryOpenStatus>,
    pub(super) storage_description: Option<StorageDescription>,
    /// BMZ メニュー「保存先」: キャッシュの削除の確認・実行・結果。
    pub(super) cache_cleanup: Option<Box<CacheCleanupUi>>,
    /// renderer を作り直したため、次のフレームで managed texture を全体送信する。
    pub(super) textures_lost: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum EguiKeyConfigSection {
    #[default]
    CommonSelect,
    Play,
    Result,
    KeyMode(KeyMode),
}

impl EguiKeyConfigSection {
    pub(crate) fn action_groups(self) -> &'static [crate::config::key_config::KeyBindingGroup] {
        use crate::config::key_config::{COMMON_SELECT_GROUPS, KeyBindingGroup};

        match self {
            Self::CommonSelect => COMMON_SELECT_GROUPS,
            Self::Play => &[KeyBindingGroup::Play],
            Self::Result => &[KeyBindingGroup::Result],
            Self::KeyMode(_) => &[],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EguiKeyConfigListenTarget {
    pub(super) key_mode: KeyMode,
    pub(super) target: KeyBindingTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EguiKeyConfigStatus {
    pub(super) message: String,
    pub(super) error: bool,
}

#[derive(Debug)]
pub(super) struct EguiKeyConfigUiState {
    pub(super) midi: crate::input::midi::MidiStatus,
    pub(super) reconnect_midi: bool,
    pub(super) section: EguiKeyConfigSection,
    pub(super) slot: KeyBindingSlot,
    pub(super) listening: Option<EguiKeyConfigListenTarget>,
    pub(super) status: Option<EguiKeyConfigStatus>,
}

impl Default for EguiKeyConfigUiState {
    fn default() -> Self {
        Self {
            midi: Default::default(),
            reconnect_midi: false,
            section: EguiKeyConfigSection::CommonSelect,
            slot: KeyBindingSlot::KeyboardPrimary,
            listening: None,
            status: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EguiKeyConfigAction {
    Bind { key_mode: KeyMode, target: KeyBindingTarget, control: String },
    Clear { key_mode: KeyMode, target: KeyBindingTarget },
    ToggleEightKeyHispeed { entry_id: SettingsEntryId },
    RestoreDefaults { section: EguiKeyConfigSection, slot: KeyBindingSlot },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EguiKeyConfigInput {
    NotHandled,
    Consumed,
    Action(EguiKeyConfigAction),
}

/// 「キャッシュを削除」の段階。
#[derive(Debug)]
pub(super) enum CacheCleanupUi {
    Confirming,
    Running(std::sync::mpsc::Receiver<crate::cache_cleanup::CacheCleanup>),
    Done(crate::cache_cleanup::CacheCleanup),
}

#[derive(Debug, Clone)]
pub(super) struct DirectoryOpenStatus {
    /// 翻訳キー。
    pub(super) label: &'static str,
    pub(super) path: PathBuf,
    pub(super) action: DirectoryAction,
    pub(super) error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectoryAction {
    Opened,
    Copied,
}

#[derive(Debug, Clone)]
pub(super) struct DirectoryOpenTarget {
    /// 翻訳キー。
    pub(super) label: &'static str,
    pub(super) path: PathBuf,
}
use super::*;
