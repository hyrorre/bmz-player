use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bmz_chart::model::{PlayableChart, SoundAssetRef};
#[cfg(test)]
use bmz_chart::sound_asset::sound_asset_candidates;
use bmz_chart::sound_asset::sound_candidates_with;
use bmz_chart::volume::volwav_factor;
use thiserror::Error;

pub use crate::decode_limits::ChartDecodeBudget;
use crate::decode_limits::{
    AudioDecodeLimits, DecodeReservation, MAX_CHART_SAMPLE_BYTES, MAX_SAMPLE_BYTES,
};
use crate::engine::AudioEngine;
use crate::sample::{DecodedSample, slice_frame_range};

#[derive(Debug, Error)]
pub enum SampleLoadError {
    #[error("failed to read sample file: {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to decode sample file: {path}: {message}")]
    Decode { path: PathBuf, message: String },

    #[error("audio decode limit exceeded: {path}: {message}")]
    Limit { path: PathBuf, message: String },

    #[error("chart decoded audio exceeds limit {limit_bytes} bytes")]
    ChartLimit { limit_bytes: usize },
    #[error("chart audio load cancelled")]
    Cancelled,
    #[error("sample rate conversion exceeds the per-sound limit")]
    PreconversionLimit,
}

/// Limits and cache policy depend on the original PCM, even after resampling.
#[doc(hidden)]
#[derive(Clone)]
pub struct PreparedSample {
    pub pcm: Arc<DecodedSample>,
    /// Zero when an existing preparation hook does not report provenance.
    pub source_rate: u32,
    pub source_frames: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PcmSizeHint {
    pub source_bytes: usize,
    pub output_bytes: usize,
}

impl PcmSizeHint {
    pub(crate) fn from_layout(
        channels: u16,
        source_rate: u32,
        source_frames: u64,
        output_rate: u32,
    ) -> Option<Self> {
        let limits = AudioDecodeLimits::default();
        limits.check_format(channels, source_rate).ok()?;
        limits.check_format(channels, output_rate).ok()?;
        let source_samples =
            usize::try_from(source_frames.checked_mul(u64::from(channels))?).ok()?;
        limits.check_samples(channels, source_rate, source_samples).ok()?;
        let output_frames = resampled_frame_count(source_frames, source_rate, output_rate);
        let output_samples = usize::try_from(output_frames.saturating_mul(u64::from(channels)))
            .unwrap_or(usize::MAX);
        Some(Self {
            source_bytes: source_samples * size_of::<f32>(),
            output_bytes: output_samples.saturating_mul(size_of::<f32>()),
        })
    }
}

pub trait SampleLoader {
    fn load(&mut self, path: &Path) -> Result<DecodedSample, SampleLoadError>;

    /// Prepared PCM may be shared across loads. Custom loaders retain the same
    /// sanitization, VOLWAV and resampling rules through this default method.
    fn load_for_engine(
        &mut self,
        path: &Path,
        volwav: f32,
        output_rate: u32,
    ) -> Result<Arc<DecodedSample>, SampleLoadError> {
        prepare_default(self, path, volwav, output_rate, None)
    }

    /// Use the shared preparation with a budget. Override this method to
    /// customize preparation for chart loads, which always pass a budget.
    fn load_for_engine_with_budget(
        &mut self,
        path: &Path,
        volwav: f32,
        output_rate: u32,
        budget: &ChartDecodeBudget,
    ) -> Result<Arc<DecodedSample>, SampleLoadError> {
        prepare_default(self, path, volwav, output_rate, Some(budget))
    }

    /// Cache-aware preparation. Implement this to customize the shared
    /// budgeted and unbudgeted paths while retaining PCM provenance.
    #[doc(hidden)]
    fn prepare_sample(
        &mut self,
        path: &Path,
        volwav: f32,
        output_rate: u32,
        budget: Option<&ChartDecodeBudget>,
    ) -> Result<PreparedSample, SampleLoadError> {
        let pcm = match budget {
            Some(budget) => self.load_for_engine_with_budget(path, volwav, output_rate, budget)?,
            None => self.load_for_engine(path, volwav, output_rate)?,
        };
        Ok(PreparedSample { pcm, source_rate: 0, source_frames: 0 })
    }

    /// 音声全体をデコードせずに取得できる場合の再生時間ヒント (ms)。
    /// 時間不明なローダーは `None` を返す。
    fn duration_ms_hint(&mut self, _path: &Path) -> Option<i64> {
        None
    }

    /// Estimate the source and resampled PCM sizes without decoding. The
    /// chart loader uses this only to choose which bounded load to try first.
    fn resampled_bytes_hint(
        &mut self,
        _path: &Path,
        _volwav: f32,
        _output_rate: u32,
    ) -> Option<PcmSizeHint> {
        None
    }
}

fn prepare_default(
    loader: &mut (impl SampleLoader + ?Sized),
    path: &Path,
    volwav: f32,
    output_rate: u32,
    budget: Option<&ChartDecodeBudget>,
) -> Result<Arc<DecodedSample>, SampleLoadError> {
    let mut reservation = DecodeReservation::new(budget);
    reservation.check().map_err(|message| limit_error(path, message))?;
    let mut sample = loader.load(path)?;
    sample.sanitize_pcm(path);
    let prepared = prepare_sanitized_sample(sample, path, volwav, output_rate, &mut reservation)?;
    reservation.commit();
    Ok(prepared.pcm)
}

#[derive(Debug, Default)]
pub struct WavSampleLoader;

impl SampleLoader for WavSampleLoader {
    fn load(&mut self, path: &Path) -> Result<DecodedSample, SampleLoadError> {
        self.load_with_limits(path, AudioDecodeLimits::default(), &mut DecodeReservation::new(None))
    }

    fn load_for_engine(
        &mut self,
        path: &Path,
        volwav: f32,
        output_rate: u32,
    ) -> Result<Arc<DecodedSample>, SampleLoadError> {
        self.prepare_sample(path, volwav, output_rate, None).map(|sample| sample.pcm)
    }

    fn load_for_engine_with_budget(
        &mut self,
        path: &Path,
        volwav: f32,
        output_rate: u32,
        budget: &ChartDecodeBudget,
    ) -> Result<Arc<DecodedSample>, SampleLoadError> {
        self.prepare_sample(path, volwav, output_rate, Some(budget)).map(|sample| sample.pcm)
    }

    fn prepare_sample(
        &mut self,
        path: &Path,
        volwav: f32,
        output_rate: u32,
        budget: Option<&ChartDecodeBudget>,
    ) -> Result<PreparedSample, SampleLoadError> {
        let mut reservation = DecodeReservation::new(budget);
        let sample = self.load_with_limits(path, AudioDecodeLimits::default(), &mut reservation)?;
        let prepared =
            prepare_sanitized_sample(sample, path, volwav, output_rate, &mut reservation)?;
        reservation.commit();
        Ok(prepared)
    }

