pub mod bms_rs_adapter;
pub mod bmson_adapter;
pub mod bmson_timing;
pub mod decode;
pub mod error;
pub mod intermediate;
pub mod long_note;
pub mod normalize;
pub mod openlr2;
pub(crate) mod openlr2_objects;
mod openlr2_placement;

use std::path::Path;

use crate::lr2_random::Lr2Mt19937;
use crate::model::{ChartSourceFormat, PlayableChart};

pub use self::decode::BmsTextEncoding;
use self::error::{ImportError, ImportWarning};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChartFileFormat {
    Bms,
    Bmson,
    Pms,
}

impl ChartFileFormat {
    const fn source_format(self) -> ChartSourceFormat {
        match self {
            Self::Bms => ChartSourceFormat::Bms,
            Self::Bmson => ChartSourceFormat::Bmson,
            Self::Pms => ChartSourceFormat::Pms,
        }
    }
}

/// Which LR2 chart reader a recording used. This does not affect other rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lr2ReadVersion {
    /// A dynamic branch uses the original clock. PMS also keeps its original layout.
    BeforeConditionalClock,
    /// Dynamic BMS uses LR2 timing. PMS and DSC retain the original lane mapping.
    BeforeNineKeys,
    #[default]
    Current,
}

#[derive(Debug, Clone)]
pub struct ImportResult {
    pub chart: PlayableChart,
    pub warnings: Vec<ImportWarning>,
    /// BMS `#RANDOM` ごとの実際の選択値。BMSON では常に空。
    pub bms_random_choices: Vec<i32>,
    /// BMS `#SWITCH` ごとの実際の選択値。BMSON では常に空。
    pub bms_switch_choices: Vec<u64>,
    /// [`BmsRandomSource::Lr2Seed`] で BMS を読んだとき、`#RANDOM` を解決した後の
    /// 乱数列の続き。LR2 の RANDOM オプションはこの続きでレーンを抽選する。
    /// それ以外の source と BMSON では `None`。
    pub lr2_random_state: Option<Lr2Mt19937>,
}

/// BMS の `#RANDOM` / `#SWITCH` 分岐を選ぶ方法。
///
/// `Choices` はリプレイ時に、記録済みの選択値を出現順に強制するために使う。
/// `Lr2Seed` は LR2 の seed（`0..=0x7ffe`）から LR2 と同じ方式で `#RANDOM` を選ぶ。
/// LR2 は `#SWITCH` を扱わないため、その行は分岐として解釈しない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BmsRandomSource {
    Seed(Option<u64>),
    Choices { random: Vec<i32>, switches: Vec<u64> },
    Lr2Seed(u32),
}

/// 拡張子に応じて BMS / BMSON を import する。
pub fn import_chart(
    path: &Path,
    random_seed: Option<u64>,
    check_resource_existence: bool,
) -> Result<ImportResult, ImportError> {
    import_chart_with_random_source(
        path,
        BmsRandomSource::Seed(random_seed),
        check_resource_existence,
    )
}

/// How import treats the sound and image files a chart refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetLookup {
    /// Resolve each BGA file on disk, trying same-stem alternatives, as playback needs.
    /// With `warn_missing`, also report missing sounds and images as warnings.
    Resolve { warn_missing: bool },
    /// Keep the declared paths and derive BGA kinds from them, without touching the
    /// file system. A library scan stores only metadata and analysis, and a chart with
    /// hundreds of `#BMP` lines would otherwise cost several file lookups per line.
    Declared,
}

impl AssetLookup {
    const fn from_check(check_resource_existence: bool) -> Self {
        Self::Resolve { warn_missing: check_resource_existence }
    }
}

/// 拡張子に応じて BMS / BMSON を import し、BMS の乱数分岐方法を指定する。
pub fn import_chart_with_random_source(
    path: &Path,
    random_source: BmsRandomSource,
    check_resource_existence: bool,
) -> Result<ImportResult, ImportError> {
    import_chart_with_assets(path, random_source, AssetLookup::from_check(check_resource_existence))
}

/// [`import_chart_with_random_source`] with an explicit [`AssetLookup`].
pub fn import_chart_with_assets(
    path: &Path,
    random_source: BmsRandomSource,
    assets: AssetLookup,
) -> Result<ImportResult, ImportError> {
    let bytes = bmz_song_resource::read_file(path)
        .map_err(|source| ImportError::Io { path: path.to_path_buf(), source })?;
    import_chart_bytes_with_assets(path, &bytes, random_source, assets)
}

/// Import original chart bytes, using `path` only for format, diagnostics and asset bases.
/// The identity always hashes `bytes` before decoding or RANDOM processing.
pub fn import_chart_bytes_with_random_source(
    path: &Path,
    bytes: &[u8],
    random_source: BmsRandomSource,
    check_resource_existence: bool,
) -> Result<ImportResult, ImportError> {
    import_chart_bytes_with_assets(
        path,
        bytes,
        random_source,
        AssetLookup::from_check(check_resource_existence),
    )
}

