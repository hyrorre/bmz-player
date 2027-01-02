use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use anyhow::{Context, Result};
use bmz_audio::ffmpeg_loader::FfmpegSampleLoader;
use bmz_audio::loader::SampleLoader;
use bmz_audio::sample::DecodedSample;
use bmz_core::key_mode::InputKeyMode;
#[cfg(test)]
use bmz_core::lane::KeyMode;
use bmz_render::assets::RgbaImageAsset;
use bmz_render::bitmap_font::BitmapFont;
use bmz_render::plan::TextureId;
use bmz_render::renderer::{GpuUploader, PreparedTexture, Renderer};
use bmz_render::skin::{
    DestinationListEntry, SkinContext, SkinDocument, SkinDocumentTexture, SkinDrawState,
    SkinFilepathDef, SkinImageSize, SkinLuaDrawRuntime, SkinManifest, SkinTextureId,
    default_skin_manifest_for_root, lua_main_state_event_index, lua_main_state_float,
    lua_main_state_number, lua_main_state_option, lua_main_state_timer,
};
use bmz_skin::{
    LuaLoadRuntimeState, LuaMainState, LuaSkinRuntime, SkinLoadDependencies,
    SkinLoadedFileDependency, SkinPathContext,
};
use rayon::prelude::*;

use crate::config::profile_config::{SkinConfig, SkinOffsetConfig, SkinSlot};
use crate::paths::{AppPaths, resolve_app_paths};
use crate::select_options::SessionMode;

pub(crate) fn skin_video_options(
    source: &bmz_render::skin::SkinSourceDef,
) -> bmz_video::ClockedVideoOptions {
    bmz_video::ClockedVideoOptions {
        play_once: source.play_once,
        bottom_alpha: source.bottom_alpha,
    }
}

pub(crate) fn document_video_options(
    document: &SkinDocument,
    id: &str,
) -> bmz_video::ClockedVideoOptions {
    document.source.iter().find(|s| s.id == id).map(skin_video_options).unwrap_or_default()
}

/// `SkinConfig` から key_mode に対応するプレイスキンのパスと各種設定を借用する。
pub struct PlaySkinSelection<'a> {
    pub key_mode: InputKeyMode,
    pub path: &'a str,
    pub options: &'a BTreeMap<String, String>,
    pub files: &'a BTreeMap<String, String>,
    pub offsets: &'a [SkinOffsetConfig],
    pub numeric: &'a bmz_skin::SkinNumericConfig,
}

/// `SkinConfig` から key_mode に応じたプレイスキン設定の参照を取り出す。
pub fn play_skin_selection_for(skin: &SkinConfig, key_mode: InputKeyMode) -> PlaySkinSelection<'_> {
    match key_mode {
        InputKeyMode::K5 => PlaySkinSelection {
            key_mode,
            path: skin.play5.as_str(),
            options: &skin.play5_options,
            files: &skin.play5_files,
            offsets: &skin.play5_offsets,
            numeric: skin.numeric(SkinSlot::Play5),
        },
        InputKeyMode::K4 => PlaySkinSelection {
            key_mode,
            path: skin.play4.as_str(),
            options: &skin.play4_options,
            files: &skin.play4_files,
            offsets: &skin.play4_offsets,
            numeric: skin.numeric(SkinSlot::Play4),
        },
        InputKeyMode::K6 => PlaySkinSelection {
            key_mode,
            path: skin.play6.as_str(),
            options: &skin.play6_options,
            files: &skin.play6_files,
            offsets: &skin.play6_offsets,
            numeric: skin.numeric(SkinSlot::Play6),
        },
        InputKeyMode::K7 => PlaySkinSelection {
            key_mode,
            path: skin.play7.as_str(),
            options: &skin.play7_options,
            files: &skin.play7_files,
            offsets: &skin.play7_offsets,
            numeric: skin.numeric(SkinSlot::Play7),
        },
        InputKeyMode::K8 => PlaySkinSelection {
            key_mode,
            path: skin.play8.as_str(),
            options: &skin.play8_options,
            files: &skin.play8_files,
            offsets: &skin.play8_offsets,
            numeric: skin.numeric(SkinSlot::Play8),
        },
        InputKeyMode::K10 => PlaySkinSelection {
            key_mode,
            path: skin.play10.as_str(),
            options: &skin.play10_options,
            files: &skin.play10_files,
            offsets: &skin.play10_offsets,
            numeric: skin.numeric(SkinSlot::Play10),
        },
        InputKeyMode::K14 => PlaySkinSelection {
            key_mode,
            path: skin.play14.as_str(),
            options: &skin.play14_options,
            files: &skin.play14_files,
            offsets: &skin.play14_offsets,
            numeric: skin.numeric(SkinSlot::Play14),
        },
        InputKeyMode::K24 => PlaySkinSelection {
            key_mode,
            path: skin.play24.as_str(),
            options: &skin.play24_options,
            files: &skin.play24_files,
            offsets: &skin.play24_offsets,
            numeric: skin.numeric(SkinSlot::Play24),
        },
        InputKeyMode::K48 => PlaySkinSelection {
            key_mode,
            path: skin.play48.as_str(),
            options: &skin.play48_options,
            files: &skin.play48_files,
            offsets: &skin.play48_offsets,
            numeric: skin.numeric(SkinSlot::Play48),
        },
        InputKeyMode::K9 => PlaySkinSelection {
            key_mode,
            path: skin.play9.as_str(),
            options: &skin.play9_options,
            files: &skin.play9_files,
            offsets: &skin.play9_offsets,
            numeric: skin.numeric(SkinSlot::Play9),
        },
    }
}

