use super::*;
#[path = "tests/songlist_fields.rs"]
mod songlist_fields;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "tests/lua_patterns.rs"]
mod lua_patterns;
#[path = "tests/lua_resource_limits.rs"]
mod lua_resource_limits;
#[path = "tests/path_boundaries.rs"]
mod path_boundaries;

/// A not-yet-created path inside a private `TempDir`. Drop removes the directory even when
/// the test fails, so nothing is left in the shared temp root.
pub(crate) struct TestDir {
    path: std::path::PathBuf,
    _parent: tempfile::TempDir,
}

impl TestDir {
    pub(crate) fn new(name: &str) -> Self {
        let parent = tempfile::Builder::new().prefix(&format!("{name}-")).tempdir().unwrap();
        Self { path: parent.path().join(name), _parent: parent }
    }

    pub(crate) fn created(name: &str) -> Self {
        let dir = Self::new(name);
        fs::create_dir(&dir.path).unwrap();
        dir
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

fn unix_epoch_year_for_test() -> i32 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or_default();
    let days = seconds.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (y + if month <= 2 { 1 } else { 0 }) as i32
}

fn unique_test_dir(name: &str) -> TestDir {
    TestDir::new(name)
}

fn wmii_skin_library() -> PathBuf {
    std::env::var_os("BMZ_INSTALLED_SKIN_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/skins"))
}

#[derive(Default)]
struct TestLuaMainState {
    records: Option<crate::SkinChartRecords>,
    mixer: Option<bmz_skin_document::mixer::MixerSettings>,
    select_panel: bool,
    screen_size: [u32; 2],
    options: BTreeMap<i32, bool>,
    numbers: BTreeMap<i32, i64>,
    floats: BTreeMap<i32, f64>,
    texts: BTreeMap<i32, String>,
    difficulty_tables: Vec<crate::LuaDifficultyTableEntry<'static>>,
    timers: BTreeMap<i32, i32>,
    offsets: BTreeMap<i32, LuaSkinOffsetValue>,
    session_counts: (i64, i64),
    score_date: i64,
    now_us: i64,
    result_panel: Option<i32>,
    gauge: f64,
    keys: crate::LuaKeyboardState,
    input: crate::SkinLuaInput,
}

impl LuaMainState for TestLuaMainState {
    fn chart_records(&self) -> Option<crate::SkinChartRecords> {
        self.records
    }

    fn mixer(&self) -> bmz_skin_document::mixer::MixerSettings {
        self.mixer.unwrap_or_default()
    }

    fn select_mixer_panel(&self) -> bool {
        self.select_panel
    }

    fn mixer_supported(&self) -> bool {
        self.mixer.is_some()
    }

    fn screen_size(&self) -> [u32; 2] {
        self.screen_size
    }

    fn result_panel(&self) -> Option<i32> {
        self.result_panel
    }

    fn option(&self, id: i32) -> bool {
        self.options.get(&id).copied().unwrap_or(false)
    }

    fn number(&self, id: i32) -> i64 {
        self.numbers.get(&id).copied().unwrap_or_default()
    }

    fn float(&self, id: i32) -> f64 {
        self.floats.get(&id).copied().unwrap_or_default()
    }

    fn text(&self, id: i32) -> String {
        self.texts.get(&id).cloned().unwrap_or_default()
    }

    fn difficulty_tables(&self) -> Vec<crate::LuaDifficultyTableEntry<'_>> {
        self.difficulty_tables.clone()
    }

    fn timer(&self, id: i32) -> Option<i32> {
        self.timers.get(&id).copied()
    }

    fn event_index(&self, _id: i32) -> i32 {
        0
    }

    fn gauge_type(&self) -> i32 {
        0
    }

    fn gauge(&self) -> f64 {
        self.gauge
    }

    fn key_pressed(&self, keycode: i32) -> bool {
        crate::lua_keyboard_pressed(&self.keys, keycode)
    }

    fn skin_input(&self) -> Option<&crate::SkinLuaInput> {
        Some(&self.input)
    }

    fn time_us(&self) -> i32 {
        self.now_us.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    }

    fn time_us_i64(&self) -> i64 {
        self.now_us
    }

    fn total_play_counts_in_session(&self) -> i64 {
        self.session_counts.0
    }
    fn total_play_notes_in_session(&self) -> i64 {
        self.session_counts.1
    }
    fn score_date_sec_time(&self) -> i64 {
        self.score_date
    }

    fn offset(&self, id: i32) -> LuaSkinOffsetValue {
        self.offsets.get(&id).copied().unwrap_or_default()
    }
}

