use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use anyhow::{Context, Result, bail, ensure};
use bmz_chart::model::{ChartSourceFormat, PlayableChart, SoundSlice};
use bmz_core::ids::SoundId;

use crate::decode_limits::{AudioDecodeLimits, MAX_AUDIO_CHANNELS, MAX_CHART_SAMPLE_BYTES};
use crate::sample::{DecodedSample, SampleBank, SampleRegion, safe_pcm};

const MAX_STRETCH_BYTES: usize = 512 << 20;
const MAX_VARIANTS: usize = 65_536;
const MAX_CONDITIONAL_COMBINATIONS: usize = 256;
const MAX_ASSET_VISITS: usize = 1_000_000;
static STRETCH_BYTES: AtomicUsize = AtomicUsize::new(0);

type Variant = (SoundId, Option<SoundSlice>);
type FrameRange = (usize, usize);
type SourceRange = (*const DecodedSample, FrameRange);

#[derive(Debug, Clone)]
pub(crate) struct StretchedSamples {
    pub regions: HashMap<SoundId, StretchedRegions>,
    pub release: StretchPcmRelease,
    rate: u16,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct StretchedRegions {
    default: Option<Arc<PreparedRegion>>,
    slices: Option<Arc<HashMap<SoundSlice, Arc<PreparedRegion>>>>,
}

impl StretchedRegions {
    pub(crate) fn get(&self, slice: Option<SoundSlice>) -> Option<&SampleRegion> {
        match slice {
            None => self.default.as_ref(),
            Some(slice) => self.slices.as_ref()?.get(&slice),
        }
        .map(|prepared| &prepared.region)
    }
}

#[derive(Debug)]
struct PreparedRegion {
    // Keep the source identity valid without retaining its PCM.
    source: Weak<DecodedSample>,
    range: FrameRange,
    region: SampleRegion,
    pending_bytes: Arc<AtomicUsize>,
}

/// Tracks when prepared PCM stops counting toward the shared SPEED budget,
/// without holding the PCM alive.
#[derive(Debug, Clone)]
pub struct StretchPcmRelease(Arc<[Arc<AtomicUsize>]>);

impl StretchPcmRelease {
    pub fn is_released(&self) -> bool {
        self.0.iter().all(|bytes| bytes.load(Ordering::Acquire) == 0)
    }
}

#[derive(Debug)]
pub(crate) struct StretchReservation {
    bytes: usize,
    pending_bytes: Option<Arc<AtomicUsize>>,
}

impl StretchReservation {
    fn new(bytes: usize, raw_bytes: usize) -> Result<Self> {
        Self::reserve_bytes(&STRETCH_BYTES, bytes, raw_bytes)?;
        Ok(Self { bytes, pending_bytes: None })
    }

    fn reserve_bytes(budget: &AtomicUsize, bytes: usize, raw_bytes: usize) -> Result<()> {
        budget
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes).filter(|&total| {
                    total <= MAX_STRETCH_BYTES && raw_bytes <= MAX_CHART_SAMPLE_BYTES - total
                })
            })
            .map_err(|_| anyhow::anyhow!("SPEED audio exceeds the PCM memory budget"))?;
        Ok(())
    }

    /// Transfer part of the budget already reserved for this preparation to one PCM.
    fn split(&mut self, bytes: usize, pending_bytes: Arc<AtomicUsize>) -> Self {
        self.bytes -= bytes;
        Self { bytes, pending_bytes: Some(pending_bytes) }
    }
}

impl Drop for StretchReservation {
    fn drop(&mut self) {
        if self.bytes != 0 {
            STRETCH_BYTES.fetch_sub(self.bytes, Ordering::AcqRel);
            if let Some(pending_bytes) = &self.pending_bytes {
                pending_bytes.store(0, Ordering::Release);
            }
        }
    }
}

pub(crate) fn required_variants(
    raw: &SampleBank,
    chart: &PlayableChart,
    cancelled: &impl Fn() -> bool,
) -> Result<HashMap<Variant, FrameRange>> {
    ensure!(!cancelled(), "SPEED audio preparation cancelled");
    let mut variants = HashMap::new();
    if let Some(program) = chart.metadata.conditional.as_ref()
        && chart.metadata.source_format == ChartSourceFormat::Bmson
    {
        let mut visits = 0usize;
        program.visit_sound_variants(MAX_CONDITIONAL_COMBINATIONS, |assets| {
            use bmz_chart::import::error::ImportError;
            visits = visits.saturating_add(assets.len());
            if visits > MAX_ASSET_VISITS || cancelled() {
                return Err(ImportError::InvalidChart {
                    message: "SPEED audio variant enumeration cancelled or over the work limit"
                        .into(),
                });
            }
            for (index, asset) in assets.iter().enumerate() {
                if index.is_multiple_of(256) && cancelled() {
                    return Err(ImportError::InvalidChart {
                        message: "SPEED audio variant enumeration cancelled".into(),
                    });
                }
                let Some(region) = raw.get(asset.id) else {
                    continue;
                };
                variants.entry((asset.id, asset.slice)).or_insert_with(|| match asset.slice {
                    None => (region.start_frame, region.end_frame),
                    Some(slice) => {
                        let sliced = region.with_source_slice(slice);
                        (sliced.start_frame, sliced.end_frame)
                    }
                });
                if variants.len() > MAX_VARIANTS {
                    return Err(ImportError::InvalidChart {
                        message: "SPEED audio exceeds the slice limit".into(),
                    });
                }
            }
            Ok(())
        })?;
    } else {
        // Normal BMSON schedules by ID alone. A reused bank can contain the
        // entire file, while a newly loaded bank already bounds it to the slice.
        for asset in &chart.sounds {
            ensure!(!cancelled(), "SPEED audio preparation cancelled");
            let Some(region) = raw.get(asset.id) else {
                continue;
            };
            let range = match asset.slice {
                Some(slice) if chart.metadata.source_format == ChartSourceFormat::Bmson => {
                    region.chart_slice_range(slice)
                }
                _ => (region.start_frame, region.end_frame),
            };
            variants.insert((asset.id, None), range);
            ensure!(variants.len() <= MAX_VARIANTS, "SPEED audio exceeds the slice limit");
        }
    }
    Ok(variants)
}

pub(crate) fn prepare(
    raw: &SampleBank,
    variants: HashMap<Variant, FrameRange>,
    rate: u16,
    cancelled: &impl Fn() -> bool,
) -> Result<StretchedSamples> {
    let mut previous = HashMap::new();
    if let Some(bank) = raw.stretched.as_ref().filter(|bank| bank.rate == rate) {
        for regions in bank.regions.values() {
            for region in
                regions.default.iter().chain(regions.slices.iter().flat_map(|s| s.values()))
            {
                ensure!(!cancelled(), "SPEED audio preparation cancelled");
                previous.insert((region.source.as_ptr(), region.range), region);
            }
        }
    }
    let mut planned = HashMap::new();
    let mut pcm = HashMap::new();
    let mut aliases = Vec::with_capacity(variants.len());
    let mut bytes = 0usize;
    for ((id, slice), range) in variants {
        ensure!(!cancelled(), "SPEED audio preparation cancelled");
        let region = raw.get(id).context("SPEED audio source is missing")?;
        let source = region.source();
        let (start, end) = range;
        let key: SourceRange = (std::ptr::from_ref(source), range);
        aliases.push(((id, slice), key));
        if let Some(&prepared) = previous.get(&key) {
            pcm.entry(key).or_insert_with(|| prepared.clone());
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(entry) = planned.entry(key) {
            let frames = stretched_frame_count(end - start, rate)?;
            let samples = frames
                .checked_mul(usize::from(source.channels))
                .context("SPEED audio sample count overflow")?;
            AudioDecodeLimits::default()
                .check_samples(source.channels, source.sample_rate, samples)
                .map_err(anyhow::Error::msg)?;
            let pcm_bytes = samples.checked_mul(size_of::<f32>()).context("PCM size overflow")?;
            bytes = bytes.checked_add(pcm_bytes).context("SPEED audio byte count overflow")?;
            ensure!(bytes <= MAX_STRETCH_BYTES, "SPEED audio exceeds the PCM memory budget");
            entry.insert((region, frames, pcm_bytes));
        }
    }
    let mut raw_bytes = 0usize;
    let mut raw_sources = HashSet::new();
    for (_, region) in raw.regions() {
        ensure!(!cancelled(), "SPEED audio preparation cancelled");
        let source = region.source();
        if raw_sources.insert(std::ptr::from_ref(source)) {
            raw_bytes =
                raw_bytes.saturating_add(source.frames.capacity().saturating_mul(size_of::<f32>()));
        }
    }
    ensure!(!cancelled(), "SPEED audio preparation cancelled");
    let mut reservation = StretchReservation::new(bytes, raw_bytes)?;
    for (key, (region, frames, pcm_bytes)) in planned {
        ensure!(!cancelled(), "SPEED audio preparation cancelled");
        let source = region.source();
        let channels = usize::from(source.channels);
        let (_, range @ (start, end)) = key;
        let input = &source.frames[start * channels..end * channels];
        let output = stretch(input, channels, source.sample_rate, rate, frames, cancelled)?;
        let pending_bytes = Arc::new(AtomicUsize::new(pcm_bytes));
        pcm.insert(
            key,
            Arc::new(PreparedRegion {
                source: region.source_identity(),
                range,
                region: SampleRegion::stretched(
                    Arc::new(DecodedSample {
                        channels: source.channels,
                        sample_rate: source.sample_rate,
                        frames: output,
                    }),
                    reservation.split(pcm_bytes, pending_bytes.clone()),
                ),
                pending_bytes,
            }),
        );
    }
    let mut regions = HashMap::<SoundId, StretchedRegions>::new();
    for ((id, slice), key) in aliases {
        let regions = regions.entry(id).or_default();
        let region = pcm[&key].clone();
        match slice {
            None => regions.default = Some(region),
            Some(slice) => {
                Arc::make_mut(regions.slices.get_or_insert_with(Arc::default))
                    .insert(slice, region);
            }
        }
    }
    ensure!(!cancelled(), "SPEED audio preparation cancelled");
    let release =
        StretchPcmRelease(pcm.values().map(|region| region.pending_bytes.clone()).collect());
    Ok(StretchedSamples { regions, release, rate })
}

fn stretched_frame_count(input_frames: usize, rate: u16) -> Result<usize> {
    let rate = u128::from(rate);
    ensure!(rate > 0, "invalid SPEED audio rate");
    let frames = (input_frames as u128 * 100 + rate / 2) / rate;
    Ok(usize::try_from(frames)?.max(usize::from(input_frames != 0)))
}

const ATTACK_NOISE_FLOOR: f32 = 0.000_01;
const PERIOD_MATCH_TOLERANCE: f32 = 0.1;
const PERIOD_MATCH_CYCLES: usize = 3;
// Cumulative candidate periods, start positions and frame comparisons per PCM channel.
const MAX_FORWARD_SEARCH_WORK: usize = 16 * 1024 * 1024;
const PERIODIC_ATTACK_DEVIATION: f32 = 0.5;

struct Attack<'a> {
    range: Range<usize>,
    cycle: Option<ChannelCycle<'a>>,
}

type ChannelAttacks<'a> = [Vec<Attack<'a>>; MAX_AUDIO_CHANNELS as usize];

#[derive(Clone, Copy)]
struct ChannelCycle<'a> {
    cycle: &'a [f32],
    end: usize,
    peak: f32,
}

impl ChannelCycle<'_> {
    fn sample(&self, frame: usize, channels: usize, channel: usize) -> f32 {
        let period = self.cycle.len() / channels;
        let phase = (frame + period - self.end % period) % period;
        safe_pcm(self.cycle[phase * channels + channel])
    }

    fn is_impact(&self, sample: f32, expected: f32) -> bool {
        (sample - expected).abs() > (PERIODIC_ATTACK_DEVIATION * self.peak).max(ATTACK_NOISE_FLOOR)
    }
}

