use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use bmz_skin_document::{
    SKIN_OPTION_BMZ_LR2_JUDGE_DETAIL_EARLY_LATE, SKIN_OPTION_BMZ_LR2_JUDGE_DETAIL_MS,
    SKIN_OPTION_BMZ_LR2_JUDGE_DETAIL_OFF, SKIN_REF_BMZ_FAST_SLOW_1P, SKIN_REF_BMZ_LR2_2P_BASE,
    SKIN_REF_BMZ_LR2_GAUGE_2P, SKIN_REF_BMZ_LR2_GAUGE_TYPE_1P, SKIN_REF_BMZ_LR2_GAUGE_TYPE_2P,
    SKIN_REF_BMZ_LR2_HISPEED,
};
use encoding_rs::SHIFT_JIS;
use serde_json::{Value as JsonValue, json};

use crate::{LoadedLuaSkinValue, SkinLoadDependencies, SkinLoadWarning, SkinLoadedFileDependency};

mod builder_assets;
mod builder_core;
mod builder_destination;
mod builder_play;
mod builder_result;
mod builder_select;
mod helpers;
mod include;
mod processor;
mod refs;
mod resolution;

use bmz_skin_document::SkinLr2ConditionDef as Lr2Condition;
use helpers::*;
use processor::Processor;
use refs::*;

const LR2_OFFSET_LIFT: i32 = 3;
const LR2_OFFSET_NOTES: i32 = 30;
const LR2_OFFSET_JUDGE_1P: i32 = 32;
const LR2_REFERENCE_IMAGES: [i32; 5] = [100, 101, 102, 110, 111];

#[derive(Debug, Clone)]
struct CsvLine {
    command: String,
    fields: Vec<String>,
}

#[derive(Debug, Clone)]
struct CustomOption {
    name: String,
    base: i32,
    items: Vec<String>,
}

#[derive(Debug, Clone)]
struct CustomFile {
    name: String,
    path: String,
    default: String,
}

#[derive(Debug, Clone)]
struct CustomOffset {
    name: String,
    id: i32,
    flags: [bool; 6],
}

#[derive(Debug, Clone)]
struct Header {
    rank_wait: i32,
    update_wait: i32,
    skin_type: i32,
    name: String,
    author: String,
    w: u32,
    h: u32,
    /// `#RESOLUTION` or the BMZ resolution option fixed the canvas.
    resolution_fixed: bool,
    explicit_resolution_dimensions: bool,
    fadeout: i32,
    input: i32,
    scene: i32,
    close: i32,
    loadstart: i32,
    loadend: i32,
    playstart: i32,
    judgetimer: i32,
    finishmargin: i32,
    builtin_options: [bool; 4],
    options: Vec<CustomOption>,
    files: Vec<CustomFile>,
    offsets: Vec<CustomOffset>,
    selected_ops: HashMap<i32, bool>,
}

struct LoadedHeader {
    header: Header,
    dependencies: SkinLoadDependencies,
}