// Relative data paths can resolve to a user skin of the same name.
// Only fall back for the actual bundled files.
fn is_local_battle_skin(paths: &AppPaths, path: &str) -> bool {
    paths.resolve_path_ref(path).is_ok_and(|resolved| {
        let root = paths.default_skin_root();
        ["battle5.json", "battle7.json"]
            .iter()
            .any(|name| crate::paths::same_path(&resolved, &root.join(name)))
    })
}

/// Battle SessionMode では source 5K/7K/24K の専用スロットを使う。
/// 専用スロットが未設定なら LOCAL BATTLE と 24K は両側を表示する標準 BATTLE を使う。
/// 5K/7K の AUTOPLAY BATTLE と G-BATTLE は、同梱の LOCAL 専用スキンを
/// 明示的に選んだ場合も未設定時と同様に通常スロットへ戻る。
/// それ以外のキーモードも通常スロットを使う。
pub fn play_skin_selection_for_session(
    skin: &SkinConfig,
    key_mode: InputKeyMode,
    session_mode: SessionMode,
) -> PlaySkinSelection<'_> {
    if !session_mode.uses_battle_skin() {
        return play_skin_selection_for(skin, key_mode);
    }
    const LOCAL_5: &str = "resource:skins/default/battle5.json";
    const LOCAL_7: &str = "resource:skins/default/battle7.json";
    let local_only = |path: &str| {
        if session_mode == SessionMode::LocalBattle {
            return false;
        }
        let path = path.trim();
        if matches!(path, "" | LOCAL_5 | LOCAL_7) {
            return true;
        }
        resolve_app_paths().is_ok_and(|paths| is_local_battle_skin(&paths, path))
    };
    match key_mode {
        InputKeyMode::K5 => {
            if local_only(&skin.battle5) {
                play_skin_selection_for(skin, InputKeyMode::K5)
            } else {
                PlaySkinSelection {
                    key_mode: InputKeyMode::K5,
                    path: if skin.battle5.trim().is_empty() {
                        LOCAL_5
                    } else {
                        skin.battle5.as_str()
                    },
                    options: &skin.battle5_options,
                    files: &skin.battle5_files,
                    offsets: &skin.battle5_offsets,
                    numeric: skin.numeric(SkinSlot::Battle5),
                }
            }
        }
        InputKeyMode::K7 => {
            if local_only(&skin.battle7) {
                play_skin_selection_for(skin, InputKeyMode::K7)
            } else {
                PlaySkinSelection {
                    key_mode: InputKeyMode::K7,
                    path: if skin.battle7.trim().is_empty() {
                        LOCAL_7
                    } else {
                        skin.battle7.as_str()
                    },
                    options: &skin.battle7_options,
                    files: &skin.battle7_files,
                    offsets: &skin.battle7_offsets,
                    numeric: skin.numeric(SkinSlot::Battle7),
                }
            }
        }
        InputKeyMode::K24 => PlaySkinSelection {
            key_mode,
            path: &skin.battle24,
            options: &skin.battle24_options,
            files: &skin.battle24_files,
            offsets: &skin.battle24_offsets,
            numeric: skin.numeric(SkinSlot::Battle24),
        },
        _ => play_skin_selection_for(skin, key_mode),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkinKind {
    Play,
    Select,
    Decide,
    Result,
}

impl SkinKind {
    fn first_texture_id(self) -> u32 {
        match self {
            SkinKind::Play => 10_000,
            SkinKind::Select => 20_000,
            SkinKind::Decide => 25_000,
            SkinKind::Result => 30_000,
        }
    }

    fn warn_missing_required_sources(self) -> bool {
        matches!(self, SkinKind::Play)
    }

    fn font_namespace(self) -> &'static str {
        match self {
            SkinKind::Play => "play",
            SkinKind::Select => "select",
            SkinKind::Decide => "decide",
            SkinKind::Result => "result",
        }
    }
}