    fn resampled_bytes_hint(
        &mut self,
        path: &Path,
        _volwav: f32,
        output_rate: u32,
    ) -> Option<PcmSizeHint> {
        probe_wav_pcm_layout(path)?.size_hint(output_rate)
    }
}

impl WavSampleLoader {
    pub(crate) fn load_with_limits(
        &mut self,
        path: &Path,
        limits: AudioDecodeLimits,
        reservation: &mut DecodeReservation<'_>,
    ) -> Result<DecodedSample, SampleLoadError> {
        reservation.check().map_err(|message| limit_error(path, message))?;
        // Native PCM needs at most one encoded byte per decoded f32 byte.
        // Leave room for container metadata while bounding the initial read.
        const MAX_NATIVE_WAV_INPUT_BYTES: usize = MAX_SAMPLE_BYTES + 16 * 1024 * 1024;
        let bytes = read_native_wav_input(path, MAX_NATIVE_WAV_INPUT_BYTES)?;
        let mut sample = decode_wav(path, &bytes, limits, reservation)?;
        sample.sanitize_pcm(path);
        Ok(sample)
    }
}

fn read_native_wav_input(path: &Path, limit: usize) -> Result<Arc<[u8]>, SampleLoadError> {
    let io_error = |source| SampleLoadError::Io { path: path.into(), source };
    let too_large = || decode_error(path, format!("native WAV input exceeds limit {limit} bytes"));
    if bmz_song_resource::file_len(path).is_some_and(|size| size > limit as u64) {
        return Err(too_large());
    }
    if let Some(bytes) = bmz_song_resource::read(path) {
        let bytes = bytes.map_err(io_error)?;
        return if bytes.len() <= limit { Ok(bytes) } else { Err(too_large()) };
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(io_error)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() > limit {
        return Err(too_large());
    }
    Ok(Arc::from(bytes))
}

#[derive(Debug, Clone)]
pub struct LoadedSampleReport {
    pub path: PathBuf,
    pub status: LoadedSampleStatus,
}

#[derive(Debug, Clone)]
pub enum LoadedSampleStatus {
    Loaded,
    Failed(String),
}

#[derive(Debug, Clone)]
enum CachedDecode {
    Loaded(Arc<DecodedSample>),
    Failed(String),
}

struct ChartLoadState {
    resolver: bmz_song_resource::FileResolver,
    resolved: HashMap<PathBuf, Option<PathBuf>>,
    decoded: HashMap<PathBuf, CachedDecode>,
    budget: Arc<ChartDecodeBudget>,
}

impl ChartLoadState {
    fn new(budget: Arc<ChartDecodeBudget>) -> Self {
        Self {
            resolver: Default::default(),
            resolved: HashMap::new(),
            decoded: HashMap::new(),
            budget,
        }
    }
}

pub fn load_chart_samples(
    engine: &mut AudioEngine,
    chart: &PlayableChart,
    loader: &mut dyn SampleLoader,
) -> Result<Vec<LoadedSampleReport>, SampleLoadError> {
    load_chart_samples_with_progress(engine, chart, loader, |_, _| {})
}

pub fn load_chart_samples_with_progress(
    engine: &mut AudioEngine,
    chart: &PlayableChart,
    loader: &mut dyn SampleLoader,
    on_progress: impl FnMut(usize, usize),
) -> Result<Vec<LoadedSampleReport>, SampleLoadError> {
    load_with_chart_rate_fallback(
        engine.output_sample_rate(),
        MAX_CHART_SAMPLE_BYTES,
        ChartLoadOrder::OutputRate,
        on_progress,
        |budget, progress| {
            progress(0, chart.sounds.len());
            load_chart_samples_in_order(
                engine,
                chart,
                loader,
                ChartLoadState::new(budget),
                0,
                progress,
                &|| false,
            )
        },
    )
}

/// Decodes sound files on several threads before [`load_chart_samples_with_progress`]'s
/// ordered pass. Each worker builds its own loader; a worker can also adjust its thread,
/// e.g. lower its priority while the Select screen plays audio.
#[derive(Clone, Copy)]
pub struct ParallelSampleDecode<'a> {
    pub threads: usize,
    pub make_loader: &'a (dyn Fn() -> Box<dyn SampleLoader + Send> + Sync),
}

/// [`load_chart_samples_with_progress`] with the first candidate of every declared sound
/// decoded in parallel. The ordered pass then installs the same regions and decodes later
/// candidates only where the first one failed, so the result matches the sequential load.
pub fn load_chart_samples_parallel_with_progress(
    engine: &mut AudioEngine,
    chart: &PlayableChart,
    decode: ParallelSampleDecode<'_>,
    on_progress: impl FnMut(usize, usize),
) -> Result<Vec<LoadedSampleReport>, SampleLoadError> {
    load_chart_samples_parallel_cancellable(engine, chart, decode, on_progress, || false)
}

pub fn load_chart_samples_parallel_cancellable(
    engine: &mut AudioEngine,
    chart: &PlayableChart,
    decode: ParallelSampleDecode<'_>,
    on_progress: impl FnMut(usize, usize),
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Vec<LoadedSampleReport>, SampleLoadError> {
    let output_rate = engine.output_sample_rate();
    let order = if output_rate > 48_000 {
        projected_chart_load_order(chart, decode, output_rate, MAX_CHART_SAMPLE_BYTES, &cancelled)
    } else {
        ChartLoadOrder::OutputRate
    };
    check_cancelled(&cancelled)?;
    load_with_chart_rate_fallback(
        output_rate,
        MAX_CHART_SAMPLE_BYTES,
        order,
        on_progress,
        |budget, progress| {
            load_chart_samples_parallel_with_budget(
                engine, chart, decode, progress, budget, &cancelled,
            )
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChartLoadOrder {
    OutputRate,
    SourceRate { oversized_conversion: bool },
}

fn projected_chart_load_order(
    chart: &PlayableChart,
    decode: ParallelSampleDecode<'_>,
    output_rate: u32,
    limit: usize,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> ChartLoadOrder {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let paths: HashSet<_> = chart.sounds.iter().map(|sound| &sound.path).collect();
    let paths = paths.into_iter().collect::<Vec<_>>();
    let threads = decode.threads.max(1).min(paths.len());
    let resolver = bmz_song_resource::FileResolver::default();
    let seen = Mutex::new(HashSet::new());
    let next = AtomicUsize::new(0);
    let projected = AtomicUsize::new(0);
    let oversized_conversion = AtomicBool::new(false);
    let volwav = volwav_factor(chart.metadata.volwav_percent);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut loader = (decode.make_loader)();
                while !cancelled() && projected.load(Ordering::Relaxed) <= limit {
                    let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                    let Some(path) = sound_candidates_with(&resolver, path).next() else {
                        continue;
                    };
                    let unique = seen.lock().unwrap().insert(path.clone());
                    if unique
                        && let Some(hint) = loader.resampled_bytes_hint(&path, volwav, output_rate)
                        && hint.source_bytes <= MAX_SAMPLE_BYTES
                    {
                        let bytes = if hint.output_bytes > MAX_SAMPLE_BYTES {
                            oversized_conversion.store(true, Ordering::Relaxed);
                            limit.saturating_add(1)
                        } else {
                            hint.output_bytes
                        };
                        let _ =
                            projected.try_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                                Some(total.saturating_add(bytes))
                            });
                    }
                }
            });
        }
    });
    if projected.load(Ordering::Relaxed) > limit {
        ChartLoadOrder::SourceRate {
            oversized_conversion: oversized_conversion.load(Ordering::Relaxed),
        }
    } else {
        ChartLoadOrder::OutputRate
    }
}

fn load_with_chart_rate_fallback(
    output_rate: u32,
    limit: usize,
    order: ChartLoadOrder,
    mut on_progress: impl FnMut(usize, usize),
    mut load: impl FnMut(
        Arc<ChartDecodeBudget>,
        &mut dyn FnMut(usize, usize),
    ) -> Result<Vec<LoadedSampleReport>, SampleLoadError>,
) -> Result<Vec<LoadedSampleReport>, SampleLoadError> {
    let mut reported = None;
    let mut progress = |done, total| {
        if reported.is_none_or(|previous| done > previous) {
            reported = Some(done);
            on_progress(done, total);
        }
    };
    let native_first = matches!(order, ChartLoadOrder::SourceRate { .. });
    if native_first {
        tracing::info!(
            output_rate,
            limit,
            "keeping chart audio at source sample rates based on metadata"
        );
    }
    let budget = Arc::new(if native_first {
        ChartDecodeBudget::with_source_rates(limit, output_rate)
    } else {
        ChartDecodeBudget::at_output_rate(limit, output_rate)
    });
    let result = load(budget.clone(), &mut progress);
    let retry_prepared = matches!(result, Err(SampleLoadError::ChartLimit { .. }))
        && match order {
            ChartLoadOrder::SourceRate { oversized_conversion } => {
                oversized_conversion || budget.can_downsample()
            }
            ChartLoadOrder::OutputRate => false,
        };
    let per_sound_conversion_limit = matches!(result, Err(SampleLoadError::PreconversionLimit));
    let retry_native = !native_first
        && (per_sound_conversion_limit
            || matches!(result, Err(SampleLoadError::ChartLimit { .. }))
                && budget.may_fit_at_source_rate());
    drop(budget);
    if retry_prepared {
        tracing::info!(output_rate, limit, "retrying chart audio with per-sound conversion limits");
        return load(Arc::new(ChartDecodeBudget::new(limit)), &mut progress);
    }
    if retry_native {
        tracing::info!(output_rate, limit, "retrying chart audio at source sample rates");
        let result =
            load(Arc::new(ChartDecodeBudget::with_source_rates(limit, output_rate)), &mut progress);
        if per_sound_conversion_limit && matches!(result, Err(SampleLoadError::ChartLimit { .. })) {
            // The whole bank also cannot fit at source rates. As before, allow
            // usable extension fallbacks and skip individually oversized PCM.
            return load(Arc::new(ChartDecodeBudget::new(limit)), &mut progress);
        }
        return result;
    }
    result
}

