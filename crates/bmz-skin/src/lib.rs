use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use bmz_skin_document::SkinDocument;
pub use bmz_skin_document::{
    KeyPressTotals, SkinChartRecords, SkinKeyLogFrame, SkinLuaInput, SkinNumericConfig,
};
use serde_json::Map as JsonMap;
use serde_json::Value as JsonValue;

mod lr2;
mod lua;
mod lua_keys;
mod path_context;
mod pm_chara;
mod qwilight;
mod random_file;
pub use qwilight::{
    QWILIGHT_LANE_COVER_DIR, QWILIGHT_LANE_COVER_PROPERTY, is_qwilight_adjustment_offset,
    is_qwilight_lane_cover_image_path, is_qwilight_play_skin_path, load_qwilight_play_header,
    load_qwilight_play_header_with_options, load_qwilight_play_skin,
};

pub use lua_keys::{
    LUA_KEYBOARD_WORDS, LuaKeyboardState, gdx_keycode_for_bmz_key, gdx_keycode_from_name,
    lua_keyboard_pressed, lua_keyboard_state,
};
pub use path_context::SkinPathContext;
pub use pm_chara::{LoadedPmChara, load_pm_chara, load_pm_chara_with_context};
pub use random_file::random_file_index;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinKind {
    Play,
    Select,
    Decide,
    Result,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinLoadWarning {
    pub message: String,
}

#[derive(Debug)]
pub struct LoadedSkinDocument {
    pub document: SkinDocument,
    /// Lua skin にだけ付属する、シリアライズ不能な callback runtime。
    ///
    /// `SkinDocument` には callback ID だけを含む描画条件を残し、Lua VM と
    /// registry key はこの sidecar の寿命内に閉じ込める。
    pub lua_runtime: Option<LuaSkinRuntime>,
    pub warnings: Vec<SkinLoadWarning>,
    pub files: BTreeMap<String, String>,
    pub dependencies: SkinLoadDependencies,
}

#[derive(Debug)]
pub struct LoadedLuaSkinValue {
    pub value: JsonValue,
    pub lua_runtime: Option<LuaSkinRuntime>,
    pub runtime_callback_paths: Vec<String>,
    /// Backward-compatible subset containing only `draw` callback paths.
    pub runtime_draw_paths: Vec<String>,
    pub warnings: Vec<SkinLoadWarning>,
    pub files: BTreeMap<String, String>,
    pub dependencies: SkinLoadDependencies,
    pub internal_enabled_options: Vec<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkinLoadDependencies {
    /// Physical output dimensions read while constructing the document.
    pub screen_size: Option<[u32; 2]>,
    /// Audio configuration and capability observed when constructing the document.
    pub mixer: Option<(bmz_skin_document::mixer::MixerSettings, bool)>,
    pub number_values: BTreeMap<i32, i32>,
    pub text_values: BTreeMap<i32, String>,
    pub option_values: BTreeMap<i32, bool>,
    /// The Lua document may depend on saved strings, even when they resolve to identical ops.
    pub uses_raw_options: bool,
    pub event_index_values: BTreeMap<i32, i32>,
    pub offset_values: BTreeMap<String, LuaSkinOffsetValue>,
    pub offset_id_values: BTreeMap<i32, LuaSkinOffsetValue>,
    /// Settings that can affect the document. Lua exposes every declared
    /// filepath through a plain table, including previously missing choices.
    pub files: BTreeSet<String>,
    /// Random `skin_config.get_path` results, in call order for each normalized pattern.
    /// Result refreshes can replay these selections before rebuilding the Lua document.
    pub random_file_paths: BTreeMap<String, Vec<String>>,
    pub loaded_files: BTreeMap<PathBuf, SkinLoadedFileDependency>,
    /// Read-only virtual files observed through Lua `io.open` / `io.lines`.
    ///
    /// `None` records that no virtual file was present for the requested path,
    /// while `Some` contains the exact contents supplied for that load. Keeping
    /// the distinction lets a document cache invalidate both content changes
    /// and virtual-file additions/removals without granting Lua filesystem
    /// access outside the skin root.
    pub virtual_io_files: BTreeMap<String, Option<String>>,
    pub opaque: bool,
    /// Session file store revisions around a Lua load that used the store.
    pub file_store_span: Option<LuaFileStoreSpan>,
}

/// Session file store revisions around one Lua load: `seen` when it started
/// reading, `committed_from` just before it committed its own writes, and
/// `left` right after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuaFileStoreSpan {
    pub seen: u64,
    pub committed_from: u64,
    pub left: u64,
}

impl LuaFileStoreSpan {
    /// True while the load read the files the store holds at `current`: no other
    /// VM wrote during the load, and nothing wrote after its own commit.
    pub fn unchanged_at(&self, current: u64) -> bool {
        self.seen == self.committed_from && self.left == current
    }
}

impl SkinLoadDependencies {
    pub fn screen_size_changed(&self, size: [u32; 2]) -> bool {
        self.screen_size.is_some_and(|loaded| loaded != size)
    }

    /// Random/opaque loads still record the numeric values read during construction.
    /// Callback reads are deliberately not part of these dependencies.
    pub fn numbers_changed(&self, values: &BTreeMap<i32, i32>) -> bool {
        self.number_values
            .iter()
            .any(|(id, value)| values.get(id).copied().unwrap_or_default() != *value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinLoadedFileDependency {
    pub modified: Option<SystemTime>,
    pub len: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LuaSkinOffsetValue {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub r: i32,
    pub a: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuaDifficultyTableEntry<'a> {
    pub symbol: &'a str,
    pub level: &'a str,
    pub name: &'a str,
    pub source_url: &'a str,
}

/// Lua function fields の評価方法。
///
/// `Auto` は推論できる function を宣言的な skin document へ変換し、推論できない
/// 対応済み field だけ runtime callback に残す。`Compat` はスキン開発・beatoraja
/// 比較向けに、対応済み function field を可能な限り永続 Lua VM で評価する。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LuaSkinRuntimeMode {
    #[default]
    Auto,
    Compat,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lr2ContinueAssets {
    pub sources: BTreeMap<String, bmz_skin_document::SkinSourceDef>,
    pub fonts: BTreeMap<String, bmz_skin_document::SkinFontDef>,
    pub system_fonts: Vec<bmz_skin_document::SkinLr2SystemFontDef>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LuaLoadRuntimeState {
    pub mixer: bmz_skin_document::mixer::MixerSettings,
    pub mixer_supported: bool,
    /// User choices for this particular skin. Distinct from main_state.number IDs.
    pub skin_numeric: SkinNumericConfig,
    /// Applied FREQ used when chart metadata arrives during Play or Result skin loading.
    pub freq_semitones: i8,
    /// Resolved assets from the previous LR2 scene; immutable for a Result entry.
    pub lr2_continue_assets: std::sync::Arc<Lr2ContinueAssets>,
    /// Physical output pixels; zero when no render target is attached.
    pub screen_size: [u32; 2],
    pub runtime_mode: LuaSkinRuntimeMode,
    /// Previously resolved Random file choices for a refresh of the same scene.
    /// Empty on a new scene load; paths still pass through the skin sandbox.
    pub pinned_random_file_paths: BTreeMap<String, Vec<String>>,
    pub number_values: BTreeMap<i32, i32>,
    pub text_values: BTreeMap<i32, String>,
    pub option_values: BTreeMap<i32, bool>,
    pub event_index_values: BTreeMap<i32, i32>,
    /// Header display name keyed values used by `skin_config.offset`.
    pub offset_values: BTreeMap<String, LuaSkinOffsetValue>,
    /// Numeric ID keyed values used by `main_state.offset`.
    pub offset_id_values: BTreeMap<i32, LuaSkinOffsetValue>,
    /// App-owned, read-only files exposed to Lua `io.open` during skin load.
    ///
    /// This is used for compatibility data whose original implementation is
    /// written by Java/Lua at runtime.  Keeping it in the load state makes the
    /// document cache invalidate when the supplied result data changes.
    pub virtual_io_files: BTreeMap<String, String>,
    /// Files the skin writes through `io` / `main_state.file_*`, kept in
    /// memory across loads. Without one, a load still reads back its own
    /// writes, and later loads do not see them.
    pub file_store: Option<LuaSkinFileStore>,
}

impl LuaLoadRuntimeState {
    /// Resolve the LR2 chart flags once for both CSV conversion and cache lookup.
    /// An explicit set (e.g. Result) takes precedence over the Play key count.
    pub fn lr2_option_values(&self) -> std::borrow::Cow<'_, BTreeMap<i32, bool>> {
        use std::borrow::Cow;
        let options = &self.option_values;
        if (160..=164).all(|id| options.contains_key(&id)) {
            return Cow::Borrowed(options);
        }
        let mode = if let Some(id) = (160..=164).find(|id| options.get(id) == Some(&true)) {
            id
        } else {
            match self.number_values.get(&bmz_skin_document::SKIN_REF_BMZ_KEY_MODE) {
                Some(7 | 8) => 160,
                Some(5) => 161,
                Some(14) => 162,
                Some(10) => 163,
                Some(9) => 164,
                // LR2 has no 4K/6K flag. Keep the layout selected by the skin
                // header so that skins gating every SRC_NOTE still define lanes.
                _ => return Cow::Borrowed(options),
            }
        };
        let mut resolved = options.clone();
        resolved.extend((160..=164).map(|id| (id, id == mode)));
        Cow::Owned(resolved)
    }

    /// Resolves ordered header definitions against ordered saved values.
    ///
    /// beatoraja selects the first saved value with a matching display name,
    /// while its numeric runtime map overwrites duplicate IDs in header order.
    /// Missing names receive the all-zero value.
    pub fn set_offset_definitions(
        &mut self,
        definitions: impl IntoIterator<Item = (String, i32)>,
        saved_values: impl IntoIterator<Item = (String, LuaSkinOffsetValue)>,
    ) {
        let mut saved_by_name = BTreeMap::new();
        for (name, value) in saved_values {
            saved_by_name.entry(name).or_insert(value);
        }

        self.offset_values.clear();
        self.offset_id_values.clear();
        for (name, id) in definitions {
            let value = saved_by_name.get(&name).copied().unwrap_or_default();
            self.offset_values.entry(name).or_insert(value);
            self.offset_id_values.insert(id, value);
        }
    }
}

/// Runtime callback から参照できる、現在フレームの読み取り専用状態。
///
/// 実装側は renderer の snapshot などを借用してよい。Lua へ Rust オブジェクト
/// 自体を渡さず、callback 実行中にこの accessor を同期的に読むだけにする。
pub trait LuaMainState {
    /// None outside Play. An unplayed chart has a zero lamp/counts and absent BP/combo.
    fn chart_records(&self) -> Option<SkinChartRecords> {
        None
    }

    fn mixer(&self) -> bmz_skin_document::mixer::MixerSettings {
        Default::default()
    }

    /// Select also exposes the same mixer through numeric, slider and button IDs.
    fn select_mixer_panel(&self) -> bool {
        false
    }

    fn mixer_supported(&self) -> bool {
        false
    }

    fn screen_size(&self) -> [u32; 2] {
        [0, 0]
    }

    /// BMZ Result panel: 0=inactive, 1=IR, 2=graph; None outside Result.
    fn result_panel(&self) -> Option<i32> {
        None
    }

    fn option(&self, id: i32) -> bool;
    fn number(&self, id: i32) -> i64;
    /// Returns the current EX score used by Lua skins.
    ///
    /// beatoraja exposes this as `main_state.exscore()`, while the numeric
    /// state reference is 71. Keep the default so existing runtime adapters
    /// remain source-compatible.
    fn exscore(&self) -> i64 {
        self.number(71)
    }
    fn float(&self, id: i32) -> f64;
    fn text(&self, id: i32) -> String;
    fn difficulty_tables(&self) -> Vec<LuaDifficultyTableEntry<'_>> {
        Vec::new()
    }
    fn timer(&self, id: i32) -> Option<i32>;
    fn event_index(&self, id: i32) -> i32;
    fn gauge_type(&self) -> i32;

    /// Current gauge value for `main_state.gauge()`.
    ///
    /// beatoraja returns the play gauge only while `BMSPlayer` is active and
    /// zero in other scenes. The default keeps existing adapters compiling.
    fn gauge(&self) -> f64 {
        0.0
    }

    fn time_us(&self) -> i32;

    /// Scene clock in microseconds without the legacy i32 clock limit.
    fn time_us_i64(&self) -> i64 {
        i64::from(self.time_us())
    }

    /// `timer` supplies elapsed milliseconds; Lua timers expose their start time.
    fn timer_start_us(&self, id: i32) -> Option<i64> {
        self.timer(id).map(|elapsed| {
            self.time_us_i64().saturating_sub(i64::from(elapsed).saturating_mul(1_000))
        })
    }

    fn total_play_counts_in_session(&self) -> i64 {
        0
    }
    fn total_play_notes_in_session(&self) -> i64 {
        0
    }
    /// Unix seconds of the selected score, or zero if unavailable.
    fn score_date_sec_time(&self) -> i64 {
        0
    }

    fn judge(&self, index: i32) -> i64 {
        main_state_judge_ref(index).map_or(0, |id| self.number(id))
    }

    fn offset(&self, _id: i32) -> LuaSkinOffsetValue {
        LuaSkinOffsetValue::default()
    }

    /// `main_state.key_pressed` with a libGDX keycode (see [`gdx_keycode_from_name`]).
    fn key_pressed(&self, _keycode: i32) -> bool {
        false
    }

    fn skin_input(&self) -> Option<&bmz_skin_document::SkinLuaInput> {
        None
    }

    fn key_log(&self) -> Option<&SkinKeyLogFrame> {
        None
    }

    /// Saved plus pending manual presses, already available before the play timer starts.
    fn key_press_totals(&self) -> Option<&std::sync::Arc<KeyPressTotals>> {
        None
    }
}

fn main_state_judge_ref(index: i32) -> Option<i32> {
    match index {
        0 => Some(110),
        1 => Some(111),
        2 => Some(112),
        3 => Some(113),
        4 => Some(114),
        5 => Some(420),
        _ => None,
    }
}

pub use lua::{LuaRuntimeInput, LuaRuntimeStateScope, LuaSkinFileStore, LuaSkinRuntime};

pub fn load_beatoraja_json_skin(path: &Path, enabled_options: &[i32]) -> Result<SkinDocument> {
    SkinDocument::load_beatoraja_json_with_options(path, enabled_options)
}

pub fn load_beatoraja_json_skin_with_defaults(path: &Path) -> Result<SkinDocument> {
    SkinDocument::load_beatoraja_json(path)
}

pub fn load_lua_skin(
    path: &Path,
    _kind: SkinKind,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
) -> Result<LoadedSkinDocument> {
    load_lua_skin_with_runtime_state(path, options, files, &LuaLoadRuntimeState::default())
}

pub fn load_lua_skin_with_runtime_state(
    path: &Path,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_state: &LuaLoadRuntimeState,
) -> Result<LoadedSkinDocument> {
    load_lua_skin_with_runtime_state_and_virtual_io_files(
        path,
        options,
        files,
        runtime_state,
        &BTreeMap::new(),
    )
}

/// Loads a Lua skin with deterministic runtime values and an in-memory,
/// read-only filesystem for compatibility configuration.
///
/// Virtual file keys use skin-style relative paths. Invalid paths, including
/// absolute paths and parent traversal, are rejected before Lua executes.
pub fn load_lua_skin_with_runtime_state_and_virtual_io_files(
    path: &Path,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_state: &LuaLoadRuntimeState,
    virtual_io_files: &BTreeMap<String, String>,
) -> Result<LoadedSkinDocument> {
    let path_context = SkinPathContext::for_entry(path)?;
    load_lua_skin_with_path_context(&path_context, options, files, runtime_state, virtual_io_files)
}

/// Loads a Lua skin using explicit package library roots shared by every Lua VM
/// and by the caller's subsequent asset resolution.
pub fn load_lua_skin_with_path_context(
    path_context: &SkinPathContext,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_state: &LuaLoadRuntimeState,
    virtual_io_files: &BTreeMap<String, String>,
) -> Result<LoadedSkinDocument> {
    let loaded = lua::load_lua_skin_value_with_path_context(
        path_context,
        options,
        files,
        runtime_state,
        virtual_io_files,
    )?;
    let value = normalize_lua_skin_document(loaded.value);
    let mut document = decode_skin_document_value(value, || {
        format!("failed to parse lua skin as document: {}", path_context.entry_file().display())
    })?;
    document.internal_enabled_options = loaded.internal_enabled_options;
    Ok(LoadedSkinDocument {
        document,
        lua_runtime: loaded.lua_runtime,
        warnings: loaded.warnings,
        files: loaded.files,
        dependencies: loaded.dependencies,
    })
}

pub fn load_lr2_csv_skin(
    path: &Path,
    _kind: SkinKind,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
) -> Result<LoadedSkinDocument> {
    let loaded = lr2::load_lr2_csv_skin_value(path, options, files)?;
    decode_lr2_skin_value(path, loaded)
}

pub fn load_lr2_csv_skin_with_runtime_state(
    path: &Path,
    _kind: SkinKind,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_state: &LuaLoadRuntimeState,
) -> Result<LoadedSkinDocument> {
    load_lr2_csv_skin_with_path_context(
        &SkinPathContext::for_entry(path)?,
        options,
        files,
        runtime_state,
    )
}

pub fn load_lr2_csv_skin_with_path_context(
    context: &SkinPathContext,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_state: &LuaLoadRuntimeState,
) -> Result<LoadedSkinDocument> {
    let loaded = lr2::load_lr2_csv_skin_value_with_path_context(
        context,
        options,
        files,
        &runtime_state.lr2_option_values(),
        &runtime_state.lr2_continue_assets,
    )?;
    decode_lr2_skin_value(context.entry_file(), loaded)
}

fn decode_lr2_skin_value(path: &Path, loaded: LoadedLuaSkinValue) -> Result<LoadedSkinDocument> {
    tracing::debug!(path = %path.display(), "lr2 skin integer normalization begin");
    let value = bmz_skin_document::normalize_lua_json_skin_integer_numbers(loaded.value);
    tracing::debug!(path = %path.display(), "lr2 skin integer normalization complete");
    tracing::debug!(path = %path.display(), "lr2 skin document deserialization begin");
    let mut document = decode_skin_document_value(value, || {
        format!("failed to parse lr2 csv skin as document: {}", path.display())
    })?;
    tracing::debug!(path = %path.display(), "lr2 skin document deserialization complete");
    document.internal_enabled_options = loaded.internal_enabled_options;
    Ok(LoadedSkinDocument {
        document,
        lua_runtime: None,
        warnings: loaded.warnings,
        files: BTreeMap::new(),
        dependencies: loaded.dependencies,
    })
}

pub use lr2::{Lr2SkinInfo, load_lr2_csv_skin_info, load_lr2_csv_skin_info_with_context};

pub fn load_lr2_csv_skin_dependency_option_values(
    path: &Path,
    options: &BTreeMap<String, String>,
    option_ids: impl IntoIterator<Item = i32>,
) -> Result<BTreeMap<i32, bool>> {
    lr2::load_lr2_csv_skin_dependency_option_values(path, options, option_ids)
}

pub fn load_lua_skin_value(
    path: &Path,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
) -> Result<LoadedLuaSkinValue> {
    load_lua_skin_value_with_runtime_state(path, options, files, &LuaLoadRuntimeState::default())
}

pub fn load_lua_skin_value_with_runtime_state(
    path: &Path,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_state: &LuaLoadRuntimeState,
) -> Result<LoadedLuaSkinValue> {
    load_lua_skin_value_with_runtime_state_and_virtual_io_files(
        path,
        options,
        files,
        runtime_state,
        &BTreeMap::new(),
    )
}

pub fn load_lua_skin_value_with_runtime_state_and_virtual_io_files(
    path: &Path,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_state: &LuaLoadRuntimeState,
    virtual_io_files: &BTreeMap<String, String>,
) -> Result<LoadedLuaSkinValue> {
    lua::load_lua_skin_value(path, options, files, runtime_state, virtual_io_files)
}

pub fn load_lua_skin_header_value(path: &Path) -> Result<LoadedLuaSkinValue> {
    let mut loaded = lua::load_lua_skin_header_value(path)?;
    loaded.value = normalize_lua_skin_document(loaded.value);
    Ok(loaded)
}

pub fn load_lua_skin_header_value_with_path_context(
    path_context: &SkinPathContext,
) -> Result<LoadedLuaSkinValue> {
    let mut loaded = lua::load_lua_skin_header_value_with_path_context(path_context)?;
    loaded.value = normalize_lua_skin_document(loaded.value);
    Ok(loaded)
}

/// Tracking the field path slows decoding a large document by about a fifth, so it
/// runs only to describe a document that failed the plain decode.
fn decode_skin_document_value(
    value: JsonValue,
    describe: impl FnOnce() -> String,
) -> Result<SkinDocument> {
    match SkinDocument::from_json_value(&value) {
        Ok(document) => Ok(document),
        Err(_) => serde_path_to_error::deserialize(value).with_context(describe),
    }
}

fn normalize_lua_skin_document(mut value: JsonValue) -> JsonValue {
    normalize_lua_skin_numbers(&mut value);
    let value = bmz_skin_document::normalize_lua_json_skin_integer_numbers(value);
    let value = normalize_lua_skin_category_map(value);
    let value = normalize_lua_skin_offset_map(value);
    let value = normalize_lua_skin_category_labels(value);
    normalize_lua_skin_offset_flags(value)
}

/// LuaSkinLoader uses LuaJ's toint for these values, including values computed
/// by division. Do this before the general skin geometry rounding pass.
fn normalize_lua_skin_numbers(value: &mut JsonValue) {
    let Some(numbers) = value.get_mut("number").and_then(JsonValue::as_array_mut) else {
        return;
    };
    for number in numbers {
        stringify_json_scalar(number.get_mut("category"));
        for field in ["min", "max", "def"] {
            if let Some(value) = number.get_mut(field)
                && let Some(n) =
                    value.as_f64().or_else(|| value.as_str()?.trim().parse::<f64>().ok())
            {
                *value = JsonValue::from(n as i32);
            }
        }
    }
}

/// Rm-skin の `processHeader()` は `category = { property = {...}, filepath = {...} }` 形式。
/// beatoraja / BMZ の `SkinDocument` は `category: [{ name, item }]` を期待する。
fn normalize_lua_skin_category_map(value: JsonValue) -> JsonValue {
    let JsonValue::Object(mut map) = value else {
        return value;
    };
    if let Some(JsonValue::Object(category_map)) = map.get("category").cloned() {
        let entries: Vec<JsonValue> = category_map.into_values().collect();
        if !entries.is_empty() && entries.iter().all(|entry| matches!(entry, JsonValue::Object(_)))
        {
            map.insert("category".to_string(), JsonValue::Array(entries));
        }
    }
    JsonValue::Object(map)
}

/// LuaSkinLoader は Java の String フィールドへ Lua の数値を渡すと `tojstring()` で
/// 文字列化する。ModernChic は category ID に数値を使うため、厳密な JSON decode の
/// 前に同じ変換を行う。
fn normalize_lua_skin_category_labels(value: JsonValue) -> JsonValue {
    let JsonValue::Object(mut map) = value else {
        return value;
    };

    if let Some(JsonValue::Array(categories)) = map.get_mut("category") {
        for category in categories {
            let JsonValue::Object(category) = category else {
                continue;
            };
            stringify_json_scalar(category.get_mut("name"));
            if let Some(JsonValue::Array(items)) = category.get_mut("item") {
                for item in items {
                    stringify_json_scalar(Some(item));
                }
            }
        }
    }

    for key in ["property", "filepath", "offset"] {
        if let Some(JsonValue::Array(definitions)) = map.get_mut(key) {
            for definition in definitions {
                let JsonValue::Object(definition) = definition else {
                    continue;
                };
                stringify_json_scalar(definition.get_mut("category"));
            }
        }
    }

    JsonValue::Object(map)
}

fn stringify_json_scalar(value: Option<&mut JsonValue>) {
    let Some(value) = value else {
        return;
    };
    let replacement = match value {
        JsonValue::Number(number) => Some(number.to_string()),
        JsonValue::Bool(boolean) => Some(boolean.to_string()),
        _ => None,
    };
    if let Some(replacement) = replacement {
        *value = JsonValue::String(replacement);
    }
}

/// LuaSkinLoader の boolean 変換は Lua の truthiness (`toboolean`) に従う。
/// Lua では数値の 0 も true なので、JSON の 0/1 判定にはしない。
fn normalize_lua_skin_offset_flags(value: JsonValue) -> JsonValue {
    let JsonValue::Object(mut map) = value else {
        return value;
    };
    if let Some(JsonValue::Array(offsets)) = map.get_mut("offset") {
        for offset in offsets {
            let JsonValue::Object(offset) = offset else {
                continue;
            };
            for key in ["x", "y", "w", "h", "r", "a"] {
                let Some(flag) = offset.get_mut(key) else {
                    continue;
                };
                if !flag.is_boolean() {
                    *flag = JsonValue::Bool(!flag.is_null());
                }
            }
        }
    }
    JsonValue::Object(map)
}

/// `skin_config.offset` is keyed by display name for Lua access, while beatoraja JSON uses an
/// array of offset definitions.
fn normalize_lua_skin_offset_map(value: JsonValue) -> JsonValue {
    normalize_lua_skin_offset_map_for_key(None, value)
}

fn normalize_lua_skin_offset_map_for_key(key: Option<&str>, value: JsonValue) -> JsonValue {
    // Label maps use arbitrary saved names, including "offset". They are
    // presentation metadata, not geometry or offset definitions.
    if key.is_some_and(|key| bmz_skin_document::SKIN_LABEL_FIELDS.contains(&key)) {
        return value;
    }
    match value {
        JsonValue::Array(values) => JsonValue::Array(
            values
                .into_iter()
                .map(|value| normalize_lua_skin_offset_map_for_key(None, value))
                .collect(),
        ),
        JsonValue::Object(map) => {
            let map = map
                .into_iter()
                .map(|(key, value)| {
                    let value = normalize_lua_skin_offset_map_for_key(Some(&key), value);
                    (key, value)
                })
                .collect::<JsonMap<_, _>>();
            if matches!(key, Some("offset")) {
                if map.values().all(|entry| matches!(entry, JsonValue::Object(_))) {
                    JsonValue::Array(map.into_values().collect())
                } else {
                    JsonValue::Array(vec![JsonValue::Object(map)])
                }
            } else {
                JsonValue::Object(map)
            }
        }
        value => value,
    }
}

pub fn convert_lua_skin_to_json_file(
    input: &Path,
    output: &Path,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
) -> Result<Vec<SkinLoadWarning>> {
    let report = lua::convert_lua_skin_to_json(input, output, options, files)?;
    Ok(report.warnings.into_iter().map(|message| SkinLoadWarning { message }).collect())
}

pub fn convert_lua_skin_to_json_file_with_path_context(
    path_context: &SkinPathContext,
    output: &Path,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
) -> Result<Vec<SkinLoadWarning>> {
    let report =
        lua::convert_lua_skin_to_json_with_path_context(path_context, output, options, files)?;
    Ok(report.warnings.into_iter().map(|message| SkinLoadWarning { message }).collect())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