fn stretch(
    input: &[f32],
    channels: usize,
    sample_rate: u32,
    rate: u16,
    frames: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<f32>> {
    ensure!(!cancelled(), "SPEED audio preparation cancelled");
    let count = frames.checked_mul(channels).context("SPEED PCM size overflow")?;
    let mut output = Vec::new();
    output.try_reserve_exact(count).context("failed to allocate SPEED PCM")?;
    output.resize(count, 0.0);
    if frames == 0 {
        return Ok(output);
    }
    let quiet_frames = (sample_rate as usize / 1_000).max(1);
    let isolated = detect_isolated_ranges(input, channels, quiet_frames, cancelled)?;
    let mut forward_work = [MAX_FORWARD_SEARCH_WORK; MAX_AUDIO_CHANNELS as usize];
    let forward_work = &mut forward_work[..channels];
    if isolated.is_empty() {
        stretch_passage(input, &mut output, forward_work, sample_rate, rate, None, cancelled)?;
        return Ok(output);
    }

    // Keep quiet gaps and isolated passages at their scaled positions.
    // Grains from neighboring passages cannot reintroduce an earlier attack.
    let mut source_end = 0;
    let mut dest_end = 0;
    let destination = |start| scaled_position(start, rate).min(frames - 1);
    for (index, range) in isolated.iter().enumerate() {
        ensure!(!cancelled(), "SPEED audio preparation cancelled");
        let dest = destination(range.start);
        let next = isolated.get(index + 1).map_or(frames, |next| destination(next.start));
        synthesize_wsola(
            &input[source_end * channels..range.start * channels],
            &mut output[dest_end * channels..dest * channels],
            channels,
            sample_rate,
            &[],
            0,
            cancelled,
        )?;
        source_end = range.end;
        dest_end = scaled_position(range.end, rate).clamp(dest + 1, frames).min(next);
        stretch_passage(
            &input[range.start * channels..source_end * channels],
            &mut output[dest * channels..dest_end * channels],
            forward_work,
            sample_rate,
            rate,
            Some(range.start),
            cancelled,
        )?;
    }
    synthesize_wsola(
        &input[source_end * channels..],
        &mut output[dest_end * channels..],
        channels,
        sample_rate,
        &[],
        0,
        cancelled,
    )?;
    Ok(output)
}

fn scaled_position(frame: usize, rate: u16) -> usize {
    (frame as u128 * 100 / u128::from(rate)) as usize
}

fn wsola_grain_frames(sample_rate: u32) -> usize {
    ((sample_rate / 50) as usize).max(2)
}

fn pcm_peak(pcm: &[f32]) -> f32 {
    pcm.iter().map(|&sample| safe_pcm(sample).abs()).fold(0.0, f32::max)
}

fn pcm_channel_peaks(pcm: &[f32], channels: usize) -> [f32; MAX_AUDIO_CHANNELS as usize] {
    let mut peaks = [0.0_f32; MAX_AUDIO_CHANNELS as usize];
    for frame in pcm.chunks_exact(channels) {
        for (peak, &sample) in peaks.iter_mut().zip(frame) {
            *peak = peak.max(safe_pcm(sample).abs());
        }
    }
    peaks
}

fn write_attack(input: &[f32], output: &mut [f32], channels: usize) {
    if output.len() == input.len() {
        for (dst, &src) in output.iter_mut().zip(input) {
            *dst = safe_pcm(src);
        }
        return;
    }
    // At fast rates keep the strongest frame in each time bucket. Copy every
    // channel from that frame so the peak and stereo phase survive together.
    let input_frames = input.len() / channels;
    let output_frames = output.len() / channels;
    for (frame, dst) in output.chunks_exact_mut(channels).enumerate() {
        let start = frame * input_frames / output_frames;
        let end = (frame + 1) * input_frames / output_frames;
        let src = input[start * channels..end * channels]
            .chunks_exact(channels)
            .max_by(|a, b| pcm_peak(a).total_cmp(&pcm_peak(b)))
            .expect("each compressed attack frame covers at least one input frame");
        for (dst, &src) in dst.iter_mut().zip(src) {
            *dst = safe_pcm(src);
        }
    }
}

fn stretch_passage(
    input: &[f32],
    output: &mut [f32],
    forward_work: &mut [usize],
    sample_rate: u32,
    rate: u16,
    isolated_start: Option<usize>,
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    let channels = forward_work.len();
    let frames = output.len() / channels;
    let input_frames = input.len() / channels;
    if frames == 0 || input_frames == 0 {
        return Ok(());
    }
    let quiet_frames = (sample_rate as usize / 1_000).max(1);
    let max_attack = (sample_rate as usize / 125).max(1); // 8 ms
    let mut attacks = detect_attacks(input, forward_work, quiet_frames, max_attack, cancelled)?;
    let source_start = isolated_start.unwrap_or(0);
    let dest_start = scaled_position(source_start, rate);
    let scaled = |frame| scaled_position(source_start + frame, rate) - dest_start;
    let destination = |start| scaled(start).min(frames - 1);
    // Sub-frame attacks can use one frame. Cap the span at the passage or
    // next attack so writeback leaves the rest of the synthesized PCM intact.
    let scaled_end = |end, dest| scaled(end).clamp(dest + 1, frames);

    let next_attack = attacks
        .iter()
        .filter_map(|track| track.first().map(|attack| attack.range.start))
        .min()
        .unwrap_or(input_frames);
    let limit = max_attack.min(next_attack);
    let onset_peak = if isolated_start.is_some() {
        pcm_peak(&input[..quiet_frames.min(limit) * channels])
    } else {
        pcm_peak(&input[..channels])
    };
    let mut onset_end = 0;
    let mut onset_frames = 0;
    if onset_peak >= ATTACK_NOISE_FLOOR {
        let end = attack_end(0..limit, quiet_frames, |frame| {
            pcm_peak(&input[frame * channels..(frame + 1) * channels]) >= onset_peak * 0.75
        });
        let periodic = find_periodic_start(input, forward_work, 0..end, cancelled)?;
        // A continuous onset needs either a fall in level or a transition
        // into a repeating waveform before we remove it from the WSOLA windows.
        if let Some((start, period)) = periodic {
            onset_end = add_leading_periodic_attacks(
                input,
                channels,
                start,
                period,
                &mut attacks[..channels],
                cancelled,
            )?;
        } else if isolated_start.is_some() || end <= limit.saturating_sub(quiet_frames) {
            onset_end = end;
        }
        let next = if next_attack == input_frames { frames } else { destination(next_attack) };
        onset_frames = onset_end.min(scaled_end(onset_end, 0)).min(next);
        if periodic.is_none() && onset_frames > 0 {
            write_attack(
                &input[..onset_end * channels],
                &mut output[..onset_frames * channels],
                channels,
            );
        }
    }

    synthesize_wsola(
        input,
        &mut output[onset_frames * channels..],
        channels,
        sample_rate,
        &attacks[..channels],
        onset_end,
        cancelled,
    )?;

    for (channel, track) in attacks[..channels].iter().enumerate() {
        for (index, attack) in track.iter().enumerate() {
            ensure!(!cancelled(), "SPEED audio preparation cancelled");
            let range = &attack.range;
            let dest = destination(range.start);
            let next = track.get(index + 1).map_or(frames, |next| destination(next.range.start));
            let count = range.len().min(scaled_end(range.end, dest).min(next) - dest);
            // At fast rates keep the largest deviation from the periodic background
            // in each bucket, or the largest amplitude when there is no reference.
            for (frame, dst) in output[dest * channels..(dest + count) * channels]
                .chunks_exact_mut(channels)
                .enumerate()
            {
                let start = range.start + frame * range.len() / count;
                let end = range.start + (frame + 1) * range.len() / count;
                let (sample, _) = (start..end)
                    .map(|source| {
                        let sample = safe_pcm(input[source * channels + channel]);
                        let background = attack
                            .cycle
                            .map_or(0.0, |cycle| cycle.sample(source, channels, channel));
                        (sample, (sample - background).abs())
                    })
                    .max_by(|(_, a), (_, b)| a.total_cmp(b))
                    .expect("each attack bucket covers at least one input frame");
                dst[channel] = sample;
            }
        }
    }
    Ok(())
}

fn add_leading_periodic_attacks<'a>(
    input: &'a [f32],
    channels: usize,
    start: usize,
    period: usize,
    attacks: &mut [Vec<Attack<'a>>],
    cancelled: &impl Fn() -> bool,
) -> Result<usize> {
    if start == 0 {
        return Ok(0);
    }
    let cycle = &input[start * channels..(start + period) * channels];
    let peaks = pcm_channel_peaks(cycle, channels);
    // Use the confirmed sustain to recognize an already playing channel.
    // Two earlier cycles also suffice to recognize the same tone at a different gain.
    // The detected boundary can fall in the quiet tail of the last cycle.
    // Test two full phase-aligned cycles so the tail can complete the prefix.
    let prefix_end = start.max(2 * period);
    // WSOLA can skip the prefix shared by the attacks. Start as soon as any
    // channel has an audible background to keep, then restore each attack on its own.
    let mut shared_end = start;
    for (channel, (track, &peak)) in attacks.iter_mut().zip(&peaks).enumerate() {
        let reference = ChannelCycle { cycle, end: start + period, peak };
        let tolerance = (peak * PERIOD_MATCH_TOLERANCE).max(ATTACK_NOISE_FLOOR);
        // This channel may have recovered before the joint periodic boundary.
        let end = (0..start)
            .rfind(|&frame| {
                let sample = safe_pcm(input[frame * channels + channel]);
                let expected = reference.sample(frame, channels, channel);
                (sample - expected).abs() > tolerance
            })
            .map_or(0, |frame| frame + 1);
        let continues = end == 0
            || (peak >= ATTACK_NOISE_FLOOR && {
                // Anchor the gain at a peak, even if the prefix starts at a zero crossing.
                let gain_frame = (0..period)
                    .find(|&frame| reference.sample(frame, channels, channel).abs() == peak)
                    .expect("the cycle contains its peak");
                continues_at_gain(
                    &input[..prefix_end * channels],
                    channels,
                    0,
                    channel,
                    reference,
                    gain_frame,
                    cancelled,
                )?
            });
        if !continues {
            shared_end = shared_end.min(end);
            track.insert(0, Attack { range: 0..end, cycle: Some(reference) });
        } else if peak >= ATTACK_NOISE_FLOOR {
            shared_end = 0;
        }
    }
    Ok(shared_end)
}

/// WSOLA uses one time shift for every channel. Correlate channel samples
/// independently so opposite-phase stereo does not cancel in the search.
fn synthesize_wsola(
    input: &[f32],
    output: &mut [f32],
    channels: usize,
    sample_rate: u32,
    attacks: &[Vec<Attack<'_>>],
    source_start: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    let frames = output.len() / channels;
    let input_frames = input.len() / channels - source_start;
    if frames == 0 || input_frames == 0 {
        return Ok(());
    }
    let compressing = frames < input_frames;
    let mut grain = wsola_grain_frames(sample_rate).min(input_frames);
    if compressing && frames <= grain {
        // A single initial grain would just crop the end of this passage.
        grain = (frames / 2).max(2).min(grain);
    }
    let overlap = (grain * 2 / 5).max(1).min(grain.saturating_sub(1));
    let hop = grain - overlap;
    let window = |start| background_window(input, channels, attacks, source_start, start);
    let mut initial = window(0);
    for (frame, dst) in output.chunks_exact_mut(channels).take(grain).enumerate() {
        for (channel, dst) in dst.iter_mut().enumerate() {
            *dst = initial(frame, channel);
        }
    }
    let search = (sample_rate as usize / 125).max(1);
    let stride = (sample_rate as usize / 8_000).max(1);
    for dest in (hop..frames.saturating_sub(overlap)).step_by(hop) {
        if cancelled() {
            bail!("SPEED audio preparation cancelled");
        }
        let length = grain.min(frames - dest);
        let expected = (dest as u128 * input_frames as u128 / frames as u128) as usize;
        let max_start = input_frames - length;
        let expected = expected.min(max_start);
        let left = expected.saturating_sub(search);
        let right = expected.saturating_add(search).min(max_start);
        let existing = &output[dest * channels..(dest + overlap) * channels];
        let score = |start: usize| {
            let (mut dot, mut energy) = (0.0f32, 0.0f32);
            let mut source = window(start);
            for (frame, dst) in existing.chunks_exact(channels).enumerate().step_by(stride) {
                for (channel, &sample) in dst.iter().take(2).enumerate() {
                    let value = source(frame, channel);
                    dot += safe_pcm(sample) * value;
                    energy += value * value;
                }
            }
            dot / (energy + 1e-12).sqrt()
        };
        let mut chosen = max_start;
        if !compressing || dest + length < frames {
            chosen = expected;
            let mut best = score(expected);
            for candidate in (left..=right).step_by(stride) {
                let value = score(candidate);
                if value > best {
                    best = value;
                    chosen = candidate;
                }
            }
            let coarse = chosen;
            for candidate in coarse.saturating_sub(stride - 1).max(left)
                ..=coarse.saturating_add(stride - 1).min(right)
            {
                let value = score(candidate);
                if value > best {
                    best = value;
                    chosen = candidate;
                }
            }
        }
        let mut source = window(chosen);
        for frame in 0..length {
            let weight = ((frame + 1) as f32 / (overlap + 1) as f32).min(1.0);
            for channel in 0..channels {
                let dst = &mut output[(dest + frame) * channels + channel];
                let src = source(frame, channel);
                *dst += (src - *dst) * weight;
            }
        }
    }
    Ok(())
}

fn detect_attacks<'a>(
    input: &'a [f32],
    forward_work: &mut [usize],
    quiet_frames: usize,
    max_attack: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<ChannelAttacks<'a>> {
    let mut attacks = std::array::from_fn(|_| Vec::new());
    let channels = forward_work.len();
    for (channel, work) in forward_work.iter_mut().enumerate() {
        attacks[channel] = detect_channel_attacks(
            input,
            channels,
            channel,
            quiet_frames,
            max_attack,
            work,
            cancelled,
        )?;
    }
    Ok(attacks)
}

fn detect_channel_attacks<'a>(
    input: &'a [f32],
    channels: usize,
    channel: usize,
    quiet_frames: usize,
    max_attack: usize,
    forward_work: &mut usize,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<Attack<'a>>> {
    let mut attacks = Vec::new();
    let frames = input.len() / channels;
    if frames == 0 {
        return Ok(attacks);
    }
    // The envelope is the fallback when no periodic background can explain
    // this channel. Its release bridges brief zero crossings.
    let pcm = |frame: usize| safe_pcm(input[frame * channels + channel]);
    let release = (-1.0 / (2 * quiet_frames) as f32).exp();
    let mut previous_peak = pcm(0).abs();
    let mut frame = 1;
    let mut check_at = 0;
    let mut reference = None::<ChannelCycle<'_>>;
    // Bound the exhaustive sweep to about 100 ms. A measured crest interval
    // can also identify a longer cycle without enumerating the shorter lags.
    let mut backward = PrecedingCycleSearch {
        next_period: 2,
        max_period: quiet_frames * 100,
        budget: quiet_frames * 128,
    };
    let mut previous_crest = None;
    let mut forward_lookahead = quiet_frames * 128;
    let mut budget_frame = 0;
    while frame < frames {
        if frame >= check_at {
            ensure!(!cancelled(), "SPEED audio preparation cancelled");
            check_at = frame + quiet_frames * 128;
        }
        let sample = pcm(frame);
        let peak = sample.abs();
        // At the start of a clip there may be neither a preceding signal nor
        // a quiet run yet. A steady tone starting at zero seeds the envelope.
        let has_history = previous_peak >= ATTACK_NOISE_FLOOR || frame >= quiet_frames;
        let baseline = previous_peak * 5.0;
        previous_peak = peak.max(previous_peak * release);
        if has_history {
            let last = pcm(frame - 1);
            if frame >= 2
                && last.abs() >= ATTACK_NOISE_FLOOR
                && last > pcm(frame - 2)
                && last >= sample
                && let Some(previous) = previous_crest.replace(frame - 1)
            {
                let period = frame - 1 - previous;
                if reference.is_none_or(|cycle| cycle.cycle.len() / channels != period) {
                    // Consecutive crests nominate a lag, including after a noisy prefix.
                    // Their intervals are disjoint, so checking three cycles per crest is linear.
                    let mut crest = PrecedingCycleSearch {
                        next_period: period,
                        max_period: period,
                        budget: PERIOD_MATCH_CYCLES * period,
                    };
                    if let Some(cycle) =
                        crest.preceding_cycle(input, channels, frame, channel, cancelled)?
                    {
                        reference = Some(cycle);
                    }
                }
            }
            if let Some(cycle) = &mut reference {
                if frame - cycle.end >= cycle.cycle.len() / channels {
                    refresh_period_reference(input, channels, frame, channel, cycle, cancelled)?;
                }
            } else {
                let elapsed = frame - budget_frame;
                backward.budget = backward.budget.saturating_add(elapsed.saturating_mul(32));
                forward_lookahead = forward_lookahead.saturating_add(elapsed.saturating_mul(8));
                budget_frame = frame;
                if sample.abs().max(last.abs()) >= ATTACK_NOISE_FLOOR
                    && (sample - last).abs() >= ATTACK_NOISE_FLOOR
                {
                    reference =
                        backward.preceding_cycle(input, channels, frame, channel, cancelled)?;
                }
            }
            let limit = (frame + max_attack).min(frames);
            if let Some(cycle) = reference {
                let expected = cycle.sample(frame, channels, channel);
                if period_samples_differ(sample, expected, cycle.peak, PERIOD_MATCH_TOLERANCE) {
                    reference = None;
                    if let Some(attack) = confirm_periodic_attack(
                        input,
                        channels,
                        channel,
                        frame..limit,
                        quiet_frames,
                        cycle,
                        cancelled,
                    )? {
                        previous_peak = cycle.peak;
                        frame = attack.range.end;
                        attacks.push(attack);
                        continue;
                    }
                }
            } else if peak >= ATTACK_NOISE_FLOOR && peak > baseline {
                let threshold = (peak * 0.2).max(baseline).max(ATTACK_NOISE_FLOOR);
                let end =
                    attack_end(frame..limit, quiet_frames, |index| pcm(index).abs() >= threshold);
                let peak = (frame..end).map(|index| pcm(index).abs()).fold(0.0, f32::max);
                // Spend elapsed input frames on lookahead once per envelope onset.
                // Even adjacent onsets can check three cycles of the attack's length.
                let lookahead = forward_lookahead.max((end - frame) * PERIOD_MATCH_CYCLES);
                forward_lookahead = 0;
                let periodic = search_periods(
                    end.saturating_add(lookahead).min(frames),
                    frame..end,
                    forward_work,
                    PERIOD_MATCH_TOLERANCE,
                    |a, b, tolerance| period_samples_differ(pcm(a), pcm(b), peak, tolerance),
                    cancelled,
                )
                .or_else(PeriodSearchStop::envelope_fallback)?;
                let end = periodic.map_or(end, |(start, _)| start);
                if frame < end {
                    attacks.push(Attack { range: frame..end, cycle: None });
                    frame = end;
                    continue;
                }
            }
        }
        frame += 1;
    }
    Ok(attacks)
}