fn load_chart_samples_parallel_with_budget(
    engine: &mut AudioEngine,
    chart: &PlayableChart,
    decode: ParallelSampleDecode<'_>,
    mut on_progress: impl FnMut(usize, usize),
    budget: Arc<ChartDecodeBudget>,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<LoadedSampleReport>, SampleLoadError> {
    check_cancelled(cancelled)?;
    let total = chart.sounds.len();
    on_progress(0, total);
    let volwav = volwav_factor(chart.metadata.volwav_percent);
    let output_rate = engine.output_sample_rate();
    let mut seen = HashSet::new();
    let paths: Vec<&PathBuf> =
        chart.sounds.iter().map(|asset| &asset.path).filter(|path| seen.insert(*path)).collect();
    let mut state = ChartLoadState::new(budget);
    let mut progress = 0;
    let threads = decode.threads.min(paths.len());
    if threads > 1 {
        // Candidate stat calls are significant even on a PCM cache hit. Resolve
        // them on the same workers; deduplicate shared first candidates before
        // decoding so fallback aliases still decode only once.
        let shared = std::sync::Mutex::new(HashMap::<
            PathBuf,
            Arc<std::sync::OnceLock<CachedDecode>>,
        >::new());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            for _ in 0..threads {
                let sender = sender.clone();
                let resolver = &state.resolver;
                let (next, paths, shared, budget) = (&next, &paths, &shared, &state.budget);
                scope.spawn(move || {
                    let mut loader = (decode.make_loader)();
                    loop {
                        if cancelled() || budget.check().is_err() {
                            break;
                        }
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(path) = paths.get(index) else {
                            break;
                        };
                        let decoded = sound_candidates_with(resolver, path).next().map(|first| {
                            let cell =
                                shared.lock().unwrap().entry(first.clone()).or_default().clone();
                            let decoded = cell
                                .get_or_init(|| {
                                    decode_for_engine(
                                        &mut *loader,
                                        &first,
                                        volwav,
                                        output_rate,
                                        budget,
                                    )
                                })
                                .clone();
                            (first, decoded)
                        });
                        if sender.send(((*path).clone(), decoded)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(sender);
            // Report decode progress in sound units; the ordered pass continues from here.
            for (done, (path, decoded)) in receiver.iter().enumerate() {
                if let Some((first, decoded)) = decoded {
                    // A failed first candidate still needs the ordered fallback pass.
                    if matches!(decoded, CachedDecode::Loaded(_)) {
                        state.resolved.insert(path, Some(first.clone()));
                    }
                    state.decoded.insert(first, decoded);
                } else {
                    state.resolved.insert(path, None);
                }
                let reached = (done + 1) * total / paths.len();
                if reached > progress && reached < total {
                    progress = reached;
                    on_progress(progress, total);
                }
            }
        });
    }
    let mut fallback = (decode.make_loader)();
    load_chart_samples_in_order(
        engine,
        chart,
        &mut *fallback,
        state,
        progress,
        on_progress,
        cancelled,
    )
}

fn check_cancelled(cancelled: &dyn Fn() -> bool) -> Result<(), SampleLoadError> {
    if cancelled() { Err(SampleLoadError::Cancelled) } else { Ok(()) }
}

fn load_chart_samples_in_order(
    engine: &mut AudioEngine,
    chart: &PlayableChart,
    loader: &mut dyn SampleLoader,
    mut state: ChartLoadState,
    reported: usize,
    mut on_progress: impl FnMut(usize, usize),
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<LoadedSampleReport>, SampleLoadError> {
    let volwav = volwav_factor(chart.metadata.volwav_percent);
    let output_rate = engine.output_sample_rate();
    let total = chart.sounds.len();
    let mut reports = Vec::with_capacity(total);
    for (index, asset) in chart.sounds.iter().enumerate() {
        check_cancelled(cancelled)?;
        if state.budget.check().is_err() {
            break;
        }
        let report = load_asset(asset, loader, volwav, output_rate, &mut state);
        if index + 1 > reported && index + 1 < total {
            on_progress(index + 1, total);
        }
        reports.push(report);
    }
    check_cancelled(cancelled)?;
    if state.budget.wants_source_rates() {
        return Err(SampleLoadError::PreconversionLimit);
    }
    if state.budget.check().is_err() {
        return Err(SampleLoadError::ChartLimit { limit_bytes: state.budget.limit() });
    }
    state.budget.cache_writes.publish();
    let conditional_bmson = chart.metadata.conditional.is_some()
        && chart.metadata.source_format == bmz_chart::model::ChartSourceFormat::Bmson;
    for (asset, report) in chart.sounds.iter().zip(&reports) {
        if matches!(report.status, LoadedSampleStatus::Loaded)
            && let CachedDecode::Loaded(source) = &state.decoded[&report.path]
        {
            // A conditional BMSON voice selects its own slice when scheduled.
            let (start, end) = asset
                .slice
                .filter(|_| !conditional_bmson)
                .map_or((0, source.frame_count()), |slice| slice_frame_range(source, slice));
            engine.insert_shared_sample_region(asset.id, source.clone(), start, end);
        }
    }
    if total > reported {
        on_progress(total, total);
    }
    Ok(reports)
}

/// Decodes one file into the engine's form: sanitized PCM with VOLWAV applied once and
/// normally resampled to the output rate.
fn decode_for_engine(
    loader: &mut dyn SampleLoader,
    path: &Path,
    volwav: f32,
    output_rate: u32,
    budget: &ChartDecodeBudget,
) -> CachedDecode {
    match loader.load_for_engine_with_budget(path, volwav, output_rate, budget) {
        Ok(sample) => CachedDecode::Loaded(sample),
        Err(error) => CachedDecode::Failed(error.to_string()),
    }
}

/// Both built-in decoders already sanitize PCM in `load_with_limits`. Custom
/// loaders do it in the default `load_for_engine` before sharing this path.
pub(crate) fn prepare_sanitized_sample(
    mut sample: DecodedSample,
    path: &Path,
    volwav: f32,
    output_rate: u32,
    reservation: &mut DecodeReservation<'_>,
) -> Result<PreparedSample, SampleLoadError> {
    let limits = AudioDecodeLimits::default();
    limits
        .check_samples(sample.channels, sample.sample_rate, sample.frames.len())
        .map_err(|message| limit_error(path, message))?;
    let source_rate = sample.sample_rate;
    let source_frames = sample.frame_count() as u64;
    reservation.observe_source_rate(source_rate);
    sample.apply_gain(volwav);
    limits
        .check_format(sample.channels, output_rate)
        .map_err(|message| limit_error(path, message))?;
    if sample.sample_rate != output_rate && !reservation.preserves_source_rate() {
        if sample.frames.is_empty() {
            sample.sample_rate = output_rate;
        } else {
            let samples = output_sample_count(&sample, output_rate)
                .ok_or_else(|| limit_error(path, "resampled PCM length exceeds usize"))?;
            if let Err(message) = limits.check_samples(sample.channels, output_rate, samples) {
                if output_rate > sample.sample_rate {
                    reservation.observe_conversion_limit();
                }
                return Err(limit_error(path, message));
            }
            if let Err(message) = reservation.resize(
                sample.frames.capacity().saturating_add(samples).saturating_mul(size_of::<f32>()),
            ) {
                reservation.observe_failed_conversion_reservation();
                return Err(limit_error(path, message));
            }
            sample = sample.resampled_to(output_rate);
        }
    }
    reservation
        .resize(sample.frames.capacity() * size_of::<f32>())
        .map_err(|message| limit_error(path, message))?;
    Ok(PreparedSample { pcm: Arc::new(sample), source_rate, source_frames })
}

pub(crate) fn output_sample_count(sample: &DecodedSample, output_rate: u32) -> Option<usize> {
    let frames =
        resampled_frame_count(sample.frame_count() as u64, sample.sample_rate, output_rate);
    usize::try_from(frames.saturating_mul(u64::from(sample.channels))).ok()
}

fn resampled_frame_count(frames: u64, source_rate: u32, output_rate: u32) -> u64 {
    if frames == 0 {
        0
    } else {
        (frames.saturating_mul(u64::from(output_rate)) / u64::from(source_rate)).max(1)
    }
}

fn load_asset(
    asset: &SoundAssetRef,
    loader: &mut dyn SampleLoader,
    volwav: f32,
    output_rate: u32,
    state: &mut ChartLoadState,
) -> LoadedSampleReport {
    // Cache the successful candidate (or final error) for every slice of the
    // same declaration. Never probe alternative extensions after success.
    let path = state.resolved.entry(asset.path.clone()).or_insert_with(|| {
        let mut last = None;
        for path in sound_candidates_with(&state.resolver, &asset.path) {
            if state.budget.check().is_err() {
                break;
            }
            let decoded = state.decoded.entry(path.clone()).or_insert_with(|| {
                decode_for_engine(loader, &path, volwav, output_rate, &state.budget)
            });
            last = Some(path);
            if matches!(decoded, CachedDecode::Loaded(_)) {
                break;
            }
        }
        last
    });
    let Some(path) = path else {
        let error = SampleLoadError::Io {
            path: asset.path.clone(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "sample file not found"),
        };
        return LoadedSampleReport {
            path: asset.path.clone(),
            status: LoadedSampleStatus::Failed(error.to_string()),
        };
    };
    let status = match &state.decoded[path] {
        CachedDecode::Failed(error) => LoadedSampleStatus::Failed(error.clone()),
        CachedDecode::Loaded(_) => LoadedSampleStatus::Loaded,
    };
    LoadedSampleReport { path: path.clone(), status }
}

fn decode_wav(
    path: &Path,
    bytes: &[u8],
    limits: AudioDecodeLimits,
    reservation: &mut DecodeReservation<'_>,
) -> Result<DecodedSample, SampleLoadError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(decode_error(path, "not a RIFF/WAVE file"));
    }

    let mut offset = 12;
    let mut format: Option<WavFormat> = None;
    let mut data: Option<&[u8]> = None;

    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let len = le_u32(&bytes[offset + 4..offset + 8]) as usize;
        offset += 8;
        if offset + len > bytes.len() {
            return Err(decode_error(path, "chunk extends past end of file"));
        }

        let chunk = &bytes[offset..offset + len];
        match id {
            b"fmt " => format = Some(parse_wav_format(path, chunk)?),
            b"data" => data = Some(chunk),
            _ => {}
        }
        offset += len + (len % 2);
    }

    let format = format.ok_or_else(|| decode_error(path, "missing fmt chunk"))?;
    let data = data.ok_or_else(|| decode_error(path, "missing data chunk"))?;
    let bytes_per_sample = format.bytes_per_sample().ok_or_else(|| {
        decode_error(
            path,
            format!(
                "unsupported WAV format {} with {} bits per sample",
                format.audio_format, format.bits_per_sample
            ),
        )
    })?;
    let samples = data.len() / bytes_per_sample;
    limits
        .check_samples(format.channels, format.sample_rate, samples)
        .map_err(|message| limit_error(path, message))?;
    reservation.observe_source_rate(format.sample_rate);
    reservation.resize(samples * size_of::<f32>()).map_err(|message| limit_error(path, message))?;
    let frames = decode_wav_frames(path, format, data, reservation)?;
    Ok(DecodedSample { channels: format.channels, sample_rate: format.sample_rate, frames })
}

#[derive(Debug, Clone, Copy)]
struct WavFormat {
    audio_format: u16,
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u16,
}

impl WavFormat {
    fn bytes_per_sample(self) -> Option<usize> {
        match (self.audio_format, self.bits_per_sample) {
            (1, 8) => Some(1),
            (1, 16) => Some(2),
            (3, 32) => Some(4),
            _ => None,
        }
    }
}

pub(crate) struct WavPcmLayout {
    format: WavFormat,
    frames: u64,
}

impl WavPcmLayout {
    pub(crate) fn duration_ms(self) -> Option<i64> {
        let ms = self.frames.checked_mul(1_000)?.checked_div(u64::from(self.format.sample_rate))?;
        i64::try_from(ms).ok()
    }

    pub(crate) fn size_hint(self, output_rate: u32) -> Option<PcmSizeHint> {
        PcmSizeHint::from_layout(
            self.format.channels,
            self.format.sample_rate,
            self.frames,
            output_rate,
        )
    }
}

pub(crate) fn probe_wav_pcm_layout(path: &Path) -> Option<WavPcmLayout> {
    if let Some(bytes) = bmz_song_resource::read(path) {
        let bytes = bytes.ok()?;
        probe_wav_chunks(path, Cursor::new(bytes.as_ref()), bytes.len() as u64)
    } else {
        let file = std::fs::File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        probe_wav_chunks(path, BufReader::with_capacity(256, file), len)
    }
}

fn probe_wav_chunks(path: &Path, mut reader: impl Read + Seek, len: u64) -> Option<WavPcmLayout> {
    let mut header = [0; 12];
    reader.read_exact(&mut header).ok()?;
    let end = u64::from(le_u32(&header[4..8])) + 8;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" || !(12..=len).contains(&end) {
        return None;
    }

    let mut offset = 12;
    let mut format = None;
    let mut data_bytes = None;
    // Walk the chunk headers without reading the PCM. Unusual WAV files can
    // still use FFmpeg's metadata probe.
    for _ in 0..64 {
        if offset == end {
            let format: WavFormat = format?;
            let frame_bytes = (format.bytes_per_sample()? * usize::from(format.channels)) as u64;
            let data_bytes: u64 = data_bytes?;
            return data_bytes
                .is_multiple_of(frame_bytes)
                .then(|| WavPcmLayout { format, frames: data_bytes / frame_bytes });
        }
        if offset + 8 > end {
            return None;
        }
        let mut chunk = [0; 8];
        reader.read_exact(&mut chunk).ok()?;
        let size = u64::from(le_u32(&chunk[4..8]));
        let padded_size = size + (size % 2);
        offset += 8 + padded_size;
        if offset > end {
            return None;
        }
        let consumed = match &chunk[..4] {
            b"fmt " if format.is_none() && size >= 16 => {
                let mut bytes = [0; 16];
                reader.read_exact(&mut bytes).ok()?;
                let parsed = parse_wav_format(path, &bytes).ok()?;
                parsed.bytes_per_sample()?;
                format = Some(parsed);
                16
            }
            b"data" if data_bytes.is_none() => {
                data_bytes = Some(size);
                0
            }
            b"fmt " | b"data" => return None,
            _ => 0,
        };
        let skip = padded_size - consumed;
        if skip != 0 {
            reader.seek_relative(skip as i64).ok()?;
        }
    }
    None
}

fn parse_wav_format(path: &Path, chunk: &[u8]) -> Result<WavFormat, SampleLoadError> {
    if chunk.len() < 16 {
        return Err(decode_error(path, "fmt chunk is too short"));
    }

    let format = WavFormat {
        audio_format: le_u16(&chunk[0..2]),
        channels: le_u16(&chunk[2..4]),
        sample_rate: le_u32(&chunk[4..8]),
        bits_per_sample: le_u16(&chunk[14..16]),
    };

    if format.channels == 0 {
        return Err(decode_error(path, "channel count is zero"));
    }

    Ok(format)
}

fn decode_wav_frames(
    path: &Path,
    format: WavFormat,
    data: &[u8],
    reservation: &DecodeReservation<'_>,
) -> Result<Vec<f32>, SampleLoadError> {
    match (format.audio_format, format.bits_per_sample) {
        (1, 8) => collect_wav_samples(
            path,
            data.iter().map(|sample| (*sample as f32 - 128.0) / 128.0),
            reservation,
        ),
        (1, 16) => {
            if !data.len().is_multiple_of(2) {
                return Err(decode_error(path, "16-bit PCM data length is odd"));
            }
            collect_wav_samples(
                path,
                data.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|sample| i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32768.0),
                reservation,
            )
        }
        (3, 32) => {
            if !data.len().is_multiple_of(4) {
                return Err(decode_error(path, "32-bit float data length is not divisible by 4"));
            }
            collect_wav_samples(
                path,
                data.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|sample| f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]])),
                reservation,
            )
        }
        _ => Err(decode_error(
            path,
            format!(
                "unsupported WAV format {} with {} bits per sample",
                format.audio_format, format.bits_per_sample
            ),
        )),
    }
}

