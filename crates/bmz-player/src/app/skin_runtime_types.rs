use super::*;
use bmz_core::key_mode::InputKeyMode;

pub(super) struct ActiveSkinVideoSource {
    pub(super) texture: SkinTextureId,
    pub(super) path: PathBuf,
    pub(super) decoder: Option<VideoBgaDecoder>,
    pub(super) last_pts: Option<i64>,
    pub(super) loop_start_us: i64,
    pub(super) options: bmz_video::ClockedVideoOptions,
    pub(super) poster: Option<bmz_render::assets::RgbaImageAsset>,
    /// スキン config の option による静的な有効判定。
    pub(super) active: bool,
    /// このソースを参照する各 destination の op 条件。実行時 state に対して
    /// 評価し、未表示ソースの遅延起動とフレーム転送の可否を決める。
    /// 空なら参照されておらず常時可視扱い。
    pub(super) gating_op_sets: Vec<Vec<i32>>,
    /// `gating_op_sets` 評価に必要な document の有効 option 一覧。
    pub(super) enabled_options: Vec<i32>,
    /// リザルト draw state 構築に使う document の ranktime。
    pub(super) result_ranktime_ms: i32,
    pub(super) failed: bool,
}

impl ActiveSkinVideoSource {
    pub(super) fn take_matching(
        sources: &mut Vec<Self>,
        path: &std::path::Path,
        options: bmz_video::ClockedVideoOptions,
    ) -> Option<Self> {
        sources
            .iter()
            .position(|source| source.path == path && source.options == options)
            .map(|index| sources.remove(index))
    }

    /// A one-shot belongs to one visit to the scene, regardless of transient draw gates.
    pub(super) fn rearm(&mut self) -> Option<&bmz_render::assets::RgbaImageAsset> {
        if !self.options.play_once || (self.decoder.is_none() && self.last_pts.is_none()) {
            return None;
        }
        self.decoder = None;
        self.last_pts = None;
        self.poster.as_ref()
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PendingSkinRenderProbe {
    pub(super) kind: SkinKind,
    pub(super) generation: u64,
    pub(super) applied_at: Instant,
}

pub(super) type PlaySkinSignature = (
    InputKeyMode,
    SessionMode,
    String,
    BTreeMap<String, String>,
    BTreeMap<String, String>,
    bmz_skin::LuaLoadRuntimeState,
    u64,
);
pub(super) type ResultSkinSignature = (
    ResultSkinSlot,
    String,
    BTreeMap<String, String>,
    BTreeMap<String, String>,
    bmz_skin::LuaLoadRuntimeState,
);

pub(super) fn play_skin_signature(
    key_mode: InputKeyMode,
    session_mode: SessionMode,
    path: &str,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_state: &bmz_skin::LuaLoadRuntimeState,
    play_preload_generation: u64,
) -> PlaySkinSignature {
    (
        key_mode,
        session_mode,
        path.to_string(),
        options.clone(),
        files.clone(),
        runtime_state.clone(),
        play_preload_generation,
    )
}

pub(super) fn skin_offset_values_from_config(offsets: &[SkinOffsetConfig]) -> SkinOffsetValues {
    let mut values = SkinOffsetValues::default();
    for offset in offsets {
        values.set(
            offset.id,
            SkinOffsetValue {
                x: offset.x,
                y: offset.y,
                w: offset.w,
                h: offset.h,
                r: offset.r,
                a: offset.a,
            },
        );
    }
    values
}

pub(super) fn qwilight_offset_values_from_config(
    offsets: &[SkinOffsetConfig],
    document: &SkinDocument,
) -> BTreeMap<i32, bmz_render::skin::QwilightOffsetValue> {
    document
        .offset
        .iter()
        .filter_map(|def| {
            let v = offsets
                .iter()
                .find(|v| v.name.as_deref() == Some(def.name.as_str()))
                .or_else(|| offsets.iter().find(|v| v.name.is_none() && v.id == def.id))?;
            Some((
                def.id,
                bmz_render::skin::QwilightOffsetValue { x: v.x, y: v.y, w: v.w, h: v.h, a: v.a },
            ))
        })
        .collect()
}

/// The original Qwilight adjustments are Lua inputs and can change asset selection.
/// Element/decoration offsets and standard BMZ offsets are layout-only.
pub(super) fn qwilight_native_offsets_equal(
    before: &bmz_skin::LuaLoadRuntimeState,
    after: &bmz_skin::LuaLoadRuntimeState,
) -> bool {
    // Use the converter's own list: a new adjustment cannot be mistaken for a
    // layout-only offset because of its name.
    before
        .offset_values
        .keys()
        .chain(after.offset_values.keys())
        .filter(|name| bmz_skin::is_qwilight_adjustment_offset(name))
        .all(|name| {
            before.offset_values.get(name).copied().unwrap_or_default()
                == after.offset_values.get(name).copied().unwrap_or_default()
        })
}

pub(super) fn apply_skin_settings_to_lua_runtime_state(
    runtime_state: &mut bmz_skin::LuaLoadRuntimeState,
    offsets: &[SkinOffsetConfig],
    numeric: &bmz_skin::SkinNumericConfig,
) {
    runtime_state.skin_numeric.clone_from(numeric);
    runtime_state.offset_values.clear();
    runtime_state.offset_id_values.clear();
    for offset in offsets {
        let value = bmz_skin::LuaSkinOffsetValue {
            x: offset.x,
            y: offset.y,
            w: offset.w,
            h: offset.h,
            r: offset.r,
            a: offset.a,
        };
        if let Some(name) = offset.name.as_deref().filter(|name| !name.is_empty()) {
            runtime_state.offset_values.entry(name.to_string()).or_insert(value);
        }
        runtime_state.offset_id_values.insert(offset.id, value);
    }
}

pub(super) fn lua_runtime_state_with_skin_settings(
    mut runtime_state: bmz_skin::LuaLoadRuntimeState,
    offsets: &[SkinOffsetConfig],
    numeric: &bmz_skin::SkinNumericConfig,
) -> bmz_skin::LuaLoadRuntimeState {
    apply_skin_settings_to_lua_runtime_state(&mut runtime_state, offsets, numeric);
    runtime_state
}

pub(super) fn lua_runtime_state_with_mode(
    mut runtime_state: bmz_skin::LuaLoadRuntimeState,
    runtime_mode: bmz_skin::LuaSkinRuntimeMode,
) -> bmz_skin::LuaLoadRuntimeState {
    runtime_state.runtime_mode = runtime_mode;
    runtime_state
}