fn frames_differ(a: &[f32], b: &[f32], peaks: &[f32], relative_tolerance: f32) -> bool {
    a.iter().zip(b).zip(peaks).any(|((&a, &b), &peak)| {
        period_samples_differ(safe_pcm(a), safe_pcm(b), peak, relative_tolerance)
    })
}

fn period_samples_differ(sample: f32, expected: f32, peak: f32, tolerance: f32) -> bool {
    sample.abs().max(expected.abs()) >= ATTACK_NOISE_FLOOR
        && (sample - expected).abs() > peak.max(ATTACK_NOISE_FLOOR) * tolerance
}

fn refresh_period_reference<'a>(
    input: &'a [f32],
    channels: usize,
    frame: usize,
    channel: usize,
    reference: &mut ChannelCycle<'a>,
    cancelled: &impl Fn() -> bool,
) -> Result<()> {
    // These samples matched while being scanned for attacks. Refresh before
    // looking at the current frame so it is compared to the last complete cycle.
    let cycle = &input[frame * channels - reference.cycle.len()..frame * channels];
    let mut peak: f32 = 0.0;
    for (offset, samples) in cycle.chunks_exact(channels).enumerate() {
        if offset.is_multiple_of(16_384) {
            ensure!(!cancelled(), "SPEED audio preparation cancelled");
        }
        peak = peak.max(safe_pcm(samples[channel]).abs());
    }
    *reference = ChannelCycle { cycle, end: frame, peak };
    Ok(())
}

fn confirm_periodic_attack<'a>(
    input: &'a [f32],
    channels: usize,
    channel: usize,
    candidate: Range<usize>,
    quiet_frames: usize,
    reference: ChannelCycle<'a>,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<Attack<'a>>> {
    let start = candidate.start;
    let mut end = start;
    let mut confirmed = false;
    for frame in candidate {
        let sample = safe_pcm(input[frame * channels + channel]);
        let expected = reference.sample(frame, channels, channel);
        if !period_samples_differ(sample, expected, reference.peak, PERIOD_MATCH_TOLERANCE) {
            if frame + 1 - end >= quiet_frames {
                break;
            }
            continue;
        }
        if reference.is_impact(sample, expected) {
            let cycle_end = (frame * channels + reference.cycle.len()).min(input.len());
            if continues_at_gain(
                &input[frame * channels..cycle_end],
                channels,
                frame,
                channel,
                reference,
                0,
                cancelled,
            )? {
                break;
            }
            confirmed = true;
        }
        // Even a weak deviation keeps the candidate open for a later peak.
        end = frame + 1;
    }
    Ok(confirmed.then_some(Attack { range: start..end, cycle: Some(reference) }))
}

fn continues_at_gain(
    input: &[f32],
    channels: usize,
    start: usize,
    channel: usize,
    cycle: ChannelCycle<'_>,
    gain_frame: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<bool> {
    let reference = cycle.sample(start + gain_frame, channels, channel);
    if reference.abs() < ATTACK_NOISE_FLOOR {
        return Ok(false);
    }
    let gain = safe_pcm(input[gain_frame * channels + channel]) / reference;
    if gain <= 0.0 {
        return Ok(false);
    }
    let peak = cycle.peak;
    let tolerance = (peak * gain * PERIOD_MATCH_TOLERANCE).max(ATTACK_NOISE_FLOOR);
    let mut varies = false;
    for (frame, actual) in input.chunks_exact(channels).enumerate() {
        if frame != 0 && frame.is_multiple_of(16_384) {
            ensure!(!cancelled(), "SPEED audio preparation cancelled");
        }
        let expected = cycle.sample(start + frame, channels, channel);
        let actual = safe_pcm(actual[channel]);
        if (actual - expected * gain).abs() > tolerance {
            return Ok(false);
        }
        varies |= (expected - reference).abs() > 2.0 * peak * PERIOD_MATCH_TOLERANCE;
    }
    Ok(varies)
}

struct PrecedingCycleSearch {
    next_period: usize,
    max_period: usize,
    budget: usize,
}

impl PrecedingCycleSearch {
    /// Confirm three cycles before a change and retain the last cycle as a
    /// phase-aligned background for detection, WSOLA and writeback.
    fn preceding_cycle<'a>(
        &mut self,
        input: &'a [f32],
        channels: usize,
        end: usize,
        channel: usize,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<ChannelCycle<'a>>> {
        if self.next_period > end / PERIOD_MATCH_CYCLES {
            return Ok(None);
        }
        let pcm = |frame: usize| safe_pcm(input[frame * channels + channel]);
        let last = pcm(end - 1);
        let mut peak = last.abs();
        let mut variation: f32 = 0.0;
        // A resumed candidate has a new endpoint. Rebuild its peak and variation
        // there once we can afford both that scan and a full three-cycle check.
        if self.next_period > 2 {
            // Rebuild P - 2 samples, add one candidate, then compare 2P frames.
            if self.budget < PERIOD_MATCH_CYCLES * self.next_period - 1 {
                return Ok(None);
            }
            for frame in end - (self.next_period - 1)..end - 1 {
                if frame.is_multiple_of(16_384) {
                    ensure!(!cancelled(), "SPEED audio preparation cancelled");
                }
                let value = pcm(frame);
                peak = peak.max(value.abs());
                variation = variation.max((value - last).abs());
            }
            self.budget -= self.next_period - 2;
        }
        for period in self.next_period..=self.max_period.min(end / PERIOD_MATCH_CYCLES) {
            if self.budget == 0 {
                self.next_period = period;
                return Ok(None);
            }
            #[cfg(test)]
            tests::PERIOD_CANDIDATES.set(tests::PERIOD_CANDIDATES.get() + 1);
            self.budget -= 1;
            if period.is_multiple_of(256) {
                ensure!(!cancelled(), "SPEED audio preparation cancelled");
            }
            let start = end - period;
            let first = pcm(start);
            peak = peak.max(first.abs());
            variation = variation.max((first - last).abs());
            if peak < ATTACK_NOISE_FLOOR || variation <= 2.0 * peak * PERIOD_MATCH_TOLERANCE {
                continue;
            }
            let history = end - PERIOD_MATCH_CYCLES * period..start;
            match compare_period_frames(
                history.rev(),
                &mut self.budget,
                |frame| {
                    period_samples_differ(
                        pcm(frame),
                        pcm(frame + period),
                        peak,
                        PERIOD_MATCH_TOLERANCE,
                    )
                },
                cancelled,
            ) {
                Ok(Some(_)) => continue,
                Err(PeriodSearchStop::Budget) => {
                    self.next_period = period;
                    return Ok(None);
                }
                Err(PeriodSearchStop::Cancelled) => bail!("SPEED audio preparation cancelled"),
                Ok(None) => {}
            }
            self.next_period = 2;
            return Ok(Some(ChannelCycle {
                cycle: &input[start * channels..end * channels],
                end,
                peak,
            }));
        }
        self.next_period = 2;
        Ok(None)
    }
}

fn attack_end(
    candidate: Range<usize>,
    quiet_frames: usize,
    in_attack: impl Fn(usize) -> bool,
) -> usize {
    let mut end = candidate.start + 1;
    for frame in candidate {
        if in_attack(frame) {
            end = frame + 1;
        } else if frame + 1 - end >= quiet_frames {
            break;
        }
    }
    end
}