fn load_runtime_draw_fixture(name: &str, draw_source: &str) -> LoadedSkinDocument {
    let root = unique_test_dir(name);
    fs::create_dir_all(&root).unwrap();
    let path = root.join("skin.luaskin");
    fs::write(
        &path,
        format!(
            r#"
                local main_state = require("main_state")
                {draw_source}
                return {{
                    type = 0,
                    destination = {{{{
                        id = "runtime",
                        draw = draw,
                        dst = {{{{ x = 0, y = 0, w = 1, h = 1 }}}}
                    }}}}
                }}
                "#
        ),
    )
    .unwrap();
    load_lua_skin(&path, SkinKind::Play, &BTreeMap::new(), &BTreeMap::new()).unwrap()
}

fn load_runtime_value_fixture(
    name: &str,
    runtime_mode: LuaSkinRuntimeMode,
    value_source: &str,
) -> LoadedSkinDocument {
    let root = unique_test_dir(name);
    fs::create_dir_all(&root).unwrap();
    let path = root.join("skin.luaskin");
    fs::write(
        &path,
        format!(
            r#"
                local main_state = require("main_state")
                {value_source}
                return {{
                    type = 0,
                    value = {{{{
                        id = "runtime-number",
                        value = number_value
                    }}}},
                    text = {{{{
                        id = "runtime-text",
                        value = text_value
                    }}}}
                }}
                "#
        ),
    )
    .unwrap();
    let runtime_state = LuaLoadRuntimeState { runtime_mode, ..Default::default() };
    load_lua_skin_with_runtime_state(&path, &BTreeMap::new(), &BTreeMap::new(), &runtime_state)
        .unwrap()
}

fn only_destination_draw(loaded: &LoadedSkinDocument) -> &str {
    let bmz_skin_document::DestinationListEntry::Single(destination) =
        &loaded.document.destination[0]
    else {
        panic!("expected single destination")
    };
    &destination.draw
}

fn assert_compiled_or_runtime_draw(
    loaded: &mut LoadedSkinDocument,
    draw: &str,
    expected: &str,
    visible: bool,
    state: &TestLuaMainState,
) {
    if let Some(id) = draw.strip_prefix("bmz:lua_draw_callback:") {
        assert_eq!(
            loaded.lua_runtime.as_mut().unwrap().evaluate_draw(id.parse().unwrap(), state),
            visible
        );
    } else {
        assert_eq!(draw, expected);
    }
}

#[path = "tests/cases_01.rs"]
mod cases_01;
#[path = "tests/cases_02.rs"]
mod cases_02;
#[path = "tests/cases_03.rs"]
mod cases_03;
#[path = "tests/cases_04.rs"]
mod cases_04;
#[path = "tests/cases_05.rs"]
mod cases_05;
#[path = "tests/cases_06.rs"]
mod cases_06;
#[path = "tests/cases_07.rs"]
mod cases_07;
#[path = "tests/custom_timers.rs"]
mod custom_timers;
#[path = "tests/destination_clip.rs"]
mod destination_clip;
#[path = "tests/installed_skin_compat.rs"]
mod installed_skin_compat;
#[path = "tests/installed_skin_patterns.rs"]
mod installed_skin_patterns;
#[path = "tests/lua_api_baseline.rs"]
mod lua_api_baseline;
#[path = "tests/lua_api_extensions.rs"]
mod lua_api_extensions;
#[path = "tests/lua_disabled_http.rs"]
mod lua_disabled_http;
#[path = "tests/lua_document_conversion.rs"]
mod lua_document_conversion;
#[path = "tests/lua_header_compat.rs"]
mod lua_header_compat;
#[path = "tests/lua_inference_order.rs"]
mod lua_inference_order;
#[path = "tests/lua_runtime_events.rs"]
mod lua_runtime_events;
#[path = "tests/lua_sandbox_hardening.rs"]
mod lua_sandbox_hardening;
#[path = "tests/lua_sandbox_security.rs"]
mod lua_sandbox_security;
#[path = "tests/lua_skin_files.rs"]
mod lua_skin_files;
#[path = "tests/lua_stdlib_compat.rs"]
mod lua_stdlib_compat;
#[path = "tests/property_names.rs"]
mod property_names;
#[path = "tests/read_helpers.rs"]
mod read_helpers;
#[path = "tests/result_panels.rs"]
mod result_panels;
