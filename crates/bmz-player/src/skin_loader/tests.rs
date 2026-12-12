use super::decode::apply_beatoraja_json_skin_for_kind;
use super::*;
#[path = "tests/songlist_fields.rs"]
mod songlist_fields;
use std::collections::BTreeSet;
use std::hint::black_box;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use bmz_core::time::TimeUs;
use bmz_render::plan::{DrawCommand, DrawPlan};
use bmz_render::renderer::Renderer;
use bmz_render::scene::{AppSceneSnapshot, SelectRowSnapshot, SelectSnapshot};
use bmz_render::skin::{
    DestinationListEntry, DynamicTimerRuntime, SKIN_EXPR_SELECT_TOTAL_NOTES_RATIO_FRACTION,
    SKIN_EXPR_SELECT_TOTAL_NOTES_RATIO_INTEGER, SKIN_REF_BMZ_SELECT_SESSION_MODE, SkinContext,
    SkinDocumentRenderExt, SkinDocumentTexture, SkinDrawState, SkinImageSize, SkinManifest,
    SkinRenderItem, SkinTextState,
};

fn test_app_paths() -> AppPaths {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    AppPaths::from_dirs(data.clone(), data.clone(), data.join("cache"), data.join("logs"))
}

fn filepath_def(name: &str, path: &str, def: &str) -> SkinFilepathDef {
    SkinFilepathDef {
        category: String::new(),
        name: name.to_string(),
        path: path.to_string(),
        def: def.to_string(),
    }
}

fn test_font_cache_key(path: &str) -> SkinFontCacheKey {
    SkinFontCacheKey {
        path: PathBuf::from(path),
        modified: None,
        len: 0,
        is_bitmap: false,
        pages: Vec::new(),
    }
}

fn unique_test_dir(name: &str) -> crate::test_dir::TestDir {
    crate::test_dir::TestDir::new(name)
}

/// Decodes a bundled skin with one font cache shared by the whole test process, as the
/// app shares one between skin loads. Bitmap font pages dominate the decode of the
/// bundled select skins (mz-select has 44 pages of up to 2048x2048) and many tests decode
/// the same skin. The first decode of each path runs alone, so tests that start together
/// wait for its fonts instead of all decoding them. Only fonts are shared: the skin
/// document and images are read again. Do not use it where a test rewrites font files.
fn decode_with_shared_fonts(
    skin_path: &Path,
    kind: SkinKind,
    options: &BTreeMap<String, String>,
) -> Result<DecodedSkin> {
    with_shared_font_cache(skin_path, |cache| {
        decode_beatoraja_skin_with_options_and_runtime_state_and_source_cache(
            skin_path,
            kind,
            options,
            &BTreeMap::new(),
            &LuaLoadRuntimeState::default(),
            None,
            Some(cache),
        )
    })
}

fn with_shared_font_cache(
    skin_path: &Path,
    decode: impl Fn(SharedSkinFontCache) -> Result<DecodedSkin>,
) -> Result<DecodedSkin> {
    use std::sync::{LazyLock, OnceLock};
    // Holds the fonts of every bundled select skin at once (about 1.3 GB of pages).
    static FONT_CACHE: LazyLock<SharedSkinFontCache> =
        LazyLock::new(|| Arc::new(Mutex::new(SkinFontCache::with_limit_bytes(2 << 30))));
    static FIRST_DECODES: LazyLock<Mutex<HashMap<PathBuf, Arc<OnceLock<()>>>>> =
        LazyLock::new(Default::default);
    let decode = || decode(Arc::clone(&FONT_CACHE));
    let first = Arc::clone(
        FIRST_DECODES
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entry(skin_path.to_path_buf())
            .or_default(),
    );
    let mut decoded = None;
    first.get_or_init(|| decoded = Some(decode()));
    decoded.unwrap_or_else(decode)
}

#[path = "tests/adfx02_bpm_preview.rs"]
mod adfx02_bpm_preview;
#[path = "tests/animated_source.rs"]
mod animated_source;
#[path = "tests/battle_ghost.rs"]
mod battle_ghost;
#[path = "tests/cache.rs"]
mod cache;
#[path = "tests/chart_text.rs"]
mod chart_text;
#[path = "tests/detail_options.rs"]
mod detail_options;
#[path = "tests/document.rs"]
mod document;
#[path = "tests/ecfn_battle_info.rs"]
mod ecfn_battle_info;
#[path = "tests/ecfn_detail_options.rs"]
mod ecfn_detail_options;
#[path = "tests/ecfn_extensions.rs"]
mod ecfn_extensions;
#[path = "tests/effective_target.rs"]
mod effective_target;
#[path = "tests/exit_hold.rs"]
mod exit_hold;
#[path = "tests/keyboard.rs"]
mod keyboard;
#[path = "tests/lr2.rs"]
mod lr2;
#[path = "tests/lua.rs"]
mod lua;
#[path = "tests/luxe_battle_info.rs"]
mod luxe_battle_info;
#[path = "tests/luxe_detail_options.rs"]
mod luxe_detail_options;
#[path = "tests/mz_battle_info.rs"]
mod mz_battle_info;
#[path = "tests/mz_detail_options.rs"]
mod mz_detail_options;
#[path = "tests/path_boundaries.rs"]
mod path_boundaries;
#[path = "tests/paths.rs"]
mod paths;
#[path = "tests/play_layer_order.rs"]
mod play_layer_order;
#[path = "tests/pm_chara.rs"]
mod pm_chara;
#[path = "tests/qwilight.rs"]
mod qwilight;
#[path = "tests/select_mode_index.rs"]
mod select_mode_index;
#[path = "tests/starseeker_result.rs"]
mod starseeker_result;