/// [`import_chart_bytes_with_random_source`] with an explicit [`AssetLookup`].
pub fn import_chart_bytes_with_assets(
    path: &Path,
    bytes: &[u8],
    random_source: BmsRandomSource,
    assets: AssetLookup,
) -> Result<ImportResult, ImportError> {
    import_chart_bytes_with_encoding(path, bytes, random_source, assets, None)
}

/// Import with an optional explicit encoding for BMS-family text. Identity hashes the raw bytes.
pub fn import_chart_bytes_with_encoding(
    path: &Path,
    bytes: &[u8],
    random_source: BmsRandomSource,
    assets: AssetLookup,
    encoding: Option<BmsTextEncoding>,
) -> Result<ImportResult, ImportError> {
    let mut warnings = Vec::new();
    let mut bms_random_choices = Vec::new();
    let mut bms_switch_choices = Vec::new();
    let mut lr2_random_state = None;
    let file_format = chart_file_format(path);
    let intermediate = match file_format {
        ChartFileFormat::Bmson => {
            bmson_adapter::import_bmson_bytes_to_intermediate(path, bytes, &mut warnings)?
        }
        ChartFileFormat::Bms => bms_rs_adapter::import_bms_bytes_to_intermediate(
            path,
            (bytes, encoding),
            &random_source,
            &mut bms_random_choices,
            &mut bms_switch_choices,
            &mut lr2_random_state,
            &mut warnings,
        )?,
        ChartFileFormat::Pms => bms_rs_adapter::import_pms_bytes_to_intermediate(
            path,
            (bytes, encoding),
            &random_source,
            &mut bms_random_choices,
            &mut bms_switch_choices,
            &mut lr2_random_state,
            &mut warnings,
        )?,
    };
    let mut chart =
        normalize::normalize_chart_with_assets(path, intermediate, &mut warnings, assets)?;
    chart.metadata.source_format = file_format.source_format();
    if let Some(mut program) = chart.metadata.conditional.take() {
        std::sync::Arc::make_mut(&mut program).set_bga_assets(&chart.bga_assets);
        program.stabilize_default(&mut chart)?;
        chart.sounds = program.all_sounds()?;
        // A UTF-8 BOM hides the first line from OpenLR2. When that line is a directive, the LR2
        // re-read cannot find the branches and keeps BMZ's clock and headers; know it now.
        if file_format != ChartFileFormat::Bmson && bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            let resolved =
                bms_rs_adapter::openlr2_resolved_source(path, bytes, encoding, &random_source)?;
            if program.classify_lines(&resolved).is_none() {
                std::sync::Arc::make_mut(&mut program).set_openlr2_unreadable();
            }
        }
        chart.metadata.conditional = Some(program);
    }
    // Keep the ordinary mode for other rules. A dropped conditional can hide the marker
    // from the LR2 scan, so confirm candidates using the play reader.
    if file_format == ChartFileFormat::Bms && openlr2::has_dsc_marker(bytes) {
        chart.metadata.lr2_dsc = openlr2::reads_lr2_headers_in_play(&chart)
            && openlr2::lr2_play_key_mode(&chart, path, bytes, &random_source, encoding)?
                == bmz_core::lane::KeyMode::K9;
    }
    for message in &chart.metadata.kaleid.diagnostics {
        warnings.push(ImportWarning::ParserDiagnostic {
            code: "KaleidPartial".into(),
            message: message.clone(),
        });
    }
    Ok(ImportResult { chart, warnings, bms_random_choices, bms_switch_choices, lr2_random_state })
}

pub fn import_bms_chart(
    path: &Path,
    random_seed: Option<u64>,
    check_resource_existence: bool,
) -> Result<ImportResult, ImportError> {
    import_chart(path, random_seed, check_resource_existence)
}

/// BMS の `#RANDOM` 分岐方法を指定して import する。
pub fn import_bms_chart_with_random_source(
    path: &Path,
    random_source: BmsRandomSource,
    check_resource_existence: bool,
) -> Result<ImportResult, ImportError> {
    import_chart_with_random_source(path, random_source, check_resource_existence)
}

/// The syntax selected by the importer for this path.
pub fn chart_source_format(path: &Path) -> ChartSourceFormat {
    chart_file_format(path).source_format()
}

fn chart_file_format(path: &Path) -> ChartFileFormat {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
    {
        Some(ext) if ext == "bmson" => ChartFileFormat::Bmson,
        Some(ext) if ext == "pms" => ChartFileFormat::Pms,
        _ => ChartFileFormat::Bms,
    }
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