/// A loud onset can lead directly into a steady waveform. Find where the
/// waveform first repeats so only the preceding transient is protected.
fn find_periodic_start(
    input: &[f32],
    forward_work: &mut [usize],
    attack: Range<usize>,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<(usize, usize)>> {
    let channels = forward_work.len();
    let available = *forward_work.iter().min().expect("at least one PCM channel");
    if available == 0 {
        return Ok(None);
    }
    let mut remaining = available;
    let peaks = pcm_channel_peaks(&input[attack.start * channels..attack.end * channels], channels);
    let pcm = |frame| &input[frame * channels..(frame + 1) * channels];
    let periodic = search_periods(
        input.len() / channels,
        attack,
        &mut remaining,
        PERIOD_MATCH_TOLERANCE,
        |a, b, threshold| frames_differ(pcm(a), pcm(b), &peaks, threshold),
        cancelled,
    )
    .or_else(PeriodSearchStop::envelope_fallback)?;
    for work in forward_work {
        *work -= available - remaining;
    }
    Ok(periodic)
}

fn search_periods(
    frames: usize,
    attack: Range<usize>,
    remaining: &mut usize,
    tolerance: f32,
    differs: impl Fn(usize, usize, f32) -> bool,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<(usize, usize)>, PeriodSearchStop> {
    #[cfg(test)]
    let differs = |a, b, tolerance| {
        tests::FORWARD_COMPARISONS.set(tests::FORWARD_COMPARISONS.get() + 1);
        differs(a, b, tolerance)
    };
    let max_period = (frames - attack.start) / PERIOD_MATCH_CYCLES;
    if attack.is_empty() || max_period < 2 || *remaining == 0 {
        return Ok(None);
    }
    // A flat pulse needs protection. No set of cycles contained in this
    // initial flat portion can have enough variation to match a tone.
    let Some(first_change) = compare_period_frames(
        attack.start + 1..frames,
        remaining,
        |frame| differs(attack.start, frame, tolerance),
        cancelled,
    )?
    else {
        return Ok(None);
    };
    let mut sustain_scan = attack.end + 1;
    let mut sustain_change = None;
    let mut flat_start = attack.start;
    let mut flat_end = flat_start + 1;
    // A match exactly at the end also gives a phase reference for the onset.
    let mut steady_start = attack.end + 1;
    let mut matching_period = None;
    let min_period = (first_change.saturating_sub(attack.end) / PERIOD_MATCH_CYCLES + 1).max(2);
    let mut band_end = 0;
    let mut comparisons_by_start = vec![0; attack.len() + 1];
    for period in min_period..=max_period {
        spend_period_work(remaining, cancelled)?;
        #[cfg(test)]
        tests::PERIOD_CANDIDATES.set(tests::PERIOD_CANDIDATES.get() + 1);
        if period > attack.len() && period >= band_end {
            // Long lags can cost more than the whole attack to verify. Bound
            // them per octave at each start, including the attack's end.
            band_end = (period + 1).next_power_of_two();
            comparisons_by_start.fill(band_end.saturating_mul(32));
        }
        let span = PERIOD_MATCH_CYCLES * period;
        // A candidate starts within the attack or at its end. The cycles
        // used to confirm it can extend into the remaining PCM.
        let last_start = (steady_start - 1).min(frames - span);
        let mut start = attack.start.max((first_change + 1).saturating_sub(span));
        if start > last_start {
            continue;
        }
        // If the change in the sustain is inside every candidate window,
        // check both sides of it first. Long flat half-cycles can match for
        // thousands of frames at the wrong lag before reaching this edge.
        let comparison_end = start + span - period;
        if attack.end < comparison_end {
            // Extend this scan only as far as the current lag can use it.
            if sustain_change.is_none() && sustain_scan < comparison_end {
                sustain_change = compare_period_frames(
                    sustain_scan..comparison_end,
                    remaining,
                    |frame| differs(attack.end, frame, tolerance),
                    cancelled,
                )?;
                sustain_scan = comparison_end;
            }
            if let Some(change) = sustain_change.filter(|&change| change < comparison_end)
                && compare_period_frames(
                    change - 1..=change,
                    remaining,
                    |frame| differs(frame, frame + period, tolerance),
                    cancelled,
                )?
                .is_some()
            {
                continue;
            }
        }
        // All final cycles begin at or after this lag's earliest final cycle.
        // Extend its flat run only as far as needed; both ends advance across
        // lags. A final cycle wholly inside the run cannot confirm a period.
        let first_cycle = attack.start + span - period;
        if first_cycle >= flat_end {
            flat_start = first_cycle;
            flat_end = first_cycle + 1;
        }
        let scan_end = last_start + span;
        if flat_end < scan_end {
            flat_end = compare_period_frames(
                flat_end..scan_end,
                remaining,
                |frame| differs(flat_start, frame, 0.0),
                cancelled,
            )?
            .unwrap_or(scan_end);
        }
        start = start.max((flat_end + 1).saturating_sub(span));
        while start <= last_start {
            spend_period_work(remaining, cancelled)?;
            let cycle = start + span - period;
            // A short lag always gets a complete three-cycle check. Mismatches
            // advance past the failed frame and flat matches advance a cycle,
            // so visiting all starts costs O(attack length + period) per lag.
            let mut full_check = span;
            let work = if period <= attack.len() {
                &mut full_check
            } else {
                &mut comparisons_by_start[start - attack.start]
            };
            if *work == 0 {
                start += 1;
                continue;
            }
            // Look for a mismatch near the transient first. Longer harmonics
            // then fail there without re-scanning the confirmed sustain.
            let mismatch = compare_period_frames(
                (start..cycle).take(*work),
                remaining,
                |frame| {
                    *work -= 1;
                    differs(frame, frame + period, tolerance)
                },
                cancelled,
            )?;
            if let Some(frame) = mismatch {
                start = frame + 1;
                continue;
            }
            // Require variation in the last cycle before confirming a period.
            if compare_period_frames(
                (cycle + 1..cycle + period).take(*work),
                remaining,
                |frame| {
                    *work -= 1;
                    differs(cycle, frame, 2.0 * tolerance)
                },
                cancelled,
            )?
            .is_some()
            {
                if start == attack.start {
                    return Ok(Some((start, period)));
                }
                steady_start = start;
                matching_period = Some((start, period));
                break;
            }
            // An incomplete check says nothing about neighboring starts.
            start += if *work == 0 { 1 } else { period };
        }
    }
    Ok(matching_period)
}

#[derive(Debug)]
enum PeriodSearchStop {
    Budget,
    Cancelled,
}

impl PeriodSearchStop {
    fn envelope_fallback(self) -> Result<Option<(usize, usize)>> {
        match self {
            Self::Budget => Ok(None),
            Self::Cancelled => bail!("SPEED audio preparation cancelled"),
        }
    }
}

fn spend_period_work(
    remaining: &mut usize,
    cancelled: &impl Fn() -> bool,
) -> Result<(), PeriodSearchStop> {
    *remaining = remaining.checked_sub(1).ok_or(PeriodSearchStop::Budget)?;
    if remaining.is_multiple_of(16_384) && cancelled() {
        return Err(PeriodSearchStop::Cancelled);
    }
    Ok(())
}

fn compare_period_frames(
    frames: impl Iterator<Item = usize>,
    remaining: &mut usize,
    mut differs: impl FnMut(usize) -> bool,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<usize>, PeriodSearchStop> {
    for frame in frames {
        spend_period_work(remaining, cancelled)?;
        if differs(frame) {
            return Ok(Some(frame));
        }
    }
    Ok(None)
}

/// Find isolated activity between quiet runs. A brief dip inside a waveform
/// (for example at a zero crossing) belongs to the same activity.
fn detect_isolated_ranges(
    input: &[f32],
    channels: usize,
    quiet_frames: usize,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<Range<usize>>> {
    let check_interval = quiet_frames * 128;
    let mut ranges = Vec::new();
    let mut active: Option<Range<usize>> = None;
    for (index, frame) in input.chunks_exact(channels).enumerate() {
        if index.is_multiple_of(check_interval) && cancelled() {
            bail!("SPEED audio preparation cancelled");
        }
        // A quiet transient remains eligible even when the clip also has a
        // much louder hit.
        if pcm_peak(frame) >= ATTACK_NOISE_FLOOR {
            active.get_or_insert(index..index + 1).end = index + 1;
        } else if active.as_ref().is_some_and(|range| index + 1 - range.end >= quiet_frames)
            && let Some(range) = active.take()
        {
            ranges.push(range);
        }
    }
    // A clip boundary can stand in for one quiet run. Require actual quiet on
    // the other side so a continuous signal is left in the WSOLA windows.
    if let Some(range) = active
        && (range.start >= quiet_frames || !ranges.is_empty())
    {
        ranges.push(range);
    }
    Ok(ranges)
}

fn background_window<'a>(
    input: &'a [f32],
    channels: usize,
    attacks: &'a [Vec<Attack<'a>>],
    source_start: usize,
    start: usize,
) -> impl FnMut(usize, usize) -> f32 + 'a {
    let start = source_start + start;
    let mut remaining = [&[][..]; MAX_AUDIO_CHANNELS as usize];
    for (cursor, track) in remaining.iter_mut().zip(attacks) {
        *cursor = &track[track.partition_point(|attack| attack.range.end <= start)..];
    }
    let frames = input.len() / channels;
    move |offset, channel| {
        let frame = start + offset;
        let pcm = |index: usize| safe_pcm(input[index * channels + channel]);
        let cursor = &mut remaining[channel];
        while cursor.first().is_some_and(|attack| attack.range.end <= frame) {
            *cursor = &cursor[1..];
        }
        let Some(attack) = cursor.first().filter(|attack| attack.range.start <= frame) else {
            return pcm(frame);
        };
        if let Some(cycle) = attack.cycle {
            return cycle.sample(frame, channels, channel);
        }
        let range = &attack.range;
        // Bridge the removed samples with neighboring PCM in this passage.
        let after = (range.end < frames).then(|| pcm(range.end));
        let before =
            if range.start > source_start { pcm(range.start - 1) } else { after.unwrap_or(0.0) };
        let after = after.unwrap_or(before);
        let weight = (frame + 1 - range.start) as f32 / (range.len() + 1) as f32;
        before + (after - before) * weight
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detected_attacks(
        input: &[f32],
        channels: usize,
        quiet_frames: usize,
        max_attack: usize,
    ) -> ChannelAttacks<'_> {
        let mut remaining = [MAX_FORWARD_SEARCH_WORK; MAX_AUDIO_CHANNELS as usize];
        detect_attacks(input, &mut remaining[..channels], quiet_frames, max_attack, &|| false)
            .unwrap()
    }

    fn process(input: &[f32], channels: usize, rate: u16) -> Vec<f32> {
        let frames = stretched_frame_count(input.len() / channels, rate).unwrap();
        stretch(input, channels, 8_000, rate, frames, &|| false).unwrap()
    }

    #[test]
    fn wsola_preserves_tone_pitch_and_stereo_phase_at_slow_and_fast_rates() {
        let input: Vec<_> = (0..8_000)
            .flat_map(|frame| {
                let tone = (std::f32::consts::TAU * frame as f32 / 20.0).sin() * 0.5;
                [tone, -tone]
            })
            .collect();
        for rate in [50, 200, 300] {
            let output = process(&input, 2, rate);
            assert_eq!(output.len() / 2, (800_000 + usize::from(rate) / 2) / usize::from(rate));
            assert!(output.as_chunks::<2>().0.iter().all(|pair| pair[0] == -pair[1]));
            let middle: Vec<_> =
                output.as_chunks::<2>().0.iter().skip(500).take(1_600).map(|p| p[0]).collect();
            let crossings =
                middle.windows(2).filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0).count();
            assert!(crossings.abs_diff(80) <= 3, "rate {rate}: {crossings} crossings");
        }
    }

    #[test]
    fn short_slice_attack_and_late_transients_survive_fast_stretching() {
        let mut pcm = vec![0.0; 800];
        pcm[640] = 0.9;
        let output = process(&pcm[640..800], 1, 200);
        assert_eq!(output.len(), 80);
        assert_eq!(output[0], 0.9);

        pcm.fill(0.0);
        pcm[517] = 0.8;
        pcm[799] = -0.7;
        let output = process(&pcm, 1, 300);
        assert_eq!(output.len(), 267);
        assert!(output[..120].iter().all(|&value| value == 0.0));
        assert!(output[160..190].iter().any(|&value| value >= 0.79));
        assert!(output[250..].iter().any(|&value| value <= -0.69));
        assert_eq!(process(&[1.0], 1, 300), [1.0]);
        assert_eq!(process(&[0.0; 8], 1, 50), [0.0; 16]);
    }

    #[test]
    fn slowing_an_isolated_attack_plays_it_once_at_the_scaled_onset() {
        for (onset, amplitude) in [(88, 0.9), (88, 0.004), (0, 0.004)] {
            let mut pcm = vec![0.0; 800];
            pcm[onset] = amplitude;
            let output = process(&pcm, 1, 50);
            let dest = onset * 2;
            assert_eq!(output.len(), 1_600);
            assert_eq!(output[dest], amplitude);
            assert!(output[..dest].iter().chain(&output[dest + 1..]).all(|&sample| sample == 0.0));
        }
    }

    #[test]
    fn slowing_pulses_in_silence_places_only_the_original_frames_at_the_scaled_onset() {
        for (onset, length, amplitude) in
            [(88, 1, 0.9), (88, 1, 0.004), (7, 2, 0.004), (7, 9, 0.004)]
        {
            let mut pcm = [0.0; 320];
            pcm[onset..onset + length].fill(amplitude);
            let mut expected = [0.0; 640];
            expected[onset * 2..onset * 2 + length].fill(amplitude);
            assert_eq!(
                process(&pcm, 1, 50),
                expected,
                "onset {onset}, length {length}, peak {amplitude}"
            );
        }
    }

    #[test]
    fn quiet_attacks_survive_in_a_clip_with_a_loud_attack() {
        let mut pcm = [0.0; 320];
        pcm[7..9].fill(0.000_03);
        pcm[88] = 0.9;
        let mut expected = [0.0; 640];
        expected[14..16].fill(0.000_03);
        expected[176] = 0.9;
        assert_eq!(process(&pcm, 1, 50), expected);
    }

    #[test]
    fn slowing_quiet_pulses_plays_each_once_regardless_of_block_alignment() {
        // Includes frames 7–8 and 7–15, plus onsets at every offset within
        // later milliseconds and pulses longer than the former 6 ms window.
        for onset in (0..8).chain(96..104) {
            for length in [1, 2, 9, 53, 177] {
                let mut pcm = [0.0; 320];
                pcm[onset..onset + length].fill(0.004);
                let output = process(&pcm, 1, 50);
                let mut expected = [0.0; 640];
                let output_length = if length < 160 { length } else { length * 2 };
                expected[onset * 2..onset * 2 + output_length].fill(0.004);
                assert_eq!(output, expected, "onset {onset}, length {length}");
            }
        }
    }

    #[test]
    fn slowing_an_isolated_decay_does_not_repeat_the_attack() {
        for tail in [0.0003, 0.0021] {
            let mut pcm = [0.0; 320];
            pcm[7..47].fill(0.004);
            pcm[47..167].fill(tail);
            let output = process(&pcm, 1, 50);
            assert_eq!(output.len(), 640);
            assert_eq!(output[..14], [0.0; 14]);
            assert_eq!(output[14..54], [0.004; 40]);
            assert_eq!(output[54..334], [tail; 280]);
            assert_eq!(output[334..], [0.0; 306]);
        }
    }

    #[test]
    fn slowing_a_sustained_sound_plays_its_embedded_attack_once_at_the_scaled_onset() {
        for padding in [0, 16] {
            for (onset, length) in [(7, 2), (8, 1), (88, 1), (93, 1)] {
                let mut pcm = vec![0.0; padding * 2 + 160];
                pcm[padding..padding + 160].fill(0.01);
                pcm[padding + onset..padding + onset + length].fill(0.9);
                let output = process(&pcm, 1, 50);
                let mut expected = vec![0.0; pcm.len() * 2];
                expected[padding * 2..padding * 2 + 320].fill(0.01);
                let dest = (padding + onset) * 2;
                expected[dest..dest + length].fill(0.9);
                assert_eq!(output, expected, "padding {padding}, onset {onset}, length {length}");
            }
        }
    }

    #[test]
    fn speeding_up_a_long_decay_keeps_the_sustain_and_tail() {
        let padding = 16;
        let mut pcm = vec![0.0; padding * 2 + 12_000];
        pcm[padding..padding + 8_000].fill(0.5);
        pcm[padding + 8_000..padding + 12_000].fill(0.1);
        let output = process(&pcm, 1, 200);
        let passage = &output[padding / 2..padding / 2 + 6_000];
        assert_eq!(output.len(), 6_000 + padding);
        assert_eq!(output[..padding / 2], [0.0; 8]);
        assert_eq!(output[padding / 2 + 6_000..], [0.0; 8]);
        assert!(passage[..3_500].iter().all(|&sample| sample == 0.5));
        assert!(passage[4_500..].iter().all(|&sample| sample == 0.1));

        let output = process(&pcm[padding..padding + 12_000], 1, 200);
        assert_eq!(output.len(), 6_000);
        assert!(output[..3_500].iter().all(|&sample| sample == 0.5));
        assert!(output[4_500..].iter().all(|&sample| sample == 0.1));
    }

    #[test]
    fn speeding_up_a_short_decay_leaves_output_for_its_tail() {
        let mut pcm = [0.0; 100];
        pcm[8..48].fill(0.5);
        pcm[48..88].fill(0.1);
        let output = process(&pcm, 1, 200);
        assert_eq!(output.len(), 50);
        assert_eq!(output[4..24], [0.5; 20]);
        assert_eq!(output[24..44], [0.1; 20]);
    }

    #[test]
    fn speeding_up_an_embedded_attack_preserves_its_following_decay() {
        let mut pcm = [0.01; 80];
        pcm[7..47].fill(0.9);
        pcm[47..].fill(0.1);
        let output = process(&pcm, 1, 200);
        assert_eq!(output.len(), 40);
        assert_eq!(output[3..23], [0.9; 20]);
        assert!(output[23..].iter().all(|&sample| sample <= 0.1));
        assert_eq!(output[32..], [0.1; 8]);
    }

    #[test]
    fn slowing_a_clip_that_starts_with_an_attack_does_not_repeat_it() {
        let mut pcm = [0.01; 80];
        pcm[..8].fill(0.9);
        let output = process(&pcm, 1, 50);
        assert_eq!(output.len(), 160);
        assert_eq!(output[..8], [0.9; 8]);
        assert!(output[8..].iter().all(|&sample| (sample - 0.01).abs() < 1e-6));
    }

    #[test]
    fn speeding_up_a_two_level_attack_preserves_its_late_peak() {
        let mut pcm = [0.0; 320];
        pcm[88..104].fill(0.4);
        pcm[104..120].fill(0.9);
        let output = process(&pcm, 1, 200);
        assert_eq!(output.len(), 160);
        assert_eq!(output[..44], [0.0; 44]);
        assert_eq!(output[44..52], [0.4; 8]);
        assert_eq!(output[52..60], [0.9; 8]);
        assert_eq!(output[60..], [0.0; 100]);
    }

    #[test]
    fn speeding_up_a_short_isolated_tone_preserves_its_period() {
        // Eight 1 kHz cycles at 8 kHz. The second case adds an impact whose
        // peak is close enough to the sustain to fall in the same attack range.
        for (attack, amplitude) in [(&[][..], 0.5), (&[0.9; 8][..], 0.8)] {
            let cycle = [
                amplitude, amplitude, amplitude, amplitude, -amplitude, -amplitude, -amplitude,
                -amplitude,
            ];
            let mut pcm = vec![0.0; 16];
            pcm.extend_from_slice(attack);
            pcm.extend(cycle.repeat(8));
            pcm.extend_from_slice(&[0.0; 16]);

            let output = process(&pcm, 1, 200);
            let tone_start = 8 + attack.len() / 2;
            assert_eq!(output.len(), pcm.len() / 2);
            assert_eq!(output[..8], [0.0; 8]);
            assert_eq!(output[8..tone_start], attack[..attack.len() / 2]);
            assert_eq!(output[tone_start..tone_start + 32], cycle.repeat(4));
            assert_eq!(output[tone_start + 32..], [0.0; 8]);
        }
    }

    fn assert_speedup_preserves_square_wave_period(amplitudes: [f32; 8], last_sample: Option<f32>) {
        let mut pcm = [0.0; 96];
        for (cycle, amplitude) in pcm[16..80].as_chunks_mut::<8>().0.iter_mut().zip(amplitudes) {
            cycle[..4].fill(amplitude);
            cycle[4..].fill(-amplitude);
        }
        if let Some(sample) = last_sample {
            pcm[79] = sample;
        }

        let output = process(&pcm, 1, 200);
        assert_eq!(output.len(), 48);
        assert_eq!(output[..8], [0.0; 8]);
        assert_eq!(output[40..], [0.0; 8]);
        // Four 1 kHz cycles over 32 output frames, with four frames per half-cycle.
        let tone = &output[8..40];
        for (frame, &sample) in tone.iter().enumerate() {
            let expected_sign = if frame % 8 < 4 { 1.0 } else { -1.0 };
            assert!(sample * expected_sign > 0.0, "frame {frame}: {tone:?}");
        }
    }

    #[test]
    fn speeding_up_a_short_square_wave_with_a_changed_last_frame_preserves_pitch() {
        assert_speedup_preserves_square_wave_period([0.5; 8], Some(-0.4));
    }

    #[test]
    fn speeding_up_a_short_square_wave_with_one_louder_cycle_preserves_pitch() {
        let mut amplitudes = [0.5; 8];
        amplitudes[4] = 0.7;
        assert_speedup_preserves_square_wave_period(amplitudes, None);
    }

    #[test]
    fn speeding_up_a_short_decaying_square_wave_preserves_pitch() {
        let amplitudes = std::array::from_fn(|cycle| 0.5 * 0.92_f32.powi(cycle as i32));
        assert_speedup_preserves_square_wave_period(amplitudes, None);
    }

    #[test]
    fn speeding_up_a_periodic_passage_keeps_an_embedded_impact_at_its_scaled_position() {
        let cycle = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        let mut pcm = [0.0; 96];
        for period in pcm[16..80].as_chunks_mut::<8>().0 {
            *period = cycle;
        }
        pcm[60..68].fill(0.9);

        let output = process(&pcm, 1, 200);
        let mut expected = [0.0; 48];
        for period in expected[8..40].as_chunks_mut::<8>().0 {
            *period = cycle;
        }
        expected[30..34].fill(0.9);
        assert_eq!(output[30..34], [0.9; 4]);
        assert_eq!(output, expected);
    }

    #[test]
    fn speeding_up_a_periodic_passage_keeps_a_two_level_impact() {
        let cycle = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        let mut pcm = [0.0; 96];
        for period in pcm[16..80].as_chunks_mut::<8>().0 {
            *period = cycle;
        }
        let mut expected_fast = process(&pcm, 1, 200);
        let mut expected_slow = process(&pcm, 1, 50);
        pcm[60] = 0.475;
        pcm[61..68].fill(0.9);
        expected_fast[30..34].fill(0.9);
        expected_slow[120..128].copy_from_slice(&pcm[60..68]);

        assert_eq!(process(&pcm, 1, 200), expected_fast);
        assert_eq!(process(&pcm, 1, 50), expected_slow);
    }

    #[test]
    fn speeding_up_a_periodic_impact_keeps_the_largest_deviation_in_each_bucket() {
        let cycle = [0.5, 0.5, 0.5, 0.5, -0.5, -0.5, -0.5, -0.5];
        let mut pcm = cycle.repeat(8);
        let mut expected = process(&pcm, 1, 200);
        pcm[32] = -0.4;
        pcm[35] = -0.4;
        expected[16..18].fill(-0.4);

        let attacks = detected_attacks(&pcm, 1, 8, 64);
        assert_eq!(attacks[0].len(), 1);
        assert_eq!(attacks[0][0].range, 32..36);
        assert!(attacks[0][0].cycle.is_some());
        assert_eq!(process(&pcm, 1, 200), expected);
    }

    fn assert_impact_over_200_hz_sine(noise_frames: usize) {
        let tone =
            |frame: usize| (std::f32::consts::TAU * (frame % 240) as f32 / 240.0).sin() * 0.4;
        let mut seed = 1_u32;
        let mut pcm: Vec<_> = (0..noise_frames)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.8
            })
            .collect();
        pcm.extend((0..2_880).map(tone));
        let hit = noise_frames + 1_500;
        pcm[hit] += 0.4;

        let attacks = detected_attacks(&pcm, 1, 48, 384);
        let attack =
            attacks[0].iter().find(|attack| attack.range.contains(&hit)).expect("embedded impact");
        assert_eq!(attack.range, hit..hit + 1);
        let cycle = attack.cycle.expect("periodic background");
        assert_eq!(cycle.cycle.len(), 240);
        assert_eq!(cycle.sample(hit, 1, 0), tone(1_500));
        let output = stretch(&pcm, 1, 48_000, 200, pcm.len() / 2, &|| false).unwrap();
        assert_eq!(output[hit / 2], pcm[hit]);
        assert_eq!(output.iter().filter(|&&value| value > 0.6).count(), 1);
    }

    #[test]
    fn a_200_hz_sine_keeps_an_embedded_impact() {
        assert_impact_over_200_hz_sine(0);
    }

    #[test]
    fn a_200_hz_sine_after_ten_ms_of_noise_keeps_an_embedded_impact() {
        assert_impact_over_200_hz_sine(480);
    }

    #[test]
    fn preceding_cycle_accepts_a_match_on_its_last_comparison() {
        let pcm = [0.5, -0.5, 0.5, -0.5, 0.5, -0.5, 0.5];
        for (budget, matches) in [(4, false), (5, true)] {
            let mut search = PrecedingCycleSearch { next_period: 2, max_period: 2, budget };
            let cycle = search.preceding_cycle(&pcm, 1, 6, 0, &|| false).unwrap();
            assert_eq!(cycle.map(|reference| reference.cycle), matches.then_some(&pcm[4..6]));
            assert_eq!(search.budget, 0);
        }
        let pcm = [0.5, 0.25, -0.5].repeat(4);
        let mut resumed = PrecedingCycleSearch { next_period: 3, max_period: 3, budget: 8 };
        assert_eq!(
            resumed.preceding_cycle(&pcm, 1, 9, 0, &|| false).unwrap().unwrap().cycle,
            &pcm[6..9]
        );
        assert_eq!(resumed.budget, 0);
    }

    #[test]
    fn preceding_cycle_resumes_long_lags_on_the_current_history() {
        for period in [37, 240, 2_400] {
            let mut seed = 3_u32;
            let cycle: Vec<_> = (0..period)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    seed as f32 / u32::MAX as f32 - 0.5
                })
                .collect();
            let pcm = cycle.repeat(4);
            let mut search = PrecedingCycleSearch { next_period: 2, max_period: period, budget: 0 };
            let reference = (3 * period..4 * period)
                .find_map(|frame| {
                    search.budget += 32;
                    search.preceding_cycle(&pcm, 1, frame, 0, &|| false).unwrap()
                })
                .expect("one period of input supplies enough work to resume the search");
            assert!(reference.end > 3 * period);
            assert_eq!(reference.cycle, &pcm[reference.end - period..reference.end]);
        }
    }

    #[test]
    fn a_two_level_impact_starts_with_a_deviation_at_the_background_level() {
        let cycle = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        let mut pcm = [0.0; 96];
        for period in pcm[16..80].as_chunks_mut::<8>().0 {
            *period = cycle;
        }
        let mut expected_fast = process(&pcm, 1, 200);
        let mut expected_slow = process(&pcm, 1, 50);
        for first_stage in [0.26, 0.25, 0.0] {
            pcm[60] = first_stage;
            pcm[61..68].fill(0.9);
            expected_fast[30..34].fill(0.9);
            expected_slow[120..128].copy_from_slice(&pcm[60..68]);

            assert_eq!(process(&pcm, 1, 200), expected_fast, "first stage {first_stage}");
            assert_eq!(process(&pcm, 1, 50), expected_slow, "first stage {first_stage}");
        }
    }

    #[test]
    fn a_two_level_impact_survives_when_its_first_sample_holds_the_preceding_value() {
        let cycle = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        let mut pcm = [0.0; 96];
        for period in pcm[16..80].as_chunks_mut::<8>().0 {
            *period = cycle;
        }
        let mut expected = process(&pcm, 1, 200);
        pcm[52] = pcm[51];
        pcm[53..60].fill(0.9);
        expected[26..30].fill(0.9);

        assert_eq!(process(&pcm, 1, 200), expected);
    }

    #[test]
    fn a_period_mismatch_below_the_impact_threshold_starts_a_candidate() {
        let cycle = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        let mut pcm = cycle.repeat(8);
        pcm[39] = -0.30;
        pcm[40..47].fill(0.9);

        let attacks = detected_attacks(&pcm, 1, 8, 64);
        assert_eq!(attacks[0].len(), 1);
        assert_eq!(attacks[0][0].range, 39..47);
        assert_eq!(process(&pcm, 1, 200)[19..23], [0.9; 4]);
    }

    #[test]
    fn a_full_millisecond_of_weak_deviation_stays_connected_to_the_impact() {
        let mut pcm: Vec<_> =
            (0..96).map(|frame| if frame % 16 < 8 { 0.25 } else { -0.25 }).collect();
        pcm[56..64].fill(-0.30);
        pcm[64..71].fill(0.9);

        let attacks = detected_attacks(&pcm, 1, 8, 64);
        assert_eq!(attacks[0].len(), 1);
        assert_eq!(attacks[0][0].range, 56..71);
        let output = process(&pcm, 1, 200);
        assert_eq!(output[28..32], [-0.30; 4]);
        assert_eq!(output[32..35], [0.9; 3]);
    }

    #[test]
    fn slowing_a_periodic_impact_writes_its_weak_first_stage_only_once() {
        let cycle = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        let mut pcm = cycle.repeat(8);
        let mut expected = process(&pcm, 1, 50);
        pcm[39] = -0.30;
        pcm[40..47].fill(0.9);
        expected[78..86].copy_from_slice(&pcm[39..47]);

        let output = process(&pcm, 1, 50);
        let weak_positions: Vec<_> = output
            .iter()
            .enumerate()
            .filter_map(|(frame, &sample)| (sample < -0.25).then_some(frame))
            .collect();
        assert_eq!(weak_positions, [78]);
        assert_eq!(output, expected);
    }

    #[test]
    fn an_aperiodic_stereo_channel_detects_its_own_attack_over_a_quiet_background() {
        let cycle = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        for background in [0.0, 0.001] {
            let mut pcm: Vec<_> =
                (0..64).map(|frame| [cycle[frame % cycle.len()], background]).collect();
            let mut expected = process(pcm.as_flattened(), 2, 200);
            for pair in &mut pcm[40..48] {
                pair[1] = 0.9;
            }
            for pair in &mut expected.as_chunks_mut::<2>().0[20..24] {
                pair[1] = 0.9;
            }

            assert_eq!(process(pcm.as_flattened(), 2, 200), expected, "background {background}");

            for pair in &mut pcm[44..52] {
                pair[0] = -0.9;
            }
            for pair in &mut expected.as_chunks_mut::<2>().0[22..26] {
                pair[0] = -0.9;
            }

            assert_eq!(process(pcm.as_flattened(), 2, 200), expected, "overlapping attacks");
        }
    }

    #[test]
    fn quiet_stereo_channel_does_not_invalidate_the_other_period_reference() {
        let cycle = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        let mut pcm: Vec<_> = (0..64).map(|frame| [cycle[frame % cycle.len()], 0.0]).collect();
        pcm[44][0] = 0.26;
        for pair in &mut pcm[45..52] {
            pair[0] = 0.9;
        }
        let output = process(pcm.as_flattened(), 2, 200);
        let expected_left: Vec<_> = output.as_chunks::<2>().0.iter().map(|pair| pair[0]).collect();
        assert_eq!(expected_left[22..26], [0.9; 4]);

        pcm[39][1] = 0.000_008;
        let output = process(pcm.as_flattened(), 2, 200);
        let left: Vec<_> = output.as_chunks::<2>().0.iter().map(|pair| pair[0]).collect();
        assert_eq!(left, expected_left);
    }

    #[test]
    fn audible_stereo_channels_keep_independent_periods_and_candidate_starts() {
        let left = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        let right = [0.1, 0.1, -0.1, -0.1];
        let mut pcm: Vec<_> =
            (0..64).map(|frame| [left[frame % left.len()], right[frame % right.len()]]).collect();
        pcm[39][1] = -0.13;
        pcm[44][0] = 0.26;
        for pair in &mut pcm[45..52] {
            pair[0] = 0.9;
        }

        let attacks = detected_attacks(pcm.as_flattened(), 2, 8, 64);
        assert_eq!(attacks[0].len(), 1);
        assert_eq!(attacks[0][0].range, 44..52);
        assert!(attacks[1].is_empty());
        let output = process(pcm.as_flattened(), 2, 200);
        assert!(output.as_chunks::<2>().0[22..26].iter().all(|pair| pair[0] == 0.9));
    }

    #[test]
    fn speeding_up_a_stereo_impact_preserves_the_other_channels_periodic_background() {
        let cycle = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        let mut pcm = [[0.0; 2]; 96];
        for (frame, pair) in pcm[16..80].iter_mut().enumerate() {
            *pair = [cycle[frame % cycle.len()]; 2];
        }
        let mut expected = process(pcm.as_flattened(), 2, 200);
        for pair in &mut pcm[56..72] {
            pair[0] = 0.9;
        }
        for pair in &mut expected.as_chunks_mut::<2>().0[28..36] {
            pair[0] = 0.9;
        }

        assert_eq!(process(pcm.as_flattened(), 2, 200), expected);
    }

    #[test]
    fn speeding_up_a_leading_stereo_impact_preserves_the_other_channels_tone() {
        let cycle = [0.25, 0.25, 0.25, 0.25, -0.25, -0.25, -0.25, -0.25];
        let mut pcm = [[0.0; 2]; 96];
        for (frame, pair) in pcm[16..80].iter_mut().enumerate() {
            *pair = [cycle[frame % cycle.len()]; 2];
        }
        let mut expected = process(pcm.as_flattened(), 2, 200);
        for pair in &mut pcm[16..32] {
            pair[0] = 0.9;
        }
        for pair in &mut expected.as_chunks_mut::<2>().0[8..16] {
            pair[0] = 0.9;
        }

        assert_eq!(process(pcm.as_flattened(), 2, 200), expected);
    }

    #[test]
    fn speeding_up_a_loud_leading_impact_preserves_the_quiet_channels_tone() {
        let cycle = [0.04, 0.04, 0.04, 0.04, -0.04, -0.04, -0.04, -0.04];
        let mut pcm = [[0.0; 2]; 64];
        for (frame, pair) in pcm.iter_mut().enumerate() {
            pair[1] = cycle[frame % cycle.len()];
        }
        for pair in &mut pcm[..16] {
            pair[0] = 0.9;
        }

        let output = process(pcm.as_flattened(), 2, 200);
        let expected: Vec<_> = (0..32)
            .map(|frame| [if frame < 8 { 0.9 } else { 0.0 }, cycle[frame % cycle.len()]])
            .collect();
        assert_eq!(output, expected.as_flattened());
    }

    #[test]
    fn speeding_up_a_leading_stereo_impact_keeps_the_recovered_half_cycle() {
        let mut pcm: Vec<_> = (0..64)
            .map(|frame| {
                let sign = if frame % 8 < 4 { 1.0 } else { -1.0 };
                let left = if frame < 16 { 0.65 } else { 0.95 };
                [sign * left, sign * 0.25]
            })
            .collect();
        let mut expected = process(pcm.as_flattened(), 2, 200);
        pcm[0][1] = 0.75;
        expected[1] = 0.75;

        let output = process(pcm.as_flattened(), 2, 200);
        let stereo = output.as_chunks::<2>().0;
        assert_eq!(
            stereo.first_chunk::<5>().unwrap().map(|pair| pair[1]),
            [0.75, 0.25, 0.25, 0.25, -0.25]
        );
        assert_eq!(output, expected);
    }

    #[test]
    fn speeding_up_stereo_onsets_with_different_attack_lengths_preserves_both() {
        let cycle = [0.5, 0.5, 0.5, 0.5, -0.5, -0.5, -0.5, -0.5];
        let mut pcm = [[0.0; 2]; 64];
        for (frame, pair) in pcm.iter_mut().enumerate() {
            *pair = [cycle[frame % cycle.len()]; 2];
        }
        for pair in &mut pcm[..16] {
            pair[0] = 0.9;
        }
        pcm[0][1] = 0.75;

        let output = process(pcm.as_flattened(), 2, 200);
        let stereo = output.as_chunks::<2>().0;
        let onset = stereo.first_chunk::<8>().unwrap();
        assert_eq!(onset.map(|pair| pair[0]), [0.9; 8]);
        assert_eq!(onset.map(|pair| pair[1]), [0.75, 0.5, 0.5, 0.5, -0.5, -0.5, -0.5, -0.5]);
        assert_eq!(stereo[8][0], 0.5);
    }

    #[test]
    fn speeding_up_a_square_wave_with_a_sustained_gain_step_preserves_pitch() {
        let amplitudes = [0.25, 0.25, 0.25, 0.25, 0.40, 0.40, 0.40, 0.40];
        assert_speedup_preserves_square_wave_period(amplitudes, None);

        let mut pcm = [0.0; 96];
        for (cycle, amplitude) in pcm[16..80].as_chunks_mut::<8>().0.iter_mut().zip(amplitudes) {
            cycle[..4].fill(amplitude);
            cycle[4..].fill(-amplitude);
        }
        let mut expected = process(&pcm, 1, 200);
        pcm[44..48].fill(0.9);
        expected[22..24].fill(0.9);
        assert_eq!(process(&pcm, 1, 200), expected);
    }

    #[test]
    fn speeding_up_a_gain_step_after_two_cycles_preserves_the_onset_pitch() {
        let amplitudes = [0.25, 0.25, 0.40, 0.40, 0.40, 0.40, 0.40, 0.40];
        assert_speedup_preserves_square_wave_period(amplitudes, None);
    }

    #[test]
    fn a_zero_crossing_before_a_gain_step_counts_toward_two_leading_cycles() {
        let cycle = [0.7, 1.0, 0.7, 0.0, -0.7, -1.0, -0.7, 0.0];
        let pcm: Vec<_> = (0..64)
            .map(|frame| cycle[frame % cycle.len()] * if frame < 16 { 0.25 } else { 0.40 })
            .collect();
        let mut expected = [0.0; 32];
        synthesize_wsola(&pcm, &mut expected, 1, 8_000, &[], 0, &|| false).unwrap();

        assert_eq!(process(&pcm, 1, 200), expected);
    }

    #[test]
    fn a_two_frame_zero_crossing_still_counts_toward_two_leading_cycles() {
        let cycle = [0.7, 1.0, 0.7, 0.0, -0.7, -1.0, 0.0, 0.0];
        let pcm: Vec<_> = (0..64)
            .map(|frame| cycle[frame % cycle.len()] * if frame < 16 { 0.25 } else { 0.40 })
            .collect();
        let mut expected = [0.0; 32];
        synthesize_wsola(&pcm, &mut expected, 1, 8_000, &[], 0, &|| false).unwrap();

        assert_eq!(process(&pcm, 1, 200), expected);
    }

    thread_local! {
        pub(super) static PERIOD_CANDIDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        pub(super) static FORWARD_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn pulses_below_the_noise_floor_do_not_trigger_envelope_period_searches() {
        let count_candidates = |pulses: usize| {
            let mut pcm = vec![0.0; pulses * 64];
            for (index, block) in pcm.as_chunks_mut::<64>().0.iter_mut().enumerate() {
                block[16] = if index.is_multiple_of(2) { 0.000_001 } else { 0.000_002 };
            }
            PERIOD_CANDIDATES.set(0);
            let _ = detected_attacks(&pcm, 1, 8, 64);
            PERIOD_CANDIDATES.get()
        };
        let short = count_candidates(64);
        let long = count_candidates(128);
        assert_eq!((short, long), (0, 0), "candidate periods: {short} -> {long}");
    }

    #[test]
    fn alternating_noise_below_the_floor_does_not_trigger_preceding_period_searches() {
        let count_candidates = |cycles| {
            let pcm = [0.000_008, -0.000_008].repeat(cycles);
            PERIOD_CANDIDATES.set(0);
            assert!(detected_attacks(&pcm, 1, 8, 64)[0].is_empty());
            PERIOD_CANDIDATES.get()
        };

        assert_eq!((count_candidates(128), count_candidates(256)), (0, 0));
    }

    #[test]
    fn period_search_work_scales_with_irregular_pulses_on_one_stereo_channel() {
        let count_work = |pulses, frames| {
            let mut pcm: Vec<_> =
                (0..frames).map(|frame| [if frame % 8 < 4 { 0.5 } else { -0.5 }, 0.0]).collect();
            let positions: Vec<_> =
                (0..pulses).map(|index| 19 + index * 747 / 8 + (index * index * 17) % 47).collect();
            for &frame in &positions {
                pcm[frame][1] = 0.9;
            }

            PERIOD_CANDIDATES.set(0);
            FORWARD_COMPARISONS.set(0);
            let attacks = detected_attacks(pcm.as_flattened(), 2, 8, 64);
            assert!(attacks[0].is_empty());
            assert_eq!(attacks[1].len(), pulses);
            for (attack, frame) in attacks[1].iter().zip(positions) {
                assert_eq!(attack.range, frame..frame + 1);
                assert!(attack.cycle.is_none());
            }
            (PERIOD_CANDIDATES.get(), FORWARD_COMPARISONS.get())
        };
        let (short_candidates, short_comparisons) = count_work(64, 5_995);
        let (long_candidates, long_comparisons) = count_work(128, 11_971);
        for (metric, short, long) in [
            ("candidate periods", short_candidates, long_candidates),
            ("forward frame comparisons", short_comparisons, long_comparisons),
        ] {
            eprintln!("{metric}: {short} -> {long}");
            assert!(short > 0 && long <= short * 2 + short / 8, "{metric}: {short} -> {long}");
        }
    }

    #[test]
    fn exhausted_forward_search_keeps_the_envelope_on_that_channel() {
        let pcm: Vec<_> = (0..128)
            .map(|frame| {
                let tone = if frame < 32 {
                    0.0
                } else if frame % 8 < 4 {
                    0.5
                } else {
                    -0.5
                };
                [tone, tone]
            })
            .collect();
        let mut remaining = [12, MAX_FORWARD_SEARCH_WORK];
        for _ in 0..2 {
            let before = remaining;
            let attacks =
                detect_attacks(pcm.as_flattened(), &mut remaining, 8, 64, &|| false).unwrap();
            assert_eq!(attacks[0].len(), 1);
            assert_eq!(attacks[0][0].range, 32..96);
            assert!(attacks[0][0].cycle.is_none());
            assert!(attacks[1].is_empty());
            assert_eq!(remaining[0], 0);
            assert!(remaining[1] < before[1]);
        }
    }

    #[test]
    fn a_long_silent_tail_preserves_the_period_search_budget_for_a_short_stereo_tone() {
        let cycle = [0.5, 0.5, 0.5, 0.5, -0.5, -0.5, -0.5, -0.5];
        for tail in [64, 2_048] {
            let mut pcm: Vec<_> =
                (0..96 + tail).map(|frame| [cycle[frame % cycle.len()], 0.0]).collect();
            for (frame, pair) in pcm[32..96].iter_mut().enumerate() {
                pair[1] = cycle[frame % cycle.len()];
            }

            let quiet_frames = 8;
            let mut remaining = MAX_FORWARD_SEARCH_WORK;
            let periodic = search_periods(
                pcm.len(),
                32..96,
                &mut remaining,
                PERIOD_MATCH_TOLERANCE,
                |a, b, tolerance| period_samples_differ(pcm[a][1], pcm[b][1], 0.5, tolerance),
                &|| false,
            )
            .unwrap();
            assert_eq!(periodic, Some((32, 8)), "silent tail of {tail} frames");

            let attacks = detected_attacks(pcm.as_flattened(), 2, quiet_frames, 64);
            assert!(
                attacks[1].iter().all(|attack| attack.range.start >= 96),
                "silent tail of {tail} frames classified part of the tone as an attack"
            );
        }
    }

    #[test]
    fn a_flat_tail_does_not_hide_a_short_stereo_tones_period() {
        use std::cell::Cell;

        let mut cycle = [0.5; 16]; // 500 Hz at 8 kHz
        cycle[8..].fill(-0.5);
        for tail_sample in [0.0, 0.01] {
            let [_, medium, long] = [8, 64, 2_048].map(|tail| {
                let mut pcm: Vec<_> =
                    (0..96 + tail).map(|frame| [cycle[frame % cycle.len()], 0.0]).collect();
                for (frame, pair) in pcm[32..96].iter_mut().enumerate() {
                    pair[1] = cycle[frame % cycle.len()];
                }
                for pair in &mut pcm[96..] {
                    pair[1] = tail_sample;
                }

                let quiet_frames = 8;
                let comparisons = Cell::new(0);
                let mut remaining = MAX_FORWARD_SEARCH_WORK;
                let periodic = search_periods(
                    pcm.len(),
                    32..96,
                    &mut remaining,
                    PERIOD_MATCH_TOLERANCE,
                    |a, b, tolerance| {
                        comparisons.set(comparisons.get() + 1);
                        period_samples_differ(pcm[a][1], pcm[b][1], 0.5, tolerance)
                    },
                    &|| false,
                )
                .unwrap();
                assert_eq!(periodic, Some((32, 16)), "tail of {tail} frames at {tail_sample}");
                let attacks = detected_attacks(pcm.as_flattened(), 2, quiet_frames, 64);
                assert!(
                    attacks[1].iter().all(|attack| attack.range.start >= 96),
                    "tail of {tail} frames at {tail_sample} classified the tone as an attack"
                );
                comparisons.get()
            });
            assert_eq!(long, medium, "tail at {tail_sample}");
        }
    }

    #[test]
    fn a_flat_tail_after_a_pulse_is_scanned_in_linear_work() {
        for frames in [8_000, 80_000] {
            let mut pcm = vec![0.0; frames];
            pcm[..8].fill(0.9);
            FORWARD_COMPARISONS.set(0);
            assert_eq!(
                find_periodic_start(&pcm, &mut [MAX_FORWARD_SEARCH_WORK; 1], 0..64, &|| false)
                    .unwrap(),
                None
            );
            let comparisons = FORWARD_COMPARISONS.get();
            assert!(comparisons < 3 * frames, "{frames} frames: {comparisons} comparisons");
        }
    }

    #[test]
    fn a_silent_tail_starting_one_frame_after_the_attack_limit_preserves_the_period() {
        let mut cycle = [-0.5; 16]; // 500 Hz at 8 kHz
        cycle[3..5].fill(0.5);
        let start = 8;
        let quiet_frames = 8;
        let max_attack = 64;
        let attack_limit = start + max_attack;
        let tone_end = attack_limit + 1;
        for tail in [8, 64, 2_048] {
            let mut pcm: Vec<_> = (0..tone_end + tail)
                .map(|frame| [if frame % 8 < 4 { 0.5 } else { -0.5 }, 0.0])
                .collect();
            for (frame, pair) in pcm[start..tone_end].iter_mut().enumerate() {
                pair[1] = cycle[frame % cycle.len()];
            }

            let mut remaining = MAX_FORWARD_SEARCH_WORK;
            let periodic = search_periods(
                pcm.len(),
                start..attack_limit,
                &mut remaining,
                PERIOD_MATCH_TOLERANCE,
                |a, b, tolerance| period_samples_differ(pcm[a][1], pcm[b][1], 0.5, tolerance),
                &|| false,
            )
            .unwrap();
            assert_eq!(periodic, Some((start, cycle.len())), "silent tail of {tail} frames");

            let attacks = detected_attacks(pcm.as_flattened(), 2, quiet_frames, max_attack);
            assert!(
                attacks[1].iter().all(|attack| attack.range.start >= tone_end),
                "silent tail of {tail} frames classified part of the tone as an attack"
            );
        }
    }

    fn stereo_tone_with_tail(
        period: usize,
        sustain: usize,
        pulse: usize,
        tail: usize,
    ) -> Vec<[f32; 2]> {
        let start = 8;
        let mut pcm: Vec<_> = (0..start + sustain + tail)
            .map(|frame| [if frame % 8 < 4 { 0.5 } else { -0.5 }, 0.0])
            .collect();
        for (frame, pair) in pcm[start..start + sustain].iter_mut().enumerate() {
            pair[1] = if (pulse..pulse + 2).contains(&(frame % period)) { 0.5 } else { -0.5 };
        }
        pcm
    }

    #[test]
    fn short_stereo_tones_keep_their_period_across_attack_limits_and_silent_tails() {
        // At 8 kHz the envelope can protect at most 64 frames as an attack.
        let start = 8;
        for period in [8, 16] {
            for sustain in [64, 65, 80, 84, 85, 96] {
                for tail in [8, 64, 2_048] {
                    for pulse in [period - 2, 3] {
                        let pcm = stereo_tone_with_tail(period, sustain, pulse, tail);
                        let case = format!(
                            "period {period}, sustain {sustain}, pulse {pulse}, silent tail {tail}"
                        );
                        let mut remaining = MAX_FORWARD_SEARCH_WORK;
                        let periodic = search_periods(
                            pcm.len(),
                            start..start + 64,
                            &mut remaining,
                            PERIOD_MATCH_TOLERANCE,
                            |a, b, tolerance| {
                                period_samples_differ(pcm[a][1], pcm[b][1], 0.5, tolerance)
                            },
                            &|| false,
                        )
                        .unwrap();
                        assert_eq!(periodic, Some((start, period)), "{case}");

                        let attacks = detected_attacks(pcm.as_flattened(), 2, 8, 64);
                        assert!(
                            attacks[1].iter().all(|attack| attack.range.start >= start + sustain),
                            "{case} classified part of the tone as an attack"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn speeding_up_a_short_stereo_tone_preserves_its_pulse_spacing() {
        let pcm = stereo_tone_with_tail(16, 85, 3, 2_048);
        let output = process(pcm.as_flattened(), 2, 200);
        let stereo = output.as_chunks::<2>().0;
        // The first 64 input frames of the tone used to be written back as an attack.
        let rising: Vec<_> = (4..36)
            .filter(|&frame| stereo[frame - 1][1] <= 0.0 && stereo[frame][1] > 0.0)
            .collect();
        assert_eq!(rising.len(), 2, "rising edges: {rising:?}");
        assert_eq!(rising[1] - rising[0], 16);
    }

    #[test]
    fn finding_a_period_after_an_impact_scales_with_the_passage_length() {
        use std::cell::Cell;

        let mut cycle = [0.8_f32; 48]; // 1 kHz at 48 kHz
        cycle[24..].fill(-0.8);
        let count_comparisons = |seconds: usize| {
            let mut pcm = vec![0.9; 8];
            pcm.extend(cycle.repeat(seconds * 1_000));
            let comparisons = Cell::new(0);
            let mut remaining = MAX_FORWARD_SEARCH_WORK;
            let repeat = search_periods(
                pcm.len(),
                0..384,
                &mut remaining,
                0.9 * PERIOD_MATCH_TOLERANCE,
                |a, b, threshold| {
                    comparisons.set(comparisons.get() + 1);
                    (pcm[a] - pcm[b]).abs() > threshold
                },
                &|| false,
            )
            .unwrap();
            assert_eq!(repeat, Some((8, 48)));
            assert!(
                comparisons.get() < 8 * pcm.len(),
                "{seconds}s: {} frame comparisons",
                comparisons.get(),
            );
            comparisons.get()
        };
        let one_second = count_comparisons(1);
        let ten_seconds = count_comparisons(10);
        eprintln!("forward frame comparisons: {one_second} -> {ten_seconds}");
        assert!(ten_seconds <= 10 * one_second, "{one_second} -> {ten_seconds} comparisons");
    }

    #[test]
    fn finding_a_long_period_near_the_search_limit_after_an_impact() {
        let mut cycle = [0.8; 4_800]; // 10 Hz at 48 kHz
        cycle[2_400..].fill(-0.8);
        let mut pcm = vec![0.9; 8];
        pcm.extend(cycle.repeat(PERIOD_MATCH_CYCLES));

        assert_eq!(
            find_periodic_start(&pcm, &mut [MAX_FORWARD_SEARCH_WORK; 1], 0..384, &|| false)
                .unwrap(),
            Some((8, cycle.len()))
        );
    }

    #[test]
    fn speeding_up_a_low_tone_after_an_impact_preserves_the_first_half_cycle() {
        let mut cycle = [0.8; 32];
        cycle[16..].fill(-0.8);
        for padding in [0, 16] {
            let mut pcm = vec![0.0; 136 + 2 * padding];
            pcm[padding..padding + 8].fill(0.9);
            for period in pcm[padding + 8..padding + 136].as_chunks_mut::<32>().0 {
                *period = cycle;
            }

            let output = process(&pcm, 1, 200);
            let impact_start = padding / 2;
            let tone_start = impact_start + 4;
            assert_eq!(output.len(), 68 + padding);
            assert_eq!(output[impact_start..tone_start], [0.9; 4], "padding {padding}");
            assert_eq!(output[tone_start..tone_start + 32], cycle, "padding {padding}");
            assert!(
                output[..impact_start].iter().chain(&output[tone_start + 64..]).all(|&x| x == 0.0)
            );
        }
    }

    #[test]
    fn speeding_up_a_tone_with_a_period_longer_than_the_attack_window_preserves_pitch() {
        let mut cycle = [0.8; 80]; // 100 Hz at 8 kHz
        cycle[40..].fill(-0.8);
        let mut pcm = [0.0; 360];
        pcm[16..24].fill(0.9);
        for period in pcm[24..344].as_chunks_mut::<80>().0 {
            *period = cycle;
        }

        let output = process(&pcm, 1, 200);
        assert_eq!(output.len(), 180);
        assert_eq!(output[..8], [0.0; 8]);
        assert_eq!(output[8..12], [0.9; 4]);
        assert_eq!(output[12..92], cycle);
        assert_eq!(output[172..], [0.0; 8]);
    }

    #[test]
    fn short_dips_merge_and_quiet_gaps_separate_isolated_ranges() {
        let mut pcm = [0.000_008; 160];
        pcm[7..27].fill(0.004);
        pcm[13..16].fill(0.0);
        pcm[57..61].fill(-0.004);
        assert_eq!(detect_isolated_ranges(&pcm, 1, 8, &|| false).unwrap(), [7..27, 57..61]);
    }

    #[test]
    fn slowing_an_isolated_sustained_tone_stretches_it_at_the_original_pitch() {
        let mut pcm = [0.0; 1_000];
        for (frame, sample) in pcm[100..900].iter_mut().enumerate() {
            *sample = (std::f32::consts::TAU * (frame as f32 + 0.5) / 20.0).sin() * 0.5;
        }
        let output = process(&pcm, 1, 50);
        assert!(output[..200].iter().chain(&output[1800..]).all(|&sample| sample == 0.0));
        let crossings =
            output[400..1600].windows(2).filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0).count();
        assert!(crossings.abs_diff(60) <= 2, "{crossings} crossings");
    }

    #[test]
    fn silence_and_low_level_noise_stay_in_the_wsola_windows() {
        let silence = [0.0; 800];
        assert!(detect_isolated_ranges(&silence, 1, 8, &|| false).unwrap().is_empty());
        assert_eq!(process(&silence, 1, 50), vec![0.0; 1_600]);

        let mut pcm = vec![0.0; 800];
        for (index, sample) in pcm.iter_mut().enumerate().skip(24) {
            *sample = if index % 2 == 0 { 0.000_008 } else { -0.000_004 };
        }
        assert!(detect_isolated_ranges(&pcm, 1, 8, &|| false).unwrap().is_empty());
        let output = process(&pcm, 1, 50);
        assert_eq!(&output[..96], &pcm[..96]);

        for level in [0.003, 0.5] {
            let sustained = [level; 80];
            assert!(detect_isolated_ranges(&sustained, 1, 8, &|| false).unwrap().is_empty());
            assert_eq!(process(&sustained, 1, 50), vec![level; 160]);
        }
        let tone: Vec<_> = (0..800)
            .map(|frame| (std::f32::consts::TAU * frame as f32 / 20.0).sin() * 0.5)
            .collect();
        for input in [&silence[..], &pcm, &[0.003; 80], &[0.5; 80], &tone] {
            assert!(detected_attacks(input, 1, 8, 64)[0].is_empty());
            let mut expected = vec![0.0; input.len() * 2];
            synthesize_wsola(input, &mut expected, 1, 8_000, &[], 0, &|| false).unwrap();
            assert_eq!(process(input, 1, 50), expected);
        }
    }

    #[test]
    fn preparing_speed_again_uses_replaced_and_new_samples() {
        use crate::engine::AudioEngine;
        use crate::queue::{AudioScheduler, ScheduledSound};
        use bmz_core::freq::FreqAudioMode::Speed;

        let mut chart = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("replace.bms"),
            b"#TITLE Replace\n#BPM 120\n#WAV01 a.wav\n#00111:01\n",
            bmz_chart::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        let mut engine = AudioEngine::new(8_000);
        let sample =
            |value| DecodedSample { channels: 1, sample_rate: 8_000, frames: vec![value; 80] };
        let original_id = chart.sounds[0].id;
        let new_id = SoundId(original_id.0 + 1);
        engine.insert_sample(original_id, sample(0.125));
        engine.prepare_chart_audio(&chart, Speed, 200, || false).unwrap();
        let previous = engine.samples.stretch_pcm_release().unwrap();

        engine.insert_sample(original_id, sample(0.25));
        engine.insert_shared_sample_region(new_id, Arc::new(sample(0.5)), 0, 80);
        chart.sounds.push(bmz_chart::model::SoundAssetRef {
            id: new_id,
            path: "second.wav".into(),
            slice: None,
        });
        assert!(previous.is_released());
        engine.prepare_chart_audio(&chart, Speed, 200, || false).unwrap();

        engine.schedule(ScheduledSound::one_shot(0, original_id, 1.0, 0.0));
        engine.schedule(ScheduledSound::one_shot(40, new_id, 1.0, 0.0));
        let mut output = [0.0; 162];
        engine.render_stereo(0, &mut output);
        assert_eq!(engine.chart_audio_settings(), (Speed, 200));
        for id in [original_id, new_id] {
            assert_eq!(engine.samples.playback_region(id, None).unwrap().frame_count(), 40);
        }
        assert_eq!(output[..2], [0.25; 2]);
        assert_eq!(output[80..82], [0.5; 2]);
        assert_eq!(output[160..], [0.0; 2]);
    }

    #[test]
    fn cancellation_and_output_budget_fail_before_installing_pcm() {
        assert!(StretchReservation::new(MAX_STRETCH_BYTES + 1, 0).is_err());
        assert!(StretchReservation::new(1, MAX_CHART_SAMPLE_BYTES).is_err());
        assert!(stretched_frame_count(usize::MAX, 25).is_err());
        assert!(stretch(&[0.0; 256], 1, 8_000, 50, 512, &|| true).is_err());
    }

    #[test]
    fn fully_reused_speed_pcm_still_counts_against_the_combined_budget() {
        const MIB: usize = 1 << 20;
        let budget = AtomicUsize::new(128 * MIB);
        let raw_bytes_at_limit = MAX_CHART_SAMPLE_BYTES - 128 * MIB;
        assert!(StretchReservation::reserve_bytes(&budget, 0, raw_bytes_at_limit).is_ok());
        // Adding a raw sample for an unused ID raises the bank to 3,000 MiB
        // without changing the prepared slices or requiring new SPEED PCM.
        assert!(StretchReservation::reserve_bytes(&budget, 0, 3_000 * MIB).is_err());
        assert_eq!(budget.load(Ordering::Acquire), 128 * MIB);
        assert!(
            StretchReservation::reserve_bytes(&AtomicUsize::new(0), 0, MAX_CHART_SAMPLE_BYTES + 1)
                .is_err()
        );
    }

    #[test]
    fn speed_skips_an_unused_bank_sample_that_would_exceed_the_duration_limit() {
        use crate::engine::AudioEngine;
        use bmz_core::freq::FreqAudioMode::Speed;

        let chart = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("unused.bmson"),
            br#"{"version":"1.0.0","info":{"title":"Unused","artist":"Test","genre":"Test",
                "level":1,"init_bpm":120,"resolution":240,"mode_hint":"beat-7k"},
                "sound_channels":[{"name":"a.wav","notes":[
                    {"x":0,"y":0,"l":0,"c":false},{"x":1,"y":480,"l":0,"c":true}
                ]}]}"#,
            bmz_chart::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        let id = chart.sounds[0].id;
        let unused = SoundId(100);
        let mut engine = AudioEngine::new(1_000);
        let sample = |frames| DecodedSample { channels: 1, sample_rate: 1_000, frames };
        engine.insert_sample(id, sample(vec![0.25; 2_000]));
        engine.insert_sample(unused, sample(vec![0.5; 11 * 60 * 1_000]));

        engine.prepare_chart_audio(&chart, Speed, 50, || false).unwrap();
        let prepared = engine.samples.stretched.as_ref().unwrap();
        assert!(!prepared.regions.contains_key(&unused));
        assert_eq!(engine.samples.playback_region(id, None).unwrap().frame_count(), 2_000);
        let fallback = engine.samples.playback_region(unused, None).unwrap();
        assert!(fallback.shares_source_with(engine.samples.get(unused).unwrap()));
        assert_eq!(fallback.frame_count(), 11 * 60 * 1_000);

        // The same mode and rate may be reused for a chart with fewer IDs.
        let mut other_chart = chart.clone();
        other_chart.sounds.push(bmz_chart::model::SoundAssetRef {
            id: unused,
            path: "other.wav".into(),
            slice: None,
        });
        engine.insert_sample(unused, sample(vec![0.5; 100]));
        engine.prepare_chart_audio(&other_chart, Speed, 50, || false).unwrap();
        assert_eq!(engine.samples.playback_region(unused, None).unwrap().frame_count(), 200);
        engine.prepare_chart_audio(&chart, Speed, 50, || false).unwrap();
        assert_eq!(engine.samples.playback_region(unused, None).unwrap().frame_count(), 100);
    }

    #[test]
    fn removing_a_speed_variant_reuses_the_remaining_pcm_and_its_budget() {
        use bmz_core::freq::FreqAudioMode::{Frequency, Speed};

        let mut chart = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("shrink.bms"),
            b"#TITLE Shrink\n#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n#00111:0102\n",
            bmz_chart::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        let kept = chart.sounds[0].id;
        let removed = chart.sounds[1].id;
        let mut engine = crate::engine::AudioEngine::new(8_000);
        for (id, frames) in [(kept, 640), (removed, 80)] {
            engine.insert_sample(
                id,
                DecodedSample { channels: 2, sample_rate: 8_000, frames: vec![0.25; frames * 2] },
            );
        }
        engine.prepare_chart_audio(&chart, Speed, 50, || false).unwrap();
        let retained = engine.samples.playback_region(kept, None).unwrap().into_owned();
        let old = engine.samples.stretch_pcm_release().unwrap();
        let pending_bytes =
            || old.0.iter().map(|bytes| bytes.load(Ordering::Acquire)).sum::<usize>();
        assert_eq!(pending_bytes(), (640 + 80) * 2 * 2 * size_of::<f32>());

        chart.sounds.retain(|sound| sound.id != removed);
        engine.prepare_chart_audio(&chart, Speed, 50, || false).unwrap();
        assert!(engine.samples.playback_region(kept, None).unwrap().shares_source_with(&retained));
        let fallback = engine.samples.playback_region(removed, None).unwrap();
        assert!(fallback.shares_source_with(engine.samples.get(removed).unwrap()));
        assert_eq!(fallback.frame_count(), 80);
        assert_eq!(pending_bytes(), 640 * 2 * 2 * size_of::<f32>());

        let current = engine.samples.stretch_pcm_release().unwrap();
        engine.prepare_chart_audio(&chart, Frequency, 100, || false).unwrap();
        assert!(!current.is_released());
        drop(retained);
        assert!(current.is_released());
        assert!(old.is_released());
    }

    #[test]
    fn replacing_a_sample_releases_only_the_unreferenced_prepared_pcm() {
        use bmz_core::freq::FreqAudioMode::Speed;

        let chart = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("budget.bms"),
            b"#TITLE Budget\n#BPM 120\n#WAV01 a.wav\n#WAV02 b.wav\n#WAV03 a.wav\n#00111:010203\n",
            bmz_chart::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        let sample = |frames| DecodedSample { channels: 1, sample_rate: 8_000, frames };
        let mut engine = crate::engine::AudioEngine::new(8_000);
        let [a, b, alias] = [SoundId(0), SoundId(1), SoundId(2)];
        let shared = Arc::new(sample(vec![0.125; 640]));
        engine.insert_shared_sample_region(a, shared.clone(), 0, 640);
        engine.insert_shared_sample_region(alias, shared, 0, 640);
        engine.insert_sample(b, sample(vec![0.5; 80]));
        engine.prepare_chart_audio(&chart, Speed, 200, || false).unwrap();
        let old = engine.samples.stretch_pcm_release().unwrap();
        let pending_bytes =
            || old.0.iter().map(|bytes| bytes.load(Ordering::Acquire)).sum::<usize>();
        let a_bytes = 320 * size_of::<f32>();
        let b_bytes = 40 * size_of::<f32>();
        assert_eq!(pending_bytes(), a_bytes + b_bytes);

        let retained = engine.samples.playback_region(a, None).unwrap().into_owned();
        assert!(retained.shares_source_with(&engine.samples.playback_region(alias, None).unwrap()));
        engine.insert_sample(a, sample(vec![0.25; 640]));
        assert_eq!(pending_bytes(), a_bytes + b_bytes, "alias still retains the PCM");

        engine.insert_sample(alias, sample(vec![0.25; 640]));
        assert_eq!(pending_bytes(), a_bytes + b_bytes, "the cloned region retains the PCM");
        drop(retained);
        assert_eq!(pending_bytes(), b_bytes, "only B's PCM is still reserved");
        assert_eq!(engine.samples.playback_region(b, None).unwrap().frame_count(), 40);
        engine.prepare_chart_audio(&chart, Speed, 200, || false).unwrap();
        assert_eq!(pending_bytes(), b_bytes, "B's existing PCM is reused");
        let replaced = engine.samples.playback_region(a, None).unwrap();
        assert_eq!(replaced.frame_count(), 320);
        assert_eq!(replaced.sample_stereo(0), (0.25, 0.25));
    }

    #[test]
    fn prepared_bmson_slices_share_pcm_and_seek_uses_processed_coordinates() {
        let mut chart = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("slice.bmson"),
            br#"{ "version": "1.0.0", "info": { "title": "Slice", "artist": "Test",
                "genre":"Test", "level":1, "init_bpm":120, "resolution":240, "mode_hint":"beat-7k" },
                "sound_channels": [{"name":"a.wav","notes":[{"x":1,"y":0,"l":0,"c":false}]}] }"#,
            bmz_chart::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        // The two chart IDs alias the same bounds of a single decoded file.
        chart
            .sounds
            .push(bmz_chart::model::SoundAssetRef { id: SoundId(1), ..chart.sounds[0].clone() });
        let mut pcm = vec![0.0; 800];
        pcm[640] = 0.9;
        let raw = Arc::new(DecodedSample { channels: 1, sample_rate: 8_000, frames: pcm });
        let mut engine = crate::engine::AudioEngine::new(8_000);
        for id in [SoundId(0), SoundId(1)] {
            engine.insert_shared_sample_region(id, raw.clone(), 640, 800);
        }
        use bmz_core::freq::FreqAudioMode::{Frequency, Speed, Unprocessed};
        engine.prepare_chart_audio(&chart, Speed, 200, || false).unwrap();
        let a = engine.samples.playback_region(SoundId(0), None).unwrap();
        let b = engine.samples.playback_region(SoundId(1), None).unwrap();
        assert!(a.shares_source_with(&b));
        assert_eq!(a.frame_count(), 80);
        assert_eq!(a.sample_stereo(0), (0.9, 0.9));
        let sound = crate::queue::ScheduledSound::one_shot(0, SoundId(0), 1.0, 0.0);
        assert_eq!(engine.samples.seek_offset(sound, 10_000, Speed, 200), Some(40));
        assert_eq!(engine.samples.seek_offset(sound, 20_000, Speed, 200), None);
        assert!(engine.prepare_chart_audio(&chart, Speed, 300, || true).is_err());
        assert_eq!(engine.chart_audio_settings(), (Speed, 200));
        assert_eq!(engine.samples.get(SoundId(0)).unwrap().frame_count(), 160);
        engine.set_output_sample_rate(48_000);
        engine.set_output_sample_rate(u32::MAX);
        assert_eq!(engine.output_sample_rate(), 48_000);
        assert_eq!(engine.samples.playback_region(SoundId(0), None).unwrap().sample_rate(), 8_000);

        engine.prepare_chart_audio(&chart, Unprocessed, 200, || false).unwrap();
        assert_eq!(engine.samples.seek_offset(sound, 30_000, Unprocessed, 200), Some(120));
        assert_eq!(engine.samples.seek_offset(sound, 40_000, Unprocessed, 200), None);
        assert_eq!(engine.samples.seek_offset(sound, 30_000, Frequency, 200), None);
        for mode in [Frequency, Speed, Unprocessed] {
            engine.prepare_chart_audio(&chart, mode, 100, || true).unwrap();
            assert!(engine.samples.stretched.is_none());
            assert_eq!(
                engine.samples.playback_region(SoundId(0), None).unwrap().sample_stereo(0),
                (0.9, 0.9)
            );
            assert_eq!(engine.mixer.playback_rate, 1.0);
        }
    }

    #[test]
    fn preparing_conditional_bmson_after_regular_play_validates_and_adds_slices() {
        use bmz_chart::import::{BmsRandomSource, import_chart_bytes_with_random_source};
        use bmz_core::freq::FreqAudioMode::Speed;

        let chart = import_chart_bytes_with_random_source(
            std::path::Path::new("conditional.bmson"),
            br#"{
                "version":"1.0.0",
                "info":{"title":"Branches","artist":"Test","genre":"Test","level":1,
                    "mode_hint":"beat-7k","init_bpm":120,"resolution":240},
                "sound_channels":[{"name":"a.wav","notes":[
                    {"x":0,"y":0,"l":0,"c":false},{"x":1,"y":480,"l":0,"c":true}
                ]}],
                "conditional_blocks":[
                    {"y":120,"branches":[{"when":"AUTO==1","bpm_events":[{"y":120,"bpm":240}]},{"default":true}]},
                    {"y":240,"branches":[{"when":"AUTO==1","stop_events":[{"y":240,"duration":120}]},{"default":true}]}
                ]
            }"#,
            BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        let program = chart.metadata.conditional.as_ref().unwrap();
        assert!(program.visit_sound_variants(3, |_| unreachable!()).is_err());
        let mut engine = crate::engine::AudioEngine::new(8_000);
        let raw =
            Arc::new(DecodedSample { channels: 1, sample_rate: 8_000, frames: vec![0.25; 16_000] });
        for asset in &chart.sounds {
            engine.insert_shared_sample_region(asset.id, raw.clone(), 0, raw.frame_count());
        }
        let mut regular = chart.clone();
        regular.metadata.conditional = None;
        engine.prepare_chart_audio(&regular, Speed, 200, || false).unwrap();
        let regular_pcm = engine.samples.stretch_pcm_release().unwrap();

        let mut over_limit = chart.clone();
        let program_copy = Arc::make_mut(over_limit.metadata.conditional.as_mut().unwrap());
        program_copy.blocks.resize(9, program.blocks[0].clone());
        let error = engine.prepare_chart_audio(&over_limit, Speed, 200, || false).unwrap_err();
        assert!(error.to_string().contains("256 CONDITIONAL combinations"));
        assert!(!regular_pcm.is_released());
        assert_eq!(engine.chart_audio_settings(), (Speed, 200));

        engine.prepare_chart_audio(&chart, Speed, 200, || false).unwrap();
        assert!(!regular_pcm.is_released(), "an identical source range is reused across charts");
        let mut starts = HashSet::new();
        for choices in [[None, None], [Some(0), None], [None, Some(0)], [Some(0), Some(0)]] {
            let variant = program.materialize(&choices).unwrap();
            for asset in &variant.sounds {
                let region = engine.samples.playback_region(asset.id, asset.slice).unwrap();
                assert_eq!(region.sample_stereo(0), (0.25, 0.25));
                if let Some(slice) = asset.slice {
                    starts.insert(slice.start_us);
                    let (start, end) = crate::sample::source_slice_frames(slice, 8_000);
                    let input = end.min(raw.frame_count()) - start;
                    assert_eq!(region.frame_count(), input.div_ceil(2));
                }
            }
        }
        assert!(starts.len() >= 4, "{starts:?}");
        let pcm = engine.samples.stretch_pcm_release().unwrap();
        engine.prepare_chart_audio(&chart, Speed, 200, || false).unwrap();
        assert!(!pcm.is_released());
    }

    #[test]
    fn temporary_rate_retimes_the_queue_and_scales_the_prepared_sample_step() {
        use crate::clock::PlaybackRateChange;
        use crate::queue::{AudioScheduler, ScheduledSound};
        use bmz_core::freq::FreqAudioMode::{Frequency, Speed, Unprocessed};

        let chart = bmz_chart::import::import_chart_bytes_with_random_source(
            std::path::Path::new("rate.bms"),
            b"#TITLE Test\n#BPM 120\n#WAV01 a.wav\n#00111:01\n",
            bmz_chart::import::BmsRandomSource::Seed(None),
            false,
        )
        .unwrap()
        .chart;
        for (mode, base_step, sample_len) in
            [(Frequency, 2.0, 80), (Speed, 1.0, 40), (Unprocessed, 1.0, 80)]
        {
            let mut engine = crate::engine::AudioEngine::new(8_000);
            let id = SoundId(0);
            engine.insert_sample(
                id,
                DecodedSample { channels: 1, sample_rate: 8_000, frames: vec![0.5; 80] },
            );
            engine.prepare_chart_audio(&chart, mode, 200, || false).unwrap();
            assert_eq!(engine.mixer.playback_rate, base_step);
            assert_eq!(engine.samples.playback_region(id, None).unwrap().frame_count(), sample_len);
            let prepared = engine.samples.stretch_pcm_release();
            engine.schedule(ScheduledSound::one_shot(90, id, 1.0, 0.0));
            engine.apply_playback_rate_change(PlaybackRateChange {
                changed_at: None,
                anchor_output_frame: 0,
                old_rate_percent: 200,
                new_rate_percent: 300,
            });
            assert_eq!(engine.mixer.playback_rate, base_step * 1.5);
            let mut out = [0.0; 192];
            engine.render_stereo(0, &mut out);
            assert!(out[..120].iter().all(|&value| value == 0.0));
            assert_eq!(out[120], 0.5);
            engine.apply_playback_rate_change(PlaybackRateChange {
                changed_at: None,
                anchor_output_frame: 96,
                old_rate_percent: 300,
                new_rate_percent: 200,
            });
            assert_eq!(engine.mixer.playback_rate, base_step);
            if let Some(prepared) = prepared {
                assert!(!prepared.is_released());
            }
        }
    }
}