impl Default for Header {
    fn default() -> Self {
        Self {
            rank_wait: 0,
            update_wait: 0,
            skin_type: 0,
            name: String::new(),
            author: String::new(),
            w: 640,
            h: 480,
            resolution_fixed: false,
            explicit_resolution_dimensions: false,
            fadeout: 0,
            input: 0,
            scene: 0,
            close: 0,
            loadstart: 0,
            loadend: 0,
            playstart: 0,
            judgetimer: 1,
            finishmargin: 0,
            builtin_options: [true; 4],
            options: Vec::new(),
            files: Vec::new(),
            offsets: Vec::new(),
            selected_ops: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
struct SourceRegion {
    src: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    divx: i32,
    divy: i32,
    cycle: i32,
    timer: Option<i32>,
}

#[derive(Debug, Clone)]
struct CurrentObject {
    variants: Vec<CurrentObjectVariant>,
    has_destination: bool,
    // First destination of each deferred IF branch, in declaration order.
    branches: Vec<(Lr2Condition, usize)>,
}

#[derive(Debug, Clone)]
struct CurrentObjectVariant {
    id: String,
    conditional_ops: Vec<i32>,
    excluded_ops: Vec<Lr2Condition>,
}

#[derive(Debug, Clone, Copy)]
enum NoteSlot {
    Note,
    LnStart,
    LnEnd,
    LnBody,
    LnBodyActive,
    HcnStart,
    HcnEnd,
    HcnBody,
    HcnActive,
    HcnDamage,
    HcnReactive,
    HlnStart,
    HlnEnd,
    HlnBody,
    HlnActive,
    HlnReactive,
    HlnDamage,
    Mine,
    Potion,
}

struct CsvBuilder<'a> {
    path_context: crate::SkinPathContext,
    result_charts: Vec<JsonValue>,
    result_flip: bool,
    select: builder_select::SelectState,
    skin_root: PathBuf,
    skin_file_dir: PathBuf,
    header: Header,
    files: &'a BTreeMap<String, String>,
    warnings: Vec<SkinLoadWarning>,
    sources: Vec<JsonValue>,
    source_paths: Vec<Option<String>>,
    deferred_continue_slots: BTreeSet<usize>,
    transparent_color: [u8; 3],
    inherited_assets: crate::Lr2ContinueAssets,
    fonts: Vec<JsonValue>,
    system_fonts: Vec<JsonValue>,
    lr2font_ids: Vec<Option<String>>,
    images: Vec<JsonValue>,
    imagesets: Vec<JsonValue>,
    lr2_imagesets: Vec<Vec<SourceRegion>>,
    values: Vec<JsonValue>,
    texts: Vec<JsonValue>,
    sliders: Vec<JsonValue>,
    graphs: Vec<JsonValue>,
    judge_graphs: Vec<JsonValue>,
    bpm_graphs: Vec<JsonValue>,
    timing_visualizers: Vec<JsonValue>,
    special_destination_sizes: HashMap<String, (i32, i32)>,
    mouse_rects: HashMap<String, (JsonValue, i32)>,
    hidden_covers: Vec<JsonValue>,
    gauge: Option<JsonValue>,
    gauges: Vec<JsonValue>,
    note: NoteState,
    judges: Vec<JudgeState>,
    bga: Option<JsonValue>,
    destinations: Vec<JsonValue>,
    current: Option<CurrentObject>,
    current_kind: String,
    current_by_kind: HashMap<String, CurrentObject>,
    conditional_ops: Vec<i32>,
    conditional_not_ops: Vec<Lr2Condition>,
    runtime_option_aliases: HashMap<i32, Lr2Condition>,
    stretch: i32,
    lr2_gauge_id: Option<String>,
    lr2_gauge_add_x: i32,
    lr2_gauge_add_y: i32,
    note_marker_inserted: bool,
    next_id: usize,
    remap_single_play_2p_lanes: bool,
    file_dependencies: BTreeSet<String>,
    loaded_file_dependencies: BTreeMap<PathBuf, SkinLoadedFileDependency>,
    include_choices: HashMap<PathBuf, PathBuf>,
    custom_file_choices: HashMap<String, String>,
}

#[derive(Default)]
struct NoteState {
    horizontal: bool,
    auto: Option<Box<NoteState>>,
    destinations: Vec<Option<JsonValue>>,
    note: Vec<String>,
    lnstart: Vec<String>,
    lnend: Vec<String>,
    lnbody: Vec<String>,
    lnbody_active: Vec<String>,
    hcnstart: Vec<String>,
    hcnend: Vec<String>,
    hcnbody: Vec<String>,
    hcnactive: Vec<String>,
    hcndamage: Vec<String>,
    hcnreactive: Vec<String>,
    hlnstart: Vec<String>,
    hlnend: Vec<String>,
    hlnbody: Vec<String>,
    hlnactive: Vec<String>,
    hlnreactive: Vec<String>,
    hlndamage: Vec<String>,
    mine: Vec<String>,
    potion: Vec<String>,
    size: Vec<i32>,
    dst: Vec<JsonValue>,
    dst2: Option<i32>,
    lane_top: Option<u32>,
    expansion_rate: Option<[i32; 2]>,
    line_sources: Vec<Option<String>>,
    line_destinations: Vec<Option<JsonValue>>,
    group: Vec<JsonValue>,
    bpm: Vec<JsonValue>,
    stop: Vec<JsonValue>,
    time: Vec<JsonValue>,
}

#[derive(Default, Clone)]
struct JudgeState {
    images: Vec<JsonValue>,
    numbers: Vec<JsonValue>,
    shift: bool,
    marker_inserted: bool,
    detail_inserted: bool,
}

pub fn load_lr2_csv_skin_value(
    path: &Path,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
) -> Result<LoadedLuaSkinValue> {
    load_lr2_csv_skin_value_with_runtime_options(
        path,
        options,
        files,
        &BTreeMap::from([(90, true)]),
    )
}

pub(super) fn load_lr2_csv_skin_value_with_runtime_options(
    path: &Path,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_options: &BTreeMap<i32, bool>,
) -> Result<LoadedLuaSkinValue> {
    load_lr2_csv_skin_value_with_inherited_assets(
        path,
        options,
        files,
        runtime_options,
        &Default::default(),
    )
}

pub(super) fn load_lr2_csv_skin_value_with_inherited_assets(
    path: &Path,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_options: &BTreeMap<i32, bool>,
    inherited_assets: &crate::Lr2ContinueAssets,
) -> Result<LoadedLuaSkinValue> {
    let context = crate::SkinPathContext::for_entry(path)?;
    load_lr2_csv_skin_value_with_path_context(
        &context,
        options,
        files,
        runtime_options,
        inherited_assets,
    )
}

pub(super) fn load_lr2_csv_skin_value_with_path_context(
    context: &crate::SkinPathContext,
    options: &BTreeMap<String, String>,
    files: &BTreeMap<String, String>,
    runtime_options: &BTreeMap<i32, bool>,
    inherited_assets: &crate::Lr2ContinueAssets,
) -> Result<LoadedLuaSkinValue> {
    let path = context.entry_file();
    tracing::debug!(path = %path.display(), "lr2 skin header load begin");
    let LoadedHeader { mut header, mut dependencies } = load_header_with_context(context, options)?;
    tracing::debug!(path = %path.display(), "lr2 skin header load complete");
    apply_default_play_header_items(&mut header);
    apply_selected_header_options(&mut header, options);
    // Keep the internal options and both CSV passes on the same mode.
    // The header supplies the fallback when no LR2 chart mode is available.
    if matches!(header.skin_type, 0..=4 | 12 | 13) {
        for id in 160..=164 {
            if let Some(&enabled) = runtime_options.get(&id) {
                header.selected_ops.insert(id, enabled);
            }
        }
    }
    let mut builder = CsvBuilder::with_path_context(context, header, files);
    builder.inherited_assets = inherited_assets.clone();
    tracing::debug!(path = %path.display(), "lr2 skin command file read begin");
    let lines = read_csv_lines(path)?;
    tracing::debug!(path = %path.display(), command_count = lines.len(), "lr2 skin command file read complete");
    let mut ops = LR2_FIXED_OPTIONS.into_iter().collect::<HashMap<_, _>>();
    // The snapshot-free API loads the ordinary Play layout. Runtime callers
    // override these defaults for autoplay; replay keeps ordinary Play's layout.
    ops.extend([(32, true), (33, false)]);
    ops.extend(runtime_options.iter().map(|(&id, &value)| (id, value)));
    ops.extend(builder.header.selected_ops.clone());
    if matches!(builder.header.skin_type, 7 | 15) {
        ops.insert(350, true);
        ops.insert(351, false);
    }
    if !builder.header.resolution_fixed {
        tracing::debug!(path = %path.display(), "lr2 skin resolution inference begin");
        if let Some((w, h)) = builder.infer_lr2_resolution(&lines, path, &ops)? {
            (builder.header.w, builder.header.h) = (w, h);
        }
        tracing::debug!(
            path = %path.display(),
            width = builder.header.w,
            height = builder.header.h,
            "lr2 skin resolution inference complete"
        );
    }
    let mut processor = Processor::for_skin(ops, builder.header.skin_type);
    tracing::debug!(path = %path.display(), command_count = lines.len(), "lr2 skin command processing begin");
    processor.process_lines(&lines, path, &mut builder)?;
    tracing::debug!(path = %path.display(), "lr2 skin command processing complete");
    dependencies.option_values.extend(processor.option_dependencies);
    dependencies.option_values.extend(builder.load_time_option_dependencies());
    dependencies.files.extend(builder.file_dependencies.iter().cloned());
    dependencies.loaded_files.extend(builder.loaded_file_dependencies.clone());
    // A fresh load must draw a new random include. Asset caches can still reuse
    // the decoded images, but the constructed document is attempt-specific.
    dependencies.opaque |=
        !builder.include_choices.is_empty() || !builder.custom_file_choices.is_empty();
    let internal_enabled_options = builder.internal_enabled_options();
    tracing::debug!(path = %path.display(), "lr2 skin document finalization begin");
    let (value, warnings) = builder.finish();
    tracing::debug!(path = %path.display(), "lr2 skin document finalization complete");
    Ok(LoadedLuaSkinValue {
        value,
        lua_runtime: None,
        runtime_callback_paths: Vec::new(),
        runtime_draw_paths: Vec::new(),
        warnings,
        files: BTreeMap::new(),
        dependencies,
        internal_enabled_options,
    })
}

/// `#INFORMATION` of an LR2 skin without building its document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lr2SkinInfo {
    pub skin_type: i32,
    pub name: String,
    pub author: String,
    pub has_legacy_all_offset: bool,
    /// Old BMZ play headers synthesized Notes offset at 31 only if it was free.
    pub declares_notes_offset_31: bool,
    /// The skin uses 30 exclusively for other named offsets.
    pub custom_offset_30_only: bool,
}

/// Reads only the header commands, for skin lists. The type and name are the ones a full
/// load reports, but the skin body is not processed.
pub fn load_lr2_csv_skin_info(path: &Path) -> Result<Lr2SkinInfo> {
    load_lr2_csv_skin_info_with_context(&crate::SkinPathContext::for_entry(path)?)
}

pub fn load_lr2_csv_skin_info_with_context(
    context: &crate::SkinPathContext,
) -> Result<Lr2SkinInfo> {
    let LoadedHeader { header, .. } = load_header_with_context(context, &BTreeMap::new())?;
    // Older BMZ added All offset at ID 1 only when the skin did not already use it.
    let has_legacy_all_offset = matches!(header.skin_type, 0 | 1 | 2 | 3 | 4 | 12 | 13)
        && !header.offsets.iter().any(|offset| offset.id == 1);
    let declares_notes_offset_31 =
        header.offsets.iter().any(|offset| offset.id == 31 && offset.name == "Notes offset");
    let custom_offset_30_only = header.offsets.iter().any(|o| o.id == LR2_OFFSET_NOTES)
        && !header.offsets.iter().any(|o| o.id == LR2_OFFSET_NOTES && o.name == "Notes offset");
    Ok(Lr2SkinInfo {
        skin_type: header.skin_type,
        name: header.name,
        author: header.author,
        has_legacy_all_offset,
        declares_notes_offset_31,
        custom_offset_30_only,
    })
}

pub fn load_lr2_csv_skin_dependency_option_values(
    path: &Path,
    options: &BTreeMap<String, String>,
    option_ids: impl IntoIterator<Item = i32>,
) -> Result<BTreeMap<i32, bool>> {
    let LoadedHeader { mut header, .. } = load_header(path, options)?;
    apply_default_play_header_items(&mut header);
    apply_selected_header_options(&mut header, options);
    Ok(option_ids
        .into_iter()
        .map(|option_id| {
            let option_id = option_id.abs();
            (option_id, header.selected_ops.get(&option_id).copied().unwrap_or(option_id == 32))
        })
        .collect())
}

fn load_header(path: &Path, options: &BTreeMap<String, String>) -> Result<LoadedHeader> {
    load_header_with_context(&crate::SkinPathContext::for_entry(path)?, options)
}

fn load_header_with_context(
    context: &crate::SkinPathContext,
    options: &BTreeMap<String, String>,
) -> Result<LoadedHeader> {
    let path = context.entry_file();
    let mut header = Header::default();
    let lines = read_csv_lines(path)?;
    let mut processor = Processor::new(HashMap::new());
    for (command_index, line) in lines.iter().enumerate() {
        tracing::trace!(
            path = %path.display(),
            command_index = command_index + 1,
            command = %line.command,
            "lr2 skin header command begin"
        );
        if !processor.should_execute(line) {
            continue;
        }
        match line.command.as_str() {
            "SETOPTION" => processor.set_option(line, None)?,
            "RESOLUTION" => {
                (header.w, header.h) = lr2_resolution(line);
                header.resolution_fixed = true;
                header.explicit_resolution_dimensions =
                    lr2_resolution_has_explicit_dimensions(line);
            }
            "INFORMATION" => {
                header.skin_type = parse_i32(line.fields.get(1));
                header.name = field(line, 2).to_string();
                header.author = field(line, 3).to_string();
            }
            "FADEOUT" => header.fadeout = parse_i32(line.fields.get(1)),
            "STARTINPUT" => header.input = parse_i32(line.fields.get(1)),
            "SCENETIME" => header.scene = parse_i32(line.fields.get(1)),
            "CLOSE" => header.close = parse_i32(line.fields.get(1)),
            "LOADSTART" => header.loadstart = parse_i32(line.fields.get(1)),
            "LOADEND" => header.loadend = parse_i32(line.fields.get(1)),
            "PLAYSTART" => header.playstart = parse_i32(line.fields.get(1)),
            "JUDGETIMER" => header.judgetimer = parse_i32(line.fields.get(1)),
            "FINISHMARGIN" => header.finishmargin = parse_i32(line.fields.get(1)),
            "CUSTOMOPTION_ADDITION_SETTING" => {
                for (index, enabled) in header.builtin_options.iter_mut().enumerate() {
                    if let Some(value) = line.fields.get(index + 1) {
                        *enabled = parse_i32(Some(value)) != 0;
                    }
                }
            }
            "CUSTOMOPTION" => {
                let name = field(line, 1).to_string();
                let base = parse_i32(line.fields.get(2));
                let items = line
                    .fields
                    .iter()
                    .skip(3)
                    .map(|item| item.trim())
                    .filter(|item| !item.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                if !name.is_empty() && !items.is_empty() {
                    header.options.push(CustomOption { name, base, items });
                }
            }
            "CUSTOMFILE" => {
                let name = field(line, 1).to_string();
                let path = relative_to_skin_directory(
                    context,
                    path.parent().unwrap(),
                    &normalize_lr2_asset_path(field(line, 2)),
                );
                let default = field(line, 3).to_string();
                if !name.is_empty() && !path.is_empty() {
                    header.files.push(CustomFile { name, path, default });
                }
            }
            "CUSTOMOFFSET" => {
                let mut flags = [true; 6];
                for (index, flag) in flags.iter_mut().enumerate() {
                    if line.fields.len() > index + 3 {
                        *flag = parse_i32(line.fields.get(index + 3)) > 0;
                    }
                }
                header.offsets.push(CustomOffset {
                    name: field(line, 1).to_string(),
                    id: parse_i32(line.fields.get(2)),
                    flags,
                });
            }
            _ => {}
        }
    }

    // "Auto" keeps `#RESOLUTION` or infers the canvas of skins that omit it.
    // Older profiles saved "Skin default", which falls back to the first item.
    header.options.push(CustomOption {
        name: "LR2 Resolution (BMZ)".into(),
        base: 99_000,
        items: ["Auto", "640x480", "1280x720", "1920x1080"].map(str::to_string).to_vec(),
    });
    apply_selected_header_options(&mut header, options);
    for (id, dimensions) in [(99_001, (640, 480)), (99_002, (1280, 720)), (99_003, (1920, 1080))] {
        if header.selected_ops.get(&id) == Some(&true) {
            (header.w, header.h) = dimensions;
            header.resolution_fixed = true;
        }
    }
    apply_derived_play_options(&mut header);
    let dependencies = SkinLoadDependencies {
        screen_size: None,
        mixer: None,
        number_values: BTreeMap::new(),
        text_values: BTreeMap::new(),
        option_values: processor.option_dependencies,
        uses_raw_options: false,
        event_index_values: BTreeMap::new(),
        offset_values: BTreeMap::new(),
        offset_id_values: BTreeMap::new(),
        files: BTreeSet::new(),
        random_file_paths: BTreeMap::new(),
        loaded_files: BTreeMap::new(),
        virtual_io_files: BTreeMap::new(),
        opaque: false,
        file_store_span: None,
    };
    Ok(LoadedHeader { header, dependencies })
}

fn lr2_resolution(line: &CsvLine) -> (u32, u32) {
    let width_or_preset = parse_i32(line.fields.get(1));
    let height = parse_i32(line.fields.get(2));
    if width_or_preset > 0 && height > 0 {
        return (width_or_preset as u32, height as u32);
    }

    match width_or_preset {
        1 => (1280, 720),
        2 => (1920, 1080),
        3 => (3840, 2160),
        _ => (640, 480),
    }
}

fn lr2_resolution_has_explicit_dimensions(line: &CsvLine) -> bool {
    parse_i32(line.fields.get(1)) > 0 && parse_i32(line.fields.get(2)) > 0
}

fn apply_selected_header_options(header: &mut Header, options: &BTreeMap<String, String>) {
    for option in &header.options {
        let selected_index = options
            .iter()
            .find(|(name, _)| lr2_option_text_matches(name, &option.name))
            .map(|(_, selected)| selected)
            .and_then(|selected| {
                option.items.iter().position(|item| lr2_option_text_matches(item, selected))
            })
            .unwrap_or(0);
        for (index, _) in option.items.iter().enumerate() {
            header.selected_ops.insert(option.base + index as i32, index == selected_index);
        }
    }
}

fn apply_default_play_header_items(header: &mut Header) {
    if !matches!(header.skin_type, 0 | 1 | 2 | 3 | 4 | 12 | 13) {
        // LR2 sets ops 30/31 from the global BGA size on every screen, and some
        // result skins such as 3R reuse them to pick their layout.
        if header.builtin_options[0] {
            add_builtin_option(header, "BGA Size", 30, &["Normal", "Extend"]);
        }
        return;
    }
    if header.builtin_options[0] {
        add_builtin_option(header, "BGA Size", 30, &["Normal", "Extend"]);
    }
    if header.builtin_options[1] {
        add_builtin_option(header, "Ghost", 34, &["Off", "Type A", "Type B", "Type C"]);
    }
    if header.builtin_options[2] {
        add_builtin_option(header, "Score Graph", 38, &["Off", "On"]);
    }
    if header.builtin_options[3] {
        add_builtin_option(
            header,
            "Judge Detail",
            SKIN_OPTION_BMZ_LR2_JUDGE_DETAIL_OFF,
            &["Off", "EARLY/LATE", "+-ms"],
        );
    }
    add_builtin_offset(header, "All offset(%)", 10, [true, true, true, true, false, false]);
    add_builtin_offset(
        header,
        "Notes offset",
        LR2_OFFSET_NOTES,
        [true, true, true, true, false, true],
    );
    add_builtin_offset(header, "Judge offset", 32, [true, true, true, true, false, true]);
    add_builtin_offset(header, "Judge Detail offset", 33, [true, true, true, true, false, true]);
}

fn apply_derived_play_options(header: &mut Header) {
    if !matches!(header.skin_type, 0 | 1 | 2 | 3 | 4 | 12 | 13) {
        return;
    }

    for op in [160, 161, 162, 163, 164] {
        header.selected_ops.entry(op).or_insert(false);
    }
    let mode_op = match header.skin_type {
        0 | 12 => Some(160),
        1 | 13 => Some(161),
        2 => Some(162),
        3 => Some(163),
        4 => Some(164),
        _ => None,
    };
    if let Some(op) = mode_op {
        header.selected_ops.insert(op, true);
    }

    if header.selected_ops.get(&981).copied().unwrap_or(false) {
        header.selected_ops.entry(965).or_insert(true);
        header.selected_ops.entry(966).or_insert(false);
    }
}

fn add_builtin_option(header: &mut Header, name: &str, base: i32, items: &[&str]) {
    if header.options.iter().any(|option| option.name == name) {
        return;
    }
    header.options.push(CustomOption {
        name: name.to_string(),
        base,
        items: items.iter().map(|item| item.to_string()).collect(),
    });
    header.selected_ops.entry(base).or_insert(true);
    for index in 1..items.len() {
        header.selected_ops.entry(base + index as i32).or_insert(false);
    }
}

fn add_builtin_offset(header: &mut Header, name: &str, id: i32, flags: [bool; 6]) {
    if header.offsets.iter().any(|offset| offset.id == id) {
        return;
    }
    header.offsets.push(CustomOffset { name: name.to_string(), id, flags });
}

#[cfg(test)]
#[path = "lr2/tests/mod.rs"]
mod tests;