fn collect_wav_samples(
    path: &Path,
    mut samples: impl ExactSizeIterator<Item = f32>,
    reservation: &DecodeReservation<'_>,
) -> Result<Vec<f32>, SampleLoadError> {
    const WAV_SAMPLE_BATCH: usize = 4096;
    let count = samples.len();
    let mut frames = Vec::with_capacity(count);
    while frames.len() < count {
        reservation.check().map_err(|message| limit_error(path, message))?;
        frames.extend(samples.by_ref().take(WAV_SAMPLE_BATCH));
    }
    Ok(frames)
}

fn decode_error(path: &Path, message: impl Into<String>) -> SampleLoadError {
    SampleLoadError::Decode { path: path.to_path_buf(), message: message.into() }
}

fn limit_error(path: &Path, message: impl Into<String>) -> SampleLoadError {
    SampleLoadError::Limit { path: path.to_path_buf(), message: message.into() }
}

fn le_u16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn le_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use bmz_chart::hash::compute_chart_identity;
    use bmz_chart::model::{ChartMetadata, PlayableChart, SoundAssetRef, SoundSlice};
    use bmz_core::ids::SoundId;
    use bmz_core::time::TimeUs;

    use super::*;

    #[test]
    fn native_wav_input_read_is_bounded_and_accepts_the_exact_limit() {
        let path = write_temp_wav(&[wav_header(1, 1, 48_000, 16, 2).as_slice(), &[0; 2]]);
        let size = std::fs::metadata(&path).unwrap().len() as usize;
        assert_eq!(read_native_wav_input(&path, size).unwrap().len(), size);
        assert!(
            read_native_wav_input(&path, size - 1)
                .unwrap_err()
                .to_string()
                .contains("input exceeds limit")
        );
    }

    #[derive(Default)]
    struct TestLoader {
        samples: HashMap<PathBuf, DecodedSample>,
        failures: HashMap<PathBuf, String>,
        attempts: Vec<PathBuf>,
    }

    impl SampleLoader for TestLoader {
        fn load(&mut self, path: &Path) -> Result<DecodedSample, SampleLoadError> {
            self.attempts.push(path.to_path_buf());
            if let Some(message) = self.failures.get(path) {
                return Err(SampleLoadError::Decode {
                    path: path.to_path_buf(),
                    message: message.clone(),
                });
            }
            self.samples.get(path).cloned().ok_or_else(|| SampleLoadError::Decode {
                path: path.to_path_buf(),
                message: "missing test sample".to_string(),
            })
        }
    }

    #[test]
    fn parallel_budget_stops_remaining_real_wav_decodes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct CountingWav(Arc<AtomicUsize>);
        impl SampleLoader for CountingWav {
            fn load(&mut self, path: &Path) -> Result<DecodedSample, SampleLoadError> {
                WavSampleLoader.load(path)
            }
            fn load_for_engine_with_budget(
                &mut self,
                path: &Path,
                gain: f32,
                rate: u32,
                budget: &ChartDecodeBudget,
            ) -> Result<Arc<DecodedSample>, SampleLoadError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                WavSampleLoader.load_for_engine_with_budget(path, gain, rate, budget)
            }
        }
        let directory = temp_dir("parallel-budget");
        let sounds = (0..32)
            .map(|id| {
                let path = directory.path().join(format!("{id}.wav"));
                let mut bytes = wav_header(1, 1, 48_000, 16, 96_000);
                bytes.resize(bytes.len() + 96_000, 0);
                std::fs::write(&path, bytes).unwrap();
                SoundAssetRef { id: SoundId(id), path, slice: None }
            })
            .collect();
        let chart = chart_with_sounds(sounds);
        let attempted = Arc::new(AtomicUsize::new(0));
        let make = || Box::new(CountingWav(attempted.clone())) as Box<dyn SampleLoader + Send>;
        let mut engine = AudioEngine::new(48_000);
        let error = load_chart_samples_parallel_with_budget(
            &mut engine,
            &chart,
            ParallelSampleDecode { threads: 4, make_loader: &make },
            |_, _| {},
            Arc::new(ChartDecodeBudget::new(48_000 * size_of::<f32>())),
            &|| false,
        )
        .unwrap_err();
        assert!(matches!(error, SampleLoadError::ChartLimit { .. }));
        assert!(attempted.load(Ordering::Relaxed) <= 4);
        assert_eq!(engine.samples.region_count(), 0);
    }

    #[test]
    fn fallback_budget_failure_restores_the_existing_sample_bank() {
        let directory = temp_dir("fallback-budget");
        let paths = [directory.path().join("one.wav"), directory.path().join("two.wav")];
        let mut loader = TestLoader::default();
        for path in &paths {
            std::fs::write(path, b"stub").unwrap();
            loader.samples.insert(
                path.clone(),
                DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.5; 2] },
            );
        }
        let chart = chart_with_sounds(
            paths
                .into_iter()
                .enumerate()
                .map(|(id, path)| SoundAssetRef { id: SoundId(id as u32), path, slice: None })
                .collect(),
        );
        let mut engine = AudioEngine::new(48_000);
        engine.samples.insert(
            SoundId(99),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.25] },
        );
        let error = load_with_chart_rate_fallback(
            48_000,
            12,
            ChartLoadOrder::OutputRate,
            |_, _| {},
            |budget, progress| {
                load_chart_samples_in_order(
                    &mut engine,
                    &chart,
                    &mut loader,
                    ChartLoadState::new(budget),
                    0,
                    progress,
                    &|| false,
                )
            },
        )
        .unwrap_err();
        assert!(matches!(error, SampleLoadError::ChartLimit { .. }));
        assert_eq!(loader.attempts.len(), 2);
        assert_eq!(engine.samples.region_count(), 1);
        assert_eq!(engine.samples.get(SoundId(99)).unwrap().sample_stereo(0), (0.25, 0.25));
        assert!(engine.samples.get(SoundId(0)).is_none());
    }

    #[test]
    fn chart_rate_fallback_reloads_all_sounds_and_mixes_at_the_output_rate() {
        use crate::ffmpeg_loader::FfmpegSampleLoader;
        use crate::sample_cache::{CachedSampleLoader, SampleCache};

        let directory = temp_dir("source-rate");
        let chart = chart_with_sounds(
            (0..3)
                .map(|id| {
                    let path = directory.path().join(format!("{id}.wav"));
                    let mut bytes = wav_header(1, 1, 48_000, 16, 4);
                    bytes.extend_from_slice(&[0, 0, 0, 0x40]);
                    std::fs::write(&path, bytes).unwrap();
                    SoundAssetRef { id: SoundId(id), path, slice: None }
                })
                .collect(),
        );
        let cache = Arc::new(std::sync::Mutex::new(SampleCache::new(1024)));
        let make = || {
            Box::new(CachedSampleLoader::new(FfmpegSampleLoader::default(), cache.clone()))
                as Box<dyn SampleLoader + Send>
        };
        let decode = ParallelSampleDecode { threads: 2, make_loader: &make };
        let limit = 3 * 2 * size_of::<f32>();
        assert_eq!(
            projected_chart_load_order(&chart, decode, 48_000, limit, &|| false),
            ChartLoadOrder::OutputRate,
        );
        let mut previous = None::<AudioEngine>;
        for output_rate in [96_000, 192_000] {
            let mut engine = AudioEngine::new(output_rate);
            let mut progress = Vec::new();
            let order = projected_chart_load_order(&chart, decode, output_rate, limit, &|| false);
            assert_eq!(order, ChartLoadOrder::SourceRate { oversized_conversion: false });
            let reports = load_with_chart_rate_fallback(
                output_rate,
                limit,
                order,
                |done, total| progress.push((done, total)),
                |budget, progress| {
                    load_chart_samples_parallel_with_budget(
                        &mut engine,
                        &chart,
                        decode,
                        progress,
                        budget,
                        &|| false,
                    )
                },
            )
            .unwrap();
            assert_eq!(reports.len(), 3);
            assert!(
                reports.iter().all(|report| matches!(report.status, LoadedSampleStatus::Loaded))
            );
            assert_eq!(progress.first(), Some(&(0, 3)));
            assert_eq!(progress.last(), Some(&(3, 3)));
            assert!(progress.windows(2).all(|pair| pair[0].0 < pair[1].0));
            assert_eq!(engine.output_sample_rate(), output_rate);
            for sound in &chart.sounds {
                let region = engine.samples.get(sound.id).unwrap();
                assert_eq!((region.sample_rate(), region.frame_count()), (48_000, 2));
                if let Some(previous) = &previous {
                    assert!(region.shares_source_with(previous.samples.get(sound.id).unwrap()));
                }
            }
            engine.play_now(SoundId(0), 1.0, false);
            let mut pcm = [0.0; 4];
            engine.render_stereo(0, &mut pcm);
            let interpolated = 0.5 * 48_000.0 / output_rate as f32;
            assert_eq!(pcm, [0.0, 0.0, interpolated, interpolated]);
            previous = Some(engine);
        }
        let stats = cache.lock().unwrap().stats();
        assert_eq!((stats.misses, stats.hits, stats.retained_bytes), (3, 3, 24));
    }

    #[test]
    fn source_budget_failure_can_downsample_without_publishing_failed_pcm() {
        use crate::sample_cache::{CachedSampleLoader, SampleCache};

        let directory = temp_dir("downsample-budget");
        let chart = chart_with_sounds(
            (0..3)
                .map(|id| {
                    let path = directory.path().join(format!("{id}.wav"));
                    let mut bytes = wav_header(1, 1, 48_000, 16, 8);
                    bytes.extend_from_slice(&[0; 8]);
                    std::fs::write(&path, bytes).unwrap();
                    SoundAssetRef { id: SoundId(id), path, slice: None }
                })
                .collect(),
        );
        let cache = Arc::new(std::sync::Mutex::new(SampleCache::new(1024)));
        let make = || {
            Box::new(CachedSampleLoader::new(WavSampleLoader, cache.clone()))
                as Box<dyn SampleLoader + Send>
        };
        let mut engine = AudioEngine::new(24_000);
        let reports = load_with_chart_rate_fallback(
            24_000,
            40,
            ChartLoadOrder::SourceRate { oversized_conversion: false },
            |_, _| {},
            |budget, progress| {
                load_chart_samples_parallel_with_budget(
                    &mut engine,
                    &chart,
                    ParallelSampleDecode { threads: 1, make_loader: &make },
                    progress,
                    budget,
                    &|| false,
                )
            },
        )
        .unwrap();
        assert!(reports.iter().all(|report| matches!(report.status, LoadedSampleStatus::Loaded)));
        assert_eq!(engine.samples.get(SoundId(0)).unwrap().sample_rate(), 24_000);
        assert_eq!(cache.lock().unwrap().stats().retained_bytes, 24);
    }

    #[test]
    fn temporary_downsampling_buffer_can_trigger_source_rate_retry() {
        let directory = temp_dir("downsample-buffer-budget");
        let chart = chart_with_sounds(
            [(48_000, 7), (96_000, 3)]
                .into_iter()
                .enumerate()
                .map(|(id, (rate, frames))| {
                    let path = directory.path().join(format!("{id}.wav"));
                    let mut bytes = wav_header(1, 1, rate, 16, frames * 2);
                    bytes.resize(bytes.len() + frames as usize * 2, 0);
                    std::fs::write(&path, bytes).unwrap();
                    SoundAssetRef { id: SoundId(id as u32), path, slice: None }
                })
                .collect(),
        );
        let mut engine = AudioEngine::new(48_000);
        let reports = load_with_chart_rate_fallback(
            48_000,
            40,
            ChartLoadOrder::OutputRate,
            |_, _| {},
            |budget, progress| {
                load_chart_samples_in_order(
                    &mut engine,
                    &chart,
                    &mut WavSampleLoader,
                    ChartLoadState::new(budget),
                    0,
                    progress,
                    &|| false,
                )
            },
        )
        .unwrap();
        assert!(reports.iter().all(|report| matches!(report.status, LoadedSampleStatus::Loaded)));
        assert_eq!(engine.samples.get(SoundId(1)).unwrap().sample_rate(), 96_000);
    }

    #[test]
    fn per_sound_conversion_limit_keeps_legacy_load_if_all_sources_do_not_fit() {
        let mut modes = Vec::new();
        load_with_chart_rate_fallback(
            192_000,
            40,
            ChartLoadOrder::OutputRate,
            |_, _| {},
            |budget, _| {
                modes.push(budget.preserves_source_rate());
                match modes.len() {
                    1 => Err(SampleLoadError::PreconversionLimit),
                    2 => Err(SampleLoadError::ChartLimit { limit_bytes: 40 }),
                    _ => Ok(Vec::new()),
                }
            },
        )
        .unwrap();
        assert_eq!(modes, [false, true, false]);
    }

    #[test]
    fn oversized_chart_at_the_output_rate_does_not_retry_a_metadata_prediction() {
        let mut attempts = 0;
        let error = load_with_chart_rate_fallback(
            96_000,
            40,
            ChartLoadOrder::SourceRate { oversized_conversion: false },
            |_, _| {},
            |budget, _| {
                attempts += 1;
                DecodeReservation::new(Some(&budget)).observe_source_rate(96_000);
                Err(SampleLoadError::ChartLimit { limit_bytes: 40 })
            },
        )
        .unwrap_err();
        assert!(matches!(error, SampleLoadError::ChartLimit { .. }));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn cancelled_chart_does_not_install_samples_or_publish_cache_writes() {
        use crate::sample_cache::{CachedSampleLoader, SampleCache};
        use std::sync::atomic::{AtomicBool, Ordering};

        let directory = temp_dir("cancel-keysounds");
        let path = directory.path().join("sample.wav");
        let mut bytes = wav_header(1, 1, 48_000, 16, 2);
        bytes.extend_from_slice(&[0; 2]);
        std::fs::write(&path, bytes).unwrap();
        let chart = chart_with_sounds(
            (0..2)
                .map(|id| SoundAssetRef { id: SoundId(id), path: path.clone(), slice: None })
                .collect(),
        );
        let cache = Arc::new(std::sync::Mutex::new(SampleCache::new(1024)));
        let make = || {
            Box::new(CachedSampleLoader::new(WavSampleLoader, cache.clone()))
                as Box<dyn SampleLoader + Send>
        };
        let cancelled = AtomicBool::new(false);
        let mut engine = AudioEngine::new(48_000);
        let error = load_chart_samples_parallel_cancellable(
            &mut engine,
            &chart,
            ParallelSampleDecode { threads: 1, make_loader: &make },
            |done, _| {
                if done == 1 {
                    cancelled.store(true, Ordering::Relaxed);
                }
            },
            || cancelled.load(Ordering::Relaxed),
        )
        .unwrap_err();
        assert!(matches!(error, SampleLoadError::Cancelled));
        assert_eq!(engine.samples.region_count(), 0);
        assert_eq!(cache.lock().unwrap().stats().retained_bytes, 0);
    }

    #[test]
    fn normal_rate_cache_can_reuse_all_preconverted_pcm_without_room_for_native_pcm() {
        use crate::sample_cache::{CachedSampleLoader, SampleCache};

        let directory = temp_dir("prepared-chart-cache");
        let chart = chart_with_sounds(
            (0..2)
                .map(|id| {
                    let path = directory.path().join(format!("{id}.wav"));
                    let mut bytes = wav_header(1, 1, 24_000, 16, 8);
                    bytes.extend_from_slice(&[0; 8]);
                    std::fs::write(&path, bytes).unwrap();
                    SoundAssetRef { id: SoundId(id), path, slice: None }
                })
                .collect(),
        );
        let cache = Arc::new(std::sync::Mutex::new(SampleCache::new(64)));
        let make = || {
            Box::new(CachedSampleLoader::new(WavSampleLoader, cache.clone()))
                as Box<dyn SampleLoader + Send>
        };
        for _ in 0..2 {
            let mut engine = AudioEngine::new(48_000);
            load_chart_samples_parallel_with_progress(
                &mut engine,
                &chart,
                ParallelSampleDecode { threads: 2, make_loader: &make },
                |_, _| {},
            )
            .unwrap();
            assert_eq!(engine.samples.get(SoundId(0)).unwrap().sample_rate(), 48_000);
        }
        let stats = cache.lock().unwrap().stats();
        assert_eq!((stats.misses, stats.hits, stats.retained_bytes), (2, 2, 64));
    }

    #[test]
    fn resampling_rejects_oversized_output_before_allocation_and_keeps_empty_samples() {
        let directory = temp_dir("resample-budget");
        let path = directory.path().join("low-rate.wav");
        let mut loader = TestLoader::default();
        loader.samples.insert(
            path.clone(),
            DecodedSample { channels: 1, sample_rate: 1, frames: vec![0.0; 1200] },
        );
        assert!(matches!(
            loader.load_for_engine(&path, 1.0, 384_000),
            Err(SampleLoadError::Limit { .. })
        ));
        loader.samples.insert(
            path.clone(),
            DecodedSample { channels: 1, sample_rate: 24_000, frames: Vec::new() },
        );
        let budget = ChartDecodeBudget::new(0);
        let sample = loader.load_for_engine_with_budget(&path, 1.0, 48_000, &budget).unwrap();
        assert!(sample.frames.is_empty());
        assert_eq!(sample.sample_rate, 48_000);
    }

    #[test]
    fn a_file_over_the_channel_limit_does_not_abort_other_keysounds() {
        let bad = write_temp_wav(&[wav_header(1, 9, 48_000, 16, 18).as_slice(), &[0; 18]]);
        let good = write_temp_wav(&[wav_header(1, 1, 48_000, 16, 2).as_slice(), &[0; 2]]);
        let chart = chart_with_sounds(vec![
            SoundAssetRef { id: SoundId(1), path: bad.to_path_buf(), slice: None },
            SoundAssetRef { id: SoundId(2), path: good.to_path_buf(), slice: None },
        ]);
        let mut engine = AudioEngine::new(48_000);
        let reports = load_chart_samples(
            &mut engine,
            &chart,
            &mut crate::ffmpeg_loader::FfmpegSampleLoader::default(),
        )
        .unwrap();
        assert!(matches!(reports[0].status, LoadedSampleStatus::Failed(_)));
        assert!(matches!(reports[1].status, LoadedSampleStatus::Loaded));
        assert!(engine.samples.get(SoundId(1)).is_none());
        assert!(engine.samples.get(SoundId(2)).is_some());
    }

    #[test]
    fn load_chart_samples_inserts_loaded_samples_and_reports_failures() {
        let mut engine = AudioEngine::default();
        let temp = temp_dir("load-samples");
        let dir = temp.path().to_path_buf();
        let ok_path = dir.join("ok.wav");
        let missing_path = dir.join("missing.wav");
        std::fs::write(&ok_path, b"dummy").unwrap();
        let chart = chart_with_sounds(vec![
            SoundAssetRef { id: SoundId(1), path: ok_path.clone(), slice: None },
            SoundAssetRef { id: SoundId(2), path: missing_path.clone(), slice: None },
        ]);
        let mut loader = TestLoader::default();
        loader
            .samples
            .insert(ok_path, DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0] });

        let report = load_chart_samples(&mut engine, &chart, &mut loader).unwrap();

        assert_eq!(report.len(), 2);
        assert!(matches!(report[0].status, LoadedSampleStatus::Loaded));
        assert!(matches!(report[1].status, LoadedSampleStatus::Failed(_)));
        assert!(engine.samples.get(SoundId(1)).is_some());
        assert!(engine.samples.get(SoundId(2)).is_none());
    }

    #[test]
    fn parallel_load_matches_sequential_with_fallbacks_and_failures() {
        let temp = temp_dir("parallel");
        let dir = temp.path().to_path_buf();
        let mut sounds = Vec::new();
        let mut samples = HashMap::new();
        let mut failures = HashMap::new();
        for index in 0..40 {
            let path = dir.join(format!("s{index}.wav"));
            std::fs::write(&path, b"dummy").unwrap();
            samples.insert(
                path.clone(),
                DecodedSample {
                    channels: 1,
                    sample_rate: 24_000,
                    frames: vec![index as f32 / 40.0; 8],
                },
            );
            sounds.push(SoundAssetRef { id: SoundId(index), path, slice: None });
        }
        // The declared WAV fails to decode and the OGG of the same stem stands in.
        let broken = dir.join("broken.wav");
        let fallback = dir.join("broken.ogg");
        std::fs::write(&broken, b"dummy").unwrap();
        std::fs::write(&fallback, b"dummy").unwrap();
        failures.insert(broken.clone(), "corrupt".to_string());
        samples.insert(
            fallback.clone(),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.25; 4] },
        );
        sounds.push(SoundAssetRef { id: SoundId(100), path: broken, slice: None });
        sounds.push(SoundAssetRef { id: SoundId(101), path: dir.join("missing.wav"), slice: None });
        // A region sharing a source with an earlier sound.
        sounds.push(SoundAssetRef {
            id: SoundId(102),
            path: dir.join("s3.wav"),
            slice: Some(SoundSlice { start_us: 0, duration_us: Some(10) }),
        });
        let mut chart = chart_with_sounds(sounds);
        chart.metadata.volwav_percent = 50;
        let make = || {
            Box::new(TestLoader {
                samples: samples.clone(),
                failures: failures.clone(),
                attempts: Vec::new(),
            }) as Box<dyn SampleLoader + Send>
        };

        let mut sequential = AudioEngine::new(48_000);
        let sequential_reports = load_chart_samples(&mut sequential, &chart, &mut *make()).unwrap();
        let mut parallel = AudioEngine::new(48_000);
        let mut progress = Vec::new();
        let parallel_reports = load_chart_samples_parallel_with_progress(
            &mut parallel,
            &chart,
            ParallelSampleDecode { threads: 4, make_loader: &make },
            |loaded, total| progress.push((loaded, total)),
        )
        .unwrap();

        let summary = |reports: &[LoadedSampleReport]| {
            reports
                .iter()
                .map(|report| {
                    (report.path.clone(), matches!(report.status, LoadedSampleStatus::Loaded))
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(summary(&parallel_reports), summary(&sequential_reports));
        assert_eq!(parallel_reports[40].path, fallback);
        for sound in &chart.sounds {
            let left = sequential.samples.get(sound.id).map(|sample| {
                (0..sample.frame_count())
                    .map(|frame| sample.sample_stereo(frame))
                    .collect::<Vec<_>>()
            });
            let right = parallel.samples.get(sound.id).map(|sample| {
                (0..sample.frame_count())
                    .map(|frame| sample.sample_stereo(frame))
                    .collect::<Vec<_>>()
            });
            assert_eq!(left, right, "{:?}", sound.id);
        }
        let total = chart.sounds.len();
        assert_eq!(progress.first(), Some(&(0, total)));
        assert_eq!(progress.last(), Some(&(total, total)));
        assert!(progress.windows(2).all(|pair| pair[0].0 < pair[1].0));

        let cache = Arc::new(std::sync::Mutex::new(crate::sample_cache::SampleCache::new(1 << 20)));
        let make_cached = || {
            Box::new(crate::sample_cache::CachedSampleLoader::new(
                TestLoader {
                    samples: samples.clone(),
                    failures: failures.clone(),
                    attempts: Vec::new(),
                },
                cache.clone(),
            )) as Box<dyn SampleLoader + Send>
        };
        let mut previous = None::<AudioEngine>;
        for _ in 0..2 {
            let mut engine = AudioEngine::new(48_000);
            let reports = load_chart_samples_parallel_with_progress(
                &mut engine,
                &chart,
                ParallelSampleDecode { threads: 4, make_loader: &make_cached },
                |_, _| {},
            )
            .unwrap();
            assert_eq!(summary(&reports), summary(&sequential_reports));
            for sound in &chart.sounds {
                let expected = sequential.samples.get(sound.id);
                let actual = engine.samples.get(sound.id);
                assert_eq!(expected.map(|s| s.frame_count()), actual.map(|s| s.frame_count()));
                if let (Some(expected), Some(actual)) = (expected, actual) {
                    for frame in 0..expected.frame_count() {
                        assert_eq!(expected.sample_stereo(frame), actual.sample_stereo(frame));
                    }
                    if let Some(previous) = &previous {
                        assert!(previous.samples.get(sound.id).unwrap().shares_source_with(actual));
                    }
                }
            }
            previous = Some(engine);
        }
        assert!(cache.lock().unwrap().stats().hits >= 41);
    }

    #[test]
    fn parallel_candidates_with_different_declarations_decode_one_shared_file() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct CountingLoader(Arc<AtomicUsize>);
        impl SampleLoader for CountingLoader {
            fn load(&mut self, _: &Path) -> Result<DecodedSample, SampleLoadError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Ok(DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.25; 8] })
            }
        }
        let temp = temp_dir("parallel-alias");
        std::fs::write(temp.path().join("shared.ogg"), b"placeholder").unwrap();
        let chart = chart_with_sounds(
            ["wav", "ogg", "mp3"]
                .into_iter()
                .enumerate()
                .map(|(id, ext)| SoundAssetRef {
                    id: SoundId(id as u32),
                    path: temp.path().join(format!("shared.{ext}")),
                    slice: None,
                })
                .collect(),
        );
        for threads in [0, 1, 2, 8] {
            let count = Arc::new(AtomicUsize::new(0));
            let make = || Box::new(CountingLoader(count.clone())) as Box<dyn SampleLoader + Send>;
            let mut audio = AudioEngine::new(48_000);
            let report = load_chart_samples_parallel_with_progress(
                &mut audio,
                &chart,
                ParallelSampleDecode { threads, make_loader: &make },
                |_, _| {},
            )
            .unwrap();
            assert!(
                report.iter().all(|report| matches!(report.status, LoadedSampleStatus::Loaded))
            );
            assert_eq!(count.load(Ordering::Relaxed), 1);
            assert_eq!(audio.samples.source_count(), 1);
            assert!(
                audio
                    .samples
                    .get(SoundId(0))
                    .unwrap()
                    .shares_source_with(audio.samples.get(SoundId(2)).unwrap())
            );
        }
    }

    #[test]
    fn load_chart_samples_reports_progress_after_each_asset() {
        let mut engine = AudioEngine::default();
        let chart = chart_with_sounds(vec![
            SoundAssetRef { id: SoundId(1), path: PathBuf::from("missing-1.wav"), slice: None },
            SoundAssetRef { id: SoundId(2), path: PathBuf::from("missing-2.wav"), slice: None },
        ]);
        let mut loader = TestLoader::default();
        let mut progress = Vec::new();

        load_chart_samples_with_progress(&mut engine, &chart, &mut loader, |loaded, total| {
            progress.push((loaded, total));
        })
        .unwrap();

        assert_eq!(progress, vec![(0, 2), (1, 2), (2, 2)]);
    }

    #[test]
    fn load_chart_samples_applies_volwav_gain() {
        let mut engine = AudioEngine::default();
        let temp = temp_dir("volwav");
        let dir = temp.path().to_path_buf();
        let ok_path = dir.join("ok.wav");
        std::fs::write(&ok_path, b"dummy").unwrap();
        let mut chart = chart_with_sounds(vec![SoundAssetRef {
            id: SoundId(1),
            path: ok_path.clone(),
            slice: None,
        }]);
        chart.metadata.volwav_percent = 50;
        let mut loader = TestLoader::default();
        loader.samples.insert(
            ok_path,
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![1.0, -1.0] },
        );

        load_chart_samples(&mut engine, &chart, &mut loader).unwrap();

        let sample = engine.samples.get(SoundId(1)).unwrap();
        assert_eq!(sample.sample_stereo(0), (0.5, 0.5));
        assert_eq!(sample.sample_stereo(1), (-0.5, -0.5));
    }

    #[test]
    fn load_chart_samples_caches_source_and_crops_each_slice() {
        let mut engine = AudioEngine::default();
        let temp = temp_dir("sound-slices");
        let dir = temp.path().to_path_buf();
        let path = dir.join("full.wav");
        std::fs::write(&path, b"dummy").unwrap();
        let chart = chart_with_sounds(vec![
            SoundAssetRef {
                id: SoundId(1),
                path: path.clone(),
                slice: Some(SoundSlice { start_us: 200_000, duration_us: Some(300_000) }),
            },
            SoundAssetRef {
                id: SoundId(2),
                path: path.clone(),
                slice: Some(SoundSlice { start_us: 500_000, duration_us: None }),
            },
        ]);
        let mut loader = TestLoader::default();
        loader.samples.insert(
            path.clone(),
            DecodedSample {
                channels: 1,
                sample_rate: 10,
                frames: (0..10).map(|value| value as f32 / 10.0).collect(),
            },
        );

        load_chart_samples(&mut engine, &chart, &mut loader).unwrap();

        assert_eq!(loader.attempts, vec![path]);
        let first = engine.samples.get(SoundId(1)).unwrap();
        assert_eq!(first.frame_count(), 14_400);
        assert!((first.sample_stereo(0).0 - 0.2).abs() < 0.001);
        assert!(first.sample_stereo(first.frame_count() - 1).0 > 0.499);
        assert!(first.sample_stereo(first.frame_count() - 1).0 < 0.5);

        let second = engine.samples.get(SoundId(2)).unwrap();
        assert_eq!(second.frame_count(), 24_000);
        assert!((second.sample_stereo(0).0 - 0.5).abs() < 0.001);
        assert!((second.sample_stereo(second.frame_count() - 1).0 - 0.9).abs() < 0.001);
        assert!(first.shares_source_with(second));
    }

    #[test]
    fn regular_bmson_speed_uses_its_slice_from_a_conditional_bank() {
        use crate::queue::{AudioScheduler, ScheduledSound};
        use bmz_core::freq::FreqAudioMode::Speed;

        let (mut engine, mut regular) = regular_bmson_with_conditional_bank();
        let id = regular.sounds[0].id;
        engine.prepare_chart_audio(&regular, Speed, 200, || false).unwrap();
        engine.schedule(ScheduledSound::one_shot(0, id, 1.0, 0.0));
        let mut output = vec![0.0; 8_002];
        engine.render_stereo(0, &mut output);
        assert!(output[..8_000].iter().all(|&sample| sample == 0.25));
        assert_eq!(output[8_000..], [0.0; 2]);

        regular.sounds[0].slice =
            Some(SoundSlice { start_us: 1_000_000, duration_us: Some(500_000) });
        engine.prepare_chart_audio(&regular, Speed, 200, || false).unwrap();
        let region = engine.samples.playback_region(id, None).unwrap();
        assert_eq!(region.frame_count(), 2_000);
        assert_eq!(region.sample_stereo(0), (0.5, 0.5));
    }

    #[test]
    fn regular_bmson_reused_bank_keeps_original_slice_without_stretching() {
        use crate::command::AudioEngineHandle;
        use crate::queue::{AudioScheduler, ScheduledSound};
        use bmz_core::freq::FreqAudioMode::{Frequency, Speed, Unprocessed};

        let (source, mut regular) = regular_bmson_with_conditional_bank();
        let id = regular.sounds[0].id;
        let original = source.samples.get(id).unwrap().clone();
        let handle = AudioEngineHandle::new(source);
        let (rate, bank) = handle.clone_sample_bank().unwrap();
        let mut engine = AudioEngine::with_sample_bank(rate, bank);
        engine.prepare_chart_audio(&regular, Speed, 200, || false).unwrap();

        for (mode, rate) in [(Speed, 100), (Unprocessed, 150), (Frequency, 100), (Unprocessed, 100)]
        {
            engine.prepare_chart_audio(&regular, mode, rate, || false).unwrap();
            let sound = ScheduledSound::one_shot(0, id, 1.0, 0.0).with_chart_slice(&regular);
            assert_eq!(sound.source_slice, None);
            let region = engine.samples.playback_region(id, None).unwrap();
            assert!(region.shares_source_with(&original));
            assert_eq!(region.frame_count(), 8_000);
            assert_eq!(engine.samples.get(id).unwrap().frame_count(), 16_000);
            let chart_end_us = i64::from(rate) * 10_000;
            let before_end = chart_end_us - i64::from(rate) * 2;
            assert_eq!(engine.samples.seek_offset(sound, before_end, mode, rate), Some(7_998));
            assert_eq!(engine.samples.seek_offset(sound, chart_end_us, mode, rate), None);

            engine.schedule(sound);
            let mut output = vec![0.0; 16_002];
            engine.render_stereo(0, &mut output);
            assert!(output[..16_000].iter().all(|&sample| sample == 0.25));
            assert_eq!(output[16_000..], [0.0; 2]);
        }

        let reused = AudioEngine::with_sample_bank(rate, engine.samples.clone());
        assert_eq!(reused.samples.playback_region(id, None).unwrap().frame_count(), 8_000);
        regular.sounds[0].slice = None;
        engine.prepare_chart_audio(&regular, Speed, 100, || false).unwrap();
        assert_eq!(engine.samples.playback_region(id, None).unwrap().frame_count(), 16_000);
    }

    fn regular_bmson_with_conditional_bank() -> (AudioEngine, PlayableChart) {
        let temp = temp_dir("reuse-conditional-samples");
        let path = temp.path().join("key.wav");
        std::fs::write(&path, b"dummy").unwrap();
        let conditional = bmz_chart::import::import_chart_bytes_with_random_source(
            &temp.path().join("slice.bmson"),
            br#"{
                "version":"1.0.0",
                "info":{"title":"Slice","artist":"Test","genre":"Test","level":1,
                    "mode_hint":"beat-7k","init_bpm":120,"resolution":240},
                "sound_channels":[{"name":"key.wav","notes":[
                    {"x":0,"y":0,"l":0,"c":false},{"x":1,"y":480,"l":0,"c":true}
                ]}],
                "conditional_blocks":[
                    {"y":120,"branches":[{"when":"AUTO==1","bpm_events":[{"y":120,"bpm":240}]},{"default":true}]}
                ]
            }"#,
            bmz_chart::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        let mut regular = conditional.clone();
        regular.metadata.conditional = None;
        let first = &regular.sounds[0];
        let id = first.id;
        assert_eq!(first.slice.unwrap().duration_us, Some(1_000_000));

        let mut pcm = vec![0.25; 16_000];
        pcm[8_000..].fill(0.5);
        let mut loader = TestLoader::default();
        loader.samples.insert(path, DecodedSample { channels: 1, sample_rate: 8_000, frames: pcm });
        let mut engine = AudioEngine::new(8_000);
        load_chart_samples(&mut engine, &conditional, &mut loader).unwrap();
        assert_eq!(engine.samples.get(id).unwrap().frame_count(), 16_000);
        (engine, regular)
    }

    #[test]
    fn load_chart_samples_caches_candidates_and_decode_failures_by_actual_path() {
        let mut engine = AudioEngine::default();
        let temp = temp_dir("candidate-cache");
        let dir = temp.path().to_path_buf();
        let requested = dir.join("full.wav");
        let fallback = dir.join("full.ogg");
        std::fs::write(&requested, b"invalid").unwrap();
        std::fs::write(&fallback, b"valid").unwrap();
        let chart = chart_with_sounds(vec![
            SoundAssetRef { id: SoundId(1), path: requested.clone(), slice: None },
            SoundAssetRef { id: SoundId(2), path: requested.clone(), slice: None },
        ]);
        let mut loader = TestLoader::default();
        loader.failures.insert(requested.clone(), "decode failed".to_string());
        loader.samples.insert(
            fallback.clone(),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.5] },
        );

        let report = load_chart_samples(&mut engine, &chart, &mut loader).unwrap();

        // 2件目は1件目で解決した候補列と decode 結果を使う。これは多数regionで
        // 同じpathを宣言する譜面でも stat/decodeを繰り返さないことを守る。
        assert!(matches!(report[0].status, LoadedSampleStatus::Loaded));
        assert!(matches!(report[1].status, LoadedSampleStatus::Loaded));
        assert_eq!(loader.attempts, vec![requested, fallback]);
        assert!(
            engine
                .samples
                .get(SoundId(1))
                .unwrap()
                .shares_source_with(engine.samples.get(SoundId(2)).unwrap())
        );
    }

    #[test]
    fn loads_two_thousand_regions_from_one_shared_source() {
        let mut engine = AudioEngine::new(1_000);
        let temp = temp_dir("many-shared-regions");
        let dir = temp.path().to_path_buf();
        let path = dir.join("long-source.wav");
        std::fs::write(&path, b"dummy").unwrap();
        let chart = chart_with_sounds(
            (0..2_000)
                .map(|index| SoundAssetRef {
                    id: SoundId(index),
                    path: path.clone(),
                    slice: Some(SoundSlice {
                        start_us: u64::from(index) * 1_000,
                        duration_us: Some(1_000),
                    }),
                })
                .collect(),
        );
        let mut loader = TestLoader::default();
        loader.samples.insert(
            path.clone(),
            DecodedSample {
                channels: 1,
                sample_rate: 1_000,
                frames: (0..2_000).map(|value| value as f32 / 2_000.0).collect(),
            },
        );

        let reports = load_chart_samples(&mut engine, &chart, &mut loader).unwrap();

        assert_eq!(reports.len(), 2_000);
        assert_eq!(loader.attempts, vec![path]);
        assert_eq!(engine.samples.source_count(), 1);
        assert_eq!(engine.samples.region_count(), 2_000);
        let first = engine.samples.get(SoundId(0)).unwrap();
        let last = engine.samples.get(SoundId(1_999)).unwrap();
        assert!(first.shares_source_with(last));
        assert_eq!(first.frame_count(), 1);
        assert_eq!(last.frame_count(), 1);
        assert_eq!(first.sample_stereo(0), (0.0, 0.0));
        assert_eq!(last.sample_stereo(0), (0.9995, 0.9995));
    }

    #[test]
    fn wav_loader_decodes_pcm16_mono() {
        let path = write_temp_wav(&[
            wav_header(1, 1, 44_100, 16, 4).as_slice(),
            &[0x00, 0x00, 0xff, 0x7f],
        ]);
        let mut loader = WavSampleLoader;

        let sample = loader.load(&path).unwrap();

        assert_eq!(sample.channels, 1);
        assert_eq!(sample.sample_rate, 44_100);
        assert_eq!(sample.frames.len(), 2);
        assert_eq!(sample.frames[0], 0.0);
        assert!((sample.frames[1] - 0.9999695).abs() < 0.00001);
    }

    #[test]
    fn wav_loader_decodes_float32_stereo() {
        let mut data = Vec::new();
        data.extend_from_slice(&0.25_f32.to_le_bytes());
        data.extend_from_slice(&(-0.5_f32).to_le_bytes());
        let path =
            write_temp_wav(&[wav_header(3, 2, 48_000, 32, data.len() as u32).as_slice(), &data]);
        let mut loader = WavSampleLoader;

        let sample = loader.load(&path).unwrap();

        assert_eq!(sample.channels, 2);
        assert_eq!(sample.sample_stereo(0), (0.25, -0.5));
    }

    #[test]
    fn sound_asset_candidates_follow_beatoraja_audio_order() {
        let temp = temp_dir("audio-order");
        let dir = temp.path().to_path_buf();

        // #WAV では foo.wav を指定するが、実体は複数候補。
        let requested = dir.join("foo.wav");
        let flac = dir.join("foo.flac");
        let ogg = dir.join("foo.ogg");
        let mp3 = dir.join("foo.mp3");
        std::fs::write(&ogg, b"dummy").unwrap();
        std::fs::write(&flac, b"dummy").unwrap();
        std::fs::write(&mp3, b"dummy").unwrap();

        assert_eq!(sound_asset_candidates(&requested), vec![flac, ogg, mp3]);
    }

    #[test]
    fn float_wav_loaders_repair_pcm_before_resampling() {
        let values = [1.36f32, 6405.997, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.2];
        let data = values.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>();
        let path =
            write_temp_wav(&[wav_header(3, 1, 24_000, 32, data.len() as u32).as_slice(), &data]);
        for mut loader in [
            Box::new(WavSampleLoader) as Box<dyn SampleLoader>,
            Box::new(crate::ffmpeg_loader::FfmpegSampleLoader::default()),
        ] {
            let sample = loader.load(&path).unwrap();
            assert_eq!(sample.frames, [1.36, 0.0, 0.0, 0.0, 0.0, -1.2]);
            let resampled = sample.resampled_to(48_000);
            assert!(resampled.frames.iter().all(|v| v.is_finite() && v.abs() <= 1.36));
            let prepared = loader.load_for_engine(&path, 0.5, 48_000).unwrap();
            let budget = ChartDecodeBudget::new(1024);
            let budgeted = loader.load_for_engine_with_budget(&path, 0.5, 48_000, &budget).unwrap();
            assert_eq!(prepared.frames, budgeted.frames);
            assert_eq!(
                prepared.frames,
                resampled.frames.iter().map(|v| v * 0.5).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn custom_loader_still_repairs_pcm_before_gain_and_interpolation() {
        struct Unchecked;
        impl SampleLoader for Unchecked {
            fn load(&mut self, _: &Path) -> Result<DecodedSample, SampleLoadError> {
                Ok(DecodedSample {
                    channels: 1,
                    sample_rate: 24_000,
                    frames: vec![1.0, f32::NAN, 6405.997, -1.0],
                })
            }
        }
        let sample = Unchecked.load_for_engine(Path::new("raw"), 0.5, 48_000).unwrap();
        assert_eq!(sample.frames, [0.5, 0.25, 0.0, 0.0, 0.0, -0.25, -0.5, -0.5]);
    }

    #[test]
    fn custom_loader_reserves_input_and_output_together_before_resampling() {
        let mut loader = TestLoader::default();
        let path = PathBuf::from("upsample.wav");
        loader.samples.insert(
            path.clone(),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.5, 0.25] },
        );

        // The 16-byte result fits, but the source and result need 24 bytes
        // together. The default loader must fail before allocating the result.
        let budget = ChartDecodeBudget::at_output_rate(20, 96_000);
        assert!(loader.load_for_engine_with_budget(&path, 1.0, 96_000, &budget).is_err());
        assert!(budget.check().is_err());
        assert!(budget.may_fit_at_source_rate());
    }

    #[test]
    fn metadata_ignores_oversized_source_pcm_but_detects_oversized_conversion() {
        struct HintLoader(PcmSizeHint);
        impl SampleLoader for HintLoader {
            fn load(&mut self, _: &Path) -> Result<DecodedSample, SampleLoadError> {
                unreachable!("the metadata pass must not decode")
            }

            fn resampled_bytes_hint(&mut self, _: &Path, _: f32, _: u32) -> Option<PcmSizeHint> {
                Some(self.0)
            }
        }

        let dir = temp_dir("oversized-hint");
        let path = dir.path().join("large.wav");
        std::fs::write(&path, []).unwrap();
        let chart = chart_with_sounds(vec![SoundAssetRef { id: SoundId(1), path, slice: None }]);
        for (source_bytes, expected) in [
            (MAX_SAMPLE_BYTES + 4, ChartLoadOrder::OutputRate),
            (MAX_SAMPLE_BYTES, ChartLoadOrder::SourceRate { oversized_conversion: true }),
        ] {
            let make_loader = || {
                Box::new(HintLoader(PcmSizeHint {
                    source_bytes,
                    output_bytes: MAX_SAMPLE_BYTES + 4,
                })) as Box<dyn SampleLoader + Send>
            };
            assert_eq!(
                projected_chart_load_order(
                    &chart,
                    ParallelSampleDecode { threads: 1, make_loader: &make_loader },
                    96_000,
                    MAX_CHART_SAMPLE_BYTES,
                    &|| false,
                ),
                expected,
            );
        }
        assert!(
            PcmSizeHint::from_layout(2, 48_000, MAX_SAMPLE_BYTES as u64 / 8 + 1, 96_000).is_none()
        );
    }

    #[test]
    fn wav_pcm_size_probe_handles_padding_and_rejects_truncated_chunks() {
        let dir = temp_dir("wav-pcm-probe");
        let path = dir.path().join("padded.wav");
        let mut bytes = wav_header(1, 2, 48_000, 16, 16);
        let padded = b"JUNK\x03\0\0\0abc\0";
        bytes.splice(12..12, padded.iter().copied());
        let riff_size = 36 + 16 + padded.len() as u32;
        bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());
        bytes.extend_from_slice(&[0; 16]);
        std::fs::write(&path, &bytes).unwrap();
        let expected = Some(PcmSizeHint { source_bytes: 32, output_bytes: 128 });
        assert_eq!(probe_wav_pcm_layout(&path).and_then(|wav| wav.size_hint(192_000)), expected);
        assert_eq!(
            crate::ffmpeg_loader::FfmpegSampleLoader::default()
                .resampled_bytes_hint(&path, 1.0, 192_000),
            expected,
        );

        bytes.pop();
        std::fs::write(&path, &bytes).unwrap();
        assert!(probe_wav_pcm_layout(&path).is_none());
    }

    #[test]
    fn sound_asset_candidates_keep_declared_file_first() {
        let temp = temp_dir("declared-first");
        let dir = temp.path().to_path_buf();

        let requested = dir.join("foo.ogg");
        let wav = dir.join("foo.wav");
        std::fs::write(&requested, b"dummy").unwrap();
        std::fs::write(&wav, b"dummy").unwrap();

        assert_eq!(sound_asset_candidates(&requested), vec![requested, wav]);
    }

    #[test]
    fn load_chart_samples_retries_decoding_candidates_in_order() {
        let mut engine = AudioEngine::default();
        let temp = temp_dir("decode-retry");
        let dir = temp.path().to_path_buf();
        let requested = dir.join("foo.wav");
        let fallback = dir.join("foo.flac");
        std::fs::write(&requested, b"invalid").unwrap();
        std::fs::write(&fallback, b"valid").unwrap();
        let chart = chart_with_sounds(vec![SoundAssetRef {
            id: SoundId(1),
            path: requested.clone(),
            slice: None,
        }]);
        let mut loader = TestLoader::default();
        loader.failures.insert(requested.clone(), "decode failed".to_string());
        loader.samples.insert(
            fallback.clone(),
            DecodedSample { channels: 1, sample_rate: 48_000, frames: vec![0.5] },
        );

        let report = load_chart_samples(&mut engine, &chart, &mut loader).unwrap();

        assert_eq!(loader.attempts, vec![requested, fallback.clone()]);
        assert_eq!(report[0].path, fallback);
        assert!(matches!(report[0].status, LoadedSampleStatus::Loaded));
        assert!(engine.samples.get(SoundId(1)).is_some());
    }

    #[test]
    fn resource_case_parallel_corrupt_declared_file_retries_real_pcm() {
        let root = temp_dir("corrupt-case");
        let mut sounds = Vec::new();
        for id in 0..2 {
            std::fs::write(root.path().join(format!("Note{id}.OgG")), b"corrupt").unwrap();
            let mut bytes = wav_header(1, 1, 44_100, 16, 4);
            bytes.extend_from_slice(&[0, 0, 255, 127]);
            std::fs::write(root.path().join(format!("Note{id}.WaV")), bytes).unwrap();
            sounds.push(SoundAssetRef {
                id: SoundId(id),
                path: root.path().join(format!("note{id}.ogg")),
                slice: None,
            });
        }
        let upper = root.path().join("Twin.WAV");
        let lower = root.path().join("Twin.wav");
        std::fs::write(&upper, b"corrupt").unwrap();
        if !lower.exists() {
            std::fs::copy(root.path().join("Note0.WaV"), &lower).unwrap();
            sounds.push(SoundAssetRef { id: SoundId(2), path: upper, slice: None });
        }
        let chart = chart_with_sounds(sounds);
        let sequential =
            load_chart_samples(&mut AudioEngine::default(), &chart, &mut WavSampleLoader).unwrap();
        let reports = load_chart_samples_parallel_with_progress(
            &mut AudioEngine::default(),
            &chart,
            ParallelSampleDecode { threads: 2, make_loader: &|| Box::new(WavSampleLoader) },
            |_, _| {},
        )
        .unwrap();
        assert_eq!(reports.len(), chart.sounds.len());
        assert_eq!(sequential.len(), chart.sounds.len());
        for (one, many) in sequential.iter().zip(&reports) {
            assert!(matches!(one.status, LoadedSampleStatus::Loaded));
            assert_eq!(one.path, many.path);
        }
        for report in reports {
            assert!(matches!(report.status, LoadedSampleStatus::Loaded));
            assert!(report.path.extension().unwrap().eq_ignore_ascii_case("wav"));
        }
    }

    fn chart_with_sounds(sounds: Vec<SoundAssetRef>) -> PlayableChart {
        PlayableChart {
            identity: compute_chart_identity(b"samples"),
            metadata: ChartMetadata {
                title: "samples".to_string(),
                initial_bpm: 120.0,
                ..Default::default()
            },
            lane_notes: std::array::from_fn(|_| Vec::new()),
            long_notes: Vec::new(),
            bgm_events: Vec::new(),
            bga_events: Vec::new(),
            timing_events: Vec::new(),
            scroll_events: Vec::new(),
            speed_events: Vec::new(),
            judge_rank_events: Vec::new(),
            bgm_volume_events: Vec::new(),
            key_volume_events: Vec::new(),
            text_events: Vec::new(),
            bga_opacity_events: Vec::new(),
            bga_argb_events: Vec::new(),
            swbga_definitions: Vec::new(),
            bga_keybound_events: Vec::new(),
            bga_asset_by_bmp_key: std::collections::HashMap::new(),
            bar_lines: Vec::new(),
            sounds,
            bga_assets: Vec::new(),
            total_notes: 0,
            end_time: TimeUs(0),
        }
    }

    fn temp_dir(label: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(&format!("bmz-audio-{label}-")).tempdir().unwrap()
    }

    fn wav_header(
        audio_format: u16,
        channels: u16,
        sample_rate: u32,
        bits_per_sample: u16,
        data_len: u32,
    ) -> Vec<u8> {
        let byte_rate = sample_rate * channels as u32 * bits_per_sample as u32 / 8;
        let block_align = channels * bits_per_sample / 8;
        let riff_len = 36 + data_len;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_len.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16_u32.to_le_bytes());
        out.extend_from_slice(&audio_format.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits_per_sample.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        out
    }

    /// Each call gets its own file; the name used to be derived from the byte length, so
    /// two tests writing different WAVs of equal size overwrote each other. The handle is
    /// closed (Windows decoders may reopen the file) and the file is removed on drop.
    fn write_temp_wav(parts: &[&[u8]]) -> tempfile::TempPath {
        let mut file =
            tempfile::Builder::new().prefix("bmz-audio-wav-").suffix(".wav").tempfile().unwrap();
        for part in parts {
            std::io::Write::write_all(&mut file, part).unwrap();
        }
        file.into_temp_path()
    }
}