pub fn default_skin_document_path_from_paths(app_paths: &AppPaths, kind: SkinKind) -> PathBuf {
    let file_name = match kind {
        SkinKind::Play => "play7.json",
        SkinKind::Select => "select.json",
        SkinKind::Decide => "decide.json",
        SkinKind::Result => "result.json",
    };
    default_skin_root_from_paths(app_paths).join(file_name)
}

pub(crate) fn default_session_skin_path(
    paths: &AppPaths,
    mode: InputKeyMode,
    session: SessionMode,
) -> PathBuf {
    if mode == InputKeyMode::K24 && session.uses_battle_skin() {
        return default_skin_root_from_paths(paths).join("battle24.json");
    }
    default_play_skin_document_path_from_paths(paths, mode)
}

pub fn default_play_skin_document_path_from_paths(
    app_paths: &AppPaths,
    key_mode: InputKeyMode,
) -> PathBuf {
    let file_name = match key_mode {
        InputKeyMode::K4 => "play4.json",
        InputKeyMode::K5 => "play5.json",
        InputKeyMode::K6 => "play6.json",
        InputKeyMode::K7 => "play7.json",
        InputKeyMode::K8 => "play8.json",
        InputKeyMode::K9 => "play9.json",
        InputKeyMode::K10 => "play10.json",
        InputKeyMode::K14 => "play14.json",
        InputKeyMode::K24 => "play24.json",
        InputKeyMode::K48 => "play48.json",
    };
    default_skin_root_from_paths(app_paths).join(file_name)
}

/// バックグラウンドスレッドでデコード可能な 1 スキンぶんの中間データ。
/// Renderer に触らず Send-safe な値だけを保持する。
pub struct DecodedSkin {
    pub load_dependencies: SkinLoadDependencies,
    pub kind: SkinKind,
    pub document: SkinDocument,
    pub detail_menu_warning: Option<String>,
    pub lua_runtime: Option<LuaSkinRuntime>,
    pub fonts: Vec<DecodedFont>,
    pub sources: Vec<DecodedSource>,
    pub audio_assets: Vec<DecodedSkinAudio>,
    pub stats: SkinDecodeStats,
}

pub struct DecodedSkinAudio {
    pub path: String,
    /// The checked file, matched against the paths Lua `audio_*` plays at runtime.
    pub resolved: Option<PathBuf>,
    pub sample: DecodedSample,
}

#[derive(Debug, Clone, Default)]
pub struct SkinDecodeStats {
    pub document_us: u64,
    pub document_cache_hits: usize,
    pub document_cache_misses: usize,
    pub document_cache_uncacheable: usize,
    pub document_cache_disabled: usize,
    pub font_count: usize,
    pub font_decode_us: u64,
    pub font_payload_skipped: usize,
    pub font_cache_hits: usize,
    pub font_cache_misses: usize,
    pub font_cache_uncacheable: usize,
    pub font_cache_disabled: usize,
    pub source_task_count: usize,
    pub source_decode_us: u64,
    pub builtin_source_count: usize,
    pub image_source_count: usize,
    pub video_source_count: usize,
    pub source_cache_hits: usize,
    pub source_cache_misses: usize,
    pub source_cache_uncacheable: usize,
    pub source_cache_disabled: usize,
    pub video_source_cache_hits: usize,
    pub video_source_cache_misses: usize,
    pub video_source_cache_uncacheable: usize,
    pub video_source_cache_disabled: usize,
    pub source_texture_cache_hits: usize,
    pub video_source_texture_cache_hits: usize,
    pub source_texture_cache_hit_bytes: usize,
    pub video_source_texture_cache_hit_bytes: usize,
    pub decoded_source_count: usize,
    pub decoded_source_bytes: usize,
}

pub struct DecodedFont {
    pub stored_id: String,
    pub path: PathBuf,
    pub data: Option<DecodedFontData>,
    pub cache_key: Option<SkinFontCacheKey>,
    /// beatoraja `font.fallback` として登録した別フォントの `stored_id`（優先順）。
    pub fallbacks: Vec<String>,
}

#[derive(Clone)]
pub enum DecodedFontData {
    Vector(Vec<u8>),
    Bitmap(BitmapFont),
}

pub struct DecodedSource {
    pub deferred: Option<Arc<bmz_render::assets::deferred::DeferredImage>>,
    pub source_id: String,
    pub path: PathBuf,
    pub texture: SkinTextureId,
    pub asset: Option<RgbaImageAsset>,
    /// Frames of an animated source. The sprite sheet is laid out for the GPU that
    /// receives it, so `asset` is `None` and `size` is provisional until upload.
    pub animation: Option<Arc<bmz_render::assets::AnimatedImage>>,
    pub size: SkinImageSize,
    pub cache_key: Option<SkinSourceAssetCacheKey>,
    pub is_video: bool,
    pub texture_lease: Option<Arc<()>>,
}

pub type SharedSkinSourceAssetCache = Arc<Mutex<SkinSourceAssetCache>>;
pub type SharedSkinDocumentCache = Arc<Mutex<SkinDocumentCache>>;
pub type SharedSkinFontCache = Arc<Mutex<SkinFontCache>>;
pub type SharedSkinGpuTextureCache = Arc<Mutex<SkinGpuTextureCache>>;

mod cache;
mod decode;
mod install;
mod path;

pub use cache::{
    CachedSkinGpuTexture, SkinDocumentCache, SkinFontCache, SkinFontCacheKey, SkinGpuTextureCache,
    SkinSourceAssetCache, SkinSourceAssetCacheKey,
};
pub(crate) use decode::enabled_options_from_selections;
pub use decode::{
    BeatorajaSkinDecodeRequest, apply_beatoraja_decide_json_skin, apply_beatoraja_json_skin,
    apply_beatoraja_result_json_skin, apply_beatoraja_select_json_skin, apply_default_skin,
    apply_default_skin_from_paths, apply_skin_from_config, decode_beatoraja_skin,
    decode_beatoraja_skin_request, decode_beatoraja_skin_with_options,
    decode_beatoraja_skin_with_options_and_runtime_state,
    decode_beatoraja_skin_with_options_and_runtime_state_and_caches,
    decode_beatoraja_skin_with_options_and_runtime_state_and_source_cache, default_skin_root,
    default_skin_root_from_paths, is_decodable_skin_path, is_json_skin_path, is_lr2_skin_path,
    is_lua_skin_path, load_default_skin_into_renderer, load_default_skin_into_renderer_from_paths,
    resolve_lr2_continue_assets, resolve_lr2_continue_assets_with_context,
};
pub use install::{
    PreparedSource, SkinUploadStats, UploadedSkin, install_decoded_font, install_decoded_skin,
    install_decoded_source, set_decoded_skin_context, upload_decoded_skin,
    upload_decoded_skin_with_texture_cache,
};
pub(crate) use path::RANDOM_FILE_SELECTION;

use cache::*;
pub(crate) use decode::decode_beatoraja_skin_request_cancellable;
use decode::*;
use install::*;
use path::*;

#[cfg(test)]
#[path = "skin_loader/tests.rs"]
mod tests;
