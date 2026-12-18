use super::*;
use crate::screens::play_snapshot::{
    BgaFrameCatalog, PlayRenderSnapshotCache, bga_texture_id, display_bga_frame,
    display_video_bga_frame,
};
use bmz_chart::model::{BgaAssetId, BgaAssetKind, BgaEventKind, PlayableChart};
use bmz_gameplay::session::GameSession;
use bmz_render::{plan::TextureId, snapshot::RenderSnapshot};
use bmz_video::{DecodedFrame, DecodedPixelFormat, VideoBgaDecoder};
use std::{collections::HashMap, sync::Arc};

pub struct Media {
    pub catalog: BgaFrameCatalog,
    videos: HashMap<BgaAssetId, PathBuf>,
    bga_event_starts: BgaEventStarts,
    active_bga: [Option<(BgaAssetId, i64, VideoBgaDecoder)>; 4],
    /// Decoders of videos no channel shows now, kept open for their next start.
    idle_bga: Vec<(BgaAssetId, VideoBgaDecoder)>,
    output_texture_base: u32,
    pub(super) stagefile_size: Option<bmz_render::skin::SkinImageSize>,
    pub(super) backbmp: bool,
    skin_videos: SkinVideos,
    animated_bga: crate::animated_bga::AnimatedBgaState,
    /// Chart images restart on each scene. Play has separate STAGEFILE clocks.
    meta_animations: Vec<MetaAnimation>,
    /// Animated STAGEFILE with live play's Loading / READY waits.
    presentation: crate::play_presentation::PresentationPlayback,
    ready_us: i64,
}

struct MetaAnimation {
    texture: TextureId,
    image: std::sync::Arc<bmz_render::assets::AnimatedImage>,
    uploaded: Option<usize>,
}

struct SkinVideo {
    options: bmz_video::ClockedVideoOptions,
    texture: TextureId,
    path: PathBuf,
    period: i64,
    ops: Vec<Vec<i32>>,
    origin: Option<i64>,
    cycle: i64,
    next_loop_prefetched: bool,
    decoder: Option<VideoBgaDecoder>,
}

pub(super) struct SkinVideos {
    entries: Vec<SkinVideo>,
    options: Vec<i32>,
}

impl SkinVideos {
    pub(super) fn load(decoded: &crate::skin_loader::DecodedSkin) -> Result<Self> {
        let mut entries = Vec::new();
        for source in decoded.sources.iter().filter(|s| s.is_video) {
            let (active, ops) =
                crate::app::offline_skin_video_gating(&decoded.document, &source.source_id);
            if !active {
                continue;
            }
            entries.push(SkinVideo {
                options: crate::skin_loader::document_video_options(
                    &decoded.document,
                    &source.source_id,
                ),
                texture: TextureId(source.texture.0),
                path: source.path.clone(),
                period: bmz_video::video_duration_us(&source.path)?,
                ops,
                origin: None,
                cycle: 0,
                next_loop_prefetched: false,
                decoder: None,
            });
        }
        Ok(Self { entries, options: decoded.document.enabled_options() })
    }

    pub(super) fn update(
        &mut self,
        renderer: &mut Renderer,
        scene_us: i64,
        mut state: impl FnMut(&Renderer) -> Option<bmz_render::skin::SkinDrawState>,
    ) -> Result<()> {
        let mut gated_state = None;
        for source in &mut self.entries {
            if !source.ops.is_empty()
                && gated_state.get_or_insert_with(|| state(renderer)).as_ref().is_some_and(
                    |state| {
                        !source
                            .ops
                            .iter()
                            .any(|ops| bmz_render::skin::test_skin_ops(ops, &self.options, state))
                    },
                )
            {
                if !source.options.play_once {
                    source.decoder = None;
                    source.origin = None;
                    source.next_loop_prefetched = false;
                }
                continue;
            }
            let origin = *source.origin.get_or_insert(scene_us);
            let elapsed = scene_us - origin;
            let cycle = if source.options.play_once { 0 } else { elapsed / source.period };
            if cycle == source.cycle && source.next_loop_prefetched {
                continue;
            }
            let prefetched = source.next_loop_prefetched && cycle == source.cycle + 1;
            match &mut source.decoder {
                Some(decoder) if source.cycle != cycle && !prefetched => decoder.restart(),
                Some(_) => {}
                None if source.options.bottom_alpha => {
                    source.decoder = Some(VideoBgaDecoder::open(&source.path)?)
                }
                None => source.decoder = Some(VideoBgaDecoder::open_for_export(&source.path)?),
            }
            source.cycle = cycle;
            let decoder = source.decoder.as_mut().expect("opened");
            let (frame, changed) =
                decoder.frame_at_blocking_with_change(elapsed - cycle * source.period)?;
            if let (Some(frame), true) = (frame, changed) {
                if source.options.bottom_alpha {
                    let mut packed = frame.clone();
                    bmz_video::apply_bottom_alpha(packed.width, packed.height, &mut packed.pixels);
                    upload_video(renderer, source.texture, &packed)?;
                } else {
                    upload_video(renderer, source.texture, frame)?;
                }
            }
            source.next_loop_prefetched = !source.options.play_once && decoder.is_finished();
            if source.next_loop_prefetched {
                // The last picture is already on the GPU. Rewind the same worker
                // while that picture is still visible so its bounded queue can fill.
                decoder.restart();
            }
        }
        Ok(())
    }
}

impl Media {
    /// Applies the animated STAGEFILE waits and fixes its offline origins.
    pub fn presentation_timing(
        &mut self,
        timing: simulation::SceneTiming,
    ) -> simulation::SceneTiming {
        let timing = timing.with_presentation(
            self.presentation.images.loading_us(),
            self.presentation.images.ready_us(),
        );
        self.ready_us = timing.ready_us;
        self.presentation.set_offline_origins(timing.ready_us);
        timing
    }

    pub fn load(
        chart: &Arc<PlayableChart>,
        chart_path: &Path,
        decoded: &crate::skin_loader::DecodedSkin,
        renderer: &mut Renderer,
    ) -> Result<Self> {
        let max_texture = chart
            .bga_assets
            .iter()
            .map(|asset| bga_texture_id(asset.id))
            .chain(decoded.sources.iter().map(|source| source.texture.0))
            .max()
            .unwrap_or(50_000);
        let mut media = Self {
            catalog: HashMap::new(),
            videos: HashMap::new(),
            bga_event_starts: BgaEventStarts::new(chart),
            skin_videos: SkinVideos::load(decoded)?,
            active_bga: std::array::from_fn(|_| None),
            idle_bga: Vec::new(),
            output_texture_base: max_texture.checked_add(16).context("texture ID overflow")?,
            stagefile_size: None,
            backbmp: false,
            animated_bga: Default::default(),
            meta_animations: Vec::new(),
            presentation: Default::default(),
            ready_us: 0,
        };
        let mut animation_budget = crate::animated_bga::AnimatedBgaBudget::default();
        let folder = chart_path.parent().context("chart has no parent folder")?.to_string_lossy();
        for (id, relative) in [
            (bmz_render::plan::SELECT_STAGE_TEXTURE, &chart.metadata.stage_file),
            (bmz_render::plan::PLAY_BACKBMP_TEXTURE, &chart.metadata.backbmp_file),
            (bmz_render::plan::SELECT_BANNER_TEXTURE, &chart.metadata.banner_file),
        ] {
            if let Some(path) = crate::chart_asset::resolve_chart_asset_path(&folder, relative)
                && let Ok(decoded) = bmz_render::assets::load_chart_image(
                    &path,
                    &bmz_render::assets::AnimatedImageLimits::CHART,
                )
            {
                let image = decoded.first_frame();
                renderer.upsert_image_asset(id, image)?;
                if let Some(animation) = decoded.animation() {
                    if id == bmz_render::plan::SELECT_STAGE_TEXTURE {
                        media.presentation = crate::play_presentation::PresentationPlayback::new(
                            crate::play_presentation::PresentationImages::from_stagefile(Some(
                                animation.clone(),
                            )),
                        );
                    }
                    media.meta_animations.push(MetaAnimation {
                        texture: id,
                        image: animation.clone(),
                        uploaded: Some(0),
                    });
                }
                if id == bmz_render::plan::SELECT_STAGE_TEXTURE {
                    media.stagefile_size = Some(bmz_render::skin::SkinImageSize {
                        width: image.width as f32,
                        height: image.height as f32,
                    });
                }
                if id == bmz_render::plan::PLAY_BACKBMP_TEXTURE {
                    media.backbmp = true;
                }
            }
        }
        // Resolve GPU failures before calculating the offline start deadline.
        media.presentation.draw(renderer, 0, false);
        media.presentation.draw(renderer, 0, true);
        media.presentation.reset();
        for asset in &chart.bga_assets {
            match asset.kind {
                BgaAssetKind::Video => {
                    media.videos.insert(asset.id, asset.path.clone());
                    media.catalog.insert(asset.id, display_video_bga_frame(asset.id, 1, 1));
                }
                _ => match animation_budget.load_unpadded(&asset.path) {
                    Ok(decoded) => {
                        let image = decoded.first_frame();
                        renderer.upsert_image_asset(TextureId(bga_texture_id(asset.id)), image)?;
                        media.catalog.insert(
                            asset.id,
                            display_bga_frame(asset.id, image.width, image.height),
                        );
                        if let Some(animation) = decoded.animation() {
                            media.animated_bga.insert_uploaded_first(asset.id, animation.clone());
                        }
                    }
                    Err(error) => {
                        tracing::warn!(path = %asset.path.display(), %error, "BGA image unavailable")
                    }
                },
            }
        }
        Ok(media)
    }

    pub(super) fn update_art(
        &mut self,
        renderer: &mut Renderer,
        scene_us: i64,
        play: bool,
    ) -> Result<()> {
        let meta_elapsed_us = u64::try_from(scene_us).unwrap_or(0);
        for meta in &mut self.meta_animations {
            let index = if play && meta.texture == bmz_render::plan::SELECT_STAGE_TEXTURE {
                0
            } else {
                meta.image.frame_index(meta_elapsed_us)
            };
            if meta.uploaded != Some(index) {
                let frame = meta.image.frame(index);
                renderer.upsert_rgba_texture_ref(
                    meta.texture,
                    frame.width,
                    frame.height,
                    &frame.pixels,
                )?;
                meta.uploaded = Some(index);
            }
        }
        Ok(())
    }

    pub fn update(
        &mut self,
        session: &GameSession,
        cache: &PlayRenderSnapshotCache,
        snapshot: &mut RenderSnapshot,
        renderer: &mut Renderer,
        chart_us: i64,
        scene_us: i64,
    ) -> Result<()> {
        snapshot.stagefile_background = self.stagefile_size.is_some();
        snapshot.stagefile_image_size = self.stagefile_size;
        snapshot.backbmp_background = self.backbmp;
        self.skin_videos.update(renderer, scene_us, |r| {
            r.play_skin_document().map(|doc| crate::app::offline_skin_video_state(snapshot, doc))
        })?;
        snapshot.stagefile_override =
            self.presentation.draw(renderer, scene_us, scene_us >= self.ready_us);
        self.update_art(renderer, scene_us, true)?;
        let chart = &session.chart;
        let judgements = &snapshot.recent_judgements;
        if !Arc::ptr_eq(chart, &self.bga_event_starts.chart) {
            self.bga_event_starts = BgaEventStarts::new(chart);
        }
        for (channel, (kind, selected)) in [
            (BgaEventKind::Base, &mut snapshot.bga_base),
            (BgaEventKind::Layer, &mut snapshot.bga_layer),
            (BgaEventKind::Layer2, &mut snapshot.bga_layer2),
            (BgaEventKind::Poor, &mut snapshot.bga_poor),
        ]
        .into_iter()
        .enumerate()
        {
            let Some(display) = selected.as_mut() else {
                self.release_bga(channel);
                continue;
            };
            let Some(id) =
                self.videos.keys().copied().find(|id| bga_texture_id(*id) == display.texture_id)
            else {
                self.release_bga(channel);
                continue;
            };
            let Some(start) = self.bga_event_starts.start(judgements, kind, id, chart_us) else {
                continue;
            };
            match &mut self.active_bga[channel] {
                Some((active_id, active_start, decoder)) if *active_id == id => {
                    if *active_start != start {
                        decoder.restart();
                        *active_start = start;
                    }
                }
                _ => {
                    self.release_bga(channel);
                    let decoder = match self.idle_bga.iter().position(|(idle, _)| *idle == id) {
                        // Released decoders were rewound and have decoded their first frames.
                        Some(index) => self.idle_bga.remove(index).1,
                        None => VideoBgaDecoder::open_for_export(&self.videos[&id])?,
                    };
                    self.active_bga[channel] = Some((id, start, decoder));
                }
            }
            let decoder = &mut self.active_bga[channel].as_mut().expect("opened").2;
            display.texture_id = self.output_texture_base + channel as u32;
            let (frame, changed) = decoder.frame_at_blocking_with_change(chart_us - start)?;
            if let Some(frame) = frame {
                if changed {
                    upload_video(renderer, TextureId(display.texture_id), frame)?;
                }
                display.width = frame.width as f32;
                display.height = frame.height as f32;
            }
        }
        let mut upload_error = None;
        let mut released = Vec::new();
        update_chart_animations(
            &mut self.animated_bga,
            session,
            cache,
            snapshot,
            |texture_id, frame| match renderer.upsert_rgba_texture_ref(
                TextureId(texture_id),
                frame.width,
                frame.height,
                &frame.pixels,
            ) {
                Ok(()) => true,
                Err(error) => {
                    upload_error.get_or_insert(error);
                    false
                }
            },
            |texture_id| released.push(texture_id),
        );
        for texture_id in released {
            renderer.remove_image_texture(TextureId(texture_id));
        }
        upload_error.map_or(Ok(()), Err)
    }
}

fn update_chart_animations(
    animations: &mut crate::animated_bga::AnimatedBgaState,
    session: &GameSession,
    cache: &PlayRenderSnapshotCache,
    snapshot: &mut RenderSnapshot,
    upload: impl FnMut(u32, &bmz_render::assets::RgbaImageAsset) -> bool,
    release: impl FnMut(u32),
) {
    let channels = if snapshot.bga_enabled && !animations.catalog.is_empty() {
        // #SWBGA changes the drawn asset without restarting the timeline's animation.
        crate::animated_bga::prioritized(crate::video_bga::timeline_bga_channels(
            &session.recent_judgements,
            session.poor_bga_duration_us,
            snapshot.time,
            cache,
        ))
    } else {
        Vec::new()
    };
    let separate = animations.update(&channels, snapshot.time, upload, release);
    crate::animated_bga::apply_channel_textures(snapshot, &separate);
}

impl Media {
    /// Keeps the channel's decoder for a later start of the same video, such as the next POOR.
    /// Restarting now lets it open and decode the first frames while the video is hidden.
    fn release_bga(&mut self, channel: usize) {
        // Each idle decoder holds a few decoded frames, about 40 MB at 1920x1080.
        const IDLE_DECODERS: usize = 2;
        let Some((id, _, mut decoder)) = self.active_bga[channel].take() else { return };
        decoder.restart();
        self.idle_bga.retain(|(idle, _)| *idle != id);
        if self.idle_bga.len() == IDLE_DECODERS {
            self.idle_bga.remove(0);
        }
        self.idle_bga.push((id, decoder));
    }
}

fn upload_video(renderer: &mut Renderer, texture: TextureId, frame: &DecodedFrame) -> Result<()> {
    match frame.format {
        DecodedPixelFormat::Rgba => {
            renderer.upsert_rgba_texture_ref(texture, frame.width, frame.height, &frame.pixels)
        }
        DecodedPixelFormat::Yuv420 => {
            renderer.upsert_yuv420_texture(texture, frame.width, frame.height, &frame.pixels)
        }
    }
}

struct BgaEventStarts {
    chart: Arc<PlayableChart>,
    channels: [HashMap<BgaAssetId, Vec<i64>>; 3],
}

impl BgaEventStarts {
    fn channel(kind: BgaEventKind) -> Option<usize> {
        match kind {
            BgaEventKind::Base => Some(0),
            BgaEventKind::Layer => Some(1),
            BgaEventKind::Layer2 => Some(2),
            BgaEventKind::Poor => None,
        }
    }

    fn new(chart: &Arc<PlayableChart>) -> Self {
        let mut channels = std::array::from_fn(|_| HashMap::<_, Vec<_>>::new());
        // The normalizer puts these events in chart-time order.
        for event in &chart.bga_events {
            if let (Some(channel), Some(id)) = (Self::channel(event.kind), event.asset) {
                channels[channel].entry(id).or_default().push(event.time.0);
            }
        }
        Self { chart: Arc::clone(chart), channels }
    }

    /// POOR starts from the latest matching judgement instead of a chart event.
    fn start(
        &self,
        judgements: &[bmz_render::snapshot::DisplayJudgement],
        kind: BgaEventKind,
        id: BgaAssetId,
        chart_us: i64,
    ) -> Option<i64> {
        if let Some(channel) = Self::channel(kind) {
            let times = self.channels[channel].get(&id)?;
            return times[..times.partition_point(|&at| at <= chart_us)].last().copied();
        }
        judgements
            .iter()
            .rev()
            .find(|j| matches!(j.judge, bmz_core::judge::Judge::Bad | bmz_core::judge::Judge::Poor))
            .map(|j| j.time.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bmz_chart::{
        import::{BmsRandomSource, import_chart_bytes_with_random_source},
        model::BgaEvent,
    };
    use bmz_core::time::ChartTick;

    #[test]
    fn keybound_layer_keeps_last_written_animation_frame() {
        use bmz_render::assets::{AnimatedImage, RgbaImageAsset};
        let asset = BgaAssetId(1);
        let texture = bga_texture_id(asset);
        let other = BgaAssetId(2);
        let mut chart = chart_with_events(0);
        Arc::make_mut(&mut chart).bga_events = [(0, asset), (200_000, other), (500_000, asset)]
            .map(|(time, asset)| BgaEvent {
                kind: BgaEventKind::Layer,
                tick: ChartTick(time as u64),
                time: TimeUs(time),
                asset: Some(asset),
            })
            .to_vec();
        let cache = PlayRenderSnapshotCache::from_chart(&chart);
        let session = crate::screens::play_session::build_game_session(
            chart,
            &crate::config::profile_config::ProfileConfig::new_default("default", "Default", 1),
            Default::default(),
        );
        let frames = [10, 20]
            .map(|value| {
                (
                    RgbaImageAsset { width: 1, height: 1, pixels: vec![value; 4] },
                    std::time::Duration::from_millis(100),
                )
            })
            .to_vec();
        let mut animations = crate::animated_bga::AnimatedBgaState::default();
        animations
            .insert_uploaded_first(asset, Arc::new(AnimatedImage::new(frames, None).unwrap()));
        let mut pixel = 10;
        for (now, selected, expected_pixel) in [
            (150_000, asset, 20),
            (200_000, other, 20),
            (250_000, asset, 20), // #SWBGA shows A after the usual Layer changed to B.
            (400_000, other, 20),
            (500_000, asset, 10),
        ] {
            let mut snapshot = RenderSnapshot {
                time: TimeUs(now),
                bga_enabled: true,
                bga_layer: Some(display_bga_frame(selected, 1, 1)),
                ..Default::default()
            };
            update_chart_animations(
                &mut animations,
                &session,
                &cache,
                &mut snapshot,
                |id, frame| {
                    assert_eq!(id, texture);
                    pixel = frame.pixels[0];
                    true
                },
                |_| {},
            );
            assert_eq!(snapshot.bga_layer.unwrap().texture_id, bga_texture_id(selected));
            assert_eq!(pixel, expected_pixel);
        }
    }

    fn chart_with_events(count: u32) -> Arc<PlayableChart> {
        let mut chart = import_chart_bytes_with_random_source(
            Path::new("test.bms"),
            b"#BPM 120\n#00011:01\n",
            BmsRandomSource::Seed(Some(1)),
            false,
        )
        .unwrap()
        .chart;
        let channels = [BgaEventKind::Base, BgaEventKind::Layer, BgaEventKind::Layer2];
        chart.bga_events = (0..count)
            .map(|i| BgaEvent {
                tick: ChartTick(u64::from(i / 3)),
                time: TimeUs(i64::from(i / 3) * 33_333),
                asset: (i % 31 != 0).then_some(BgaAssetId(i / 3 % 13)),
                kind: channels[i as usize % channels.len()],
            })
            .collect();
        Arc::new(chart)
    }

    fn linear_start(
        chart: &PlayableChart,
        kind: BgaEventKind,
        asset: BgaAssetId,
        at: i64,
    ) -> Option<i64> {
        chart
            .bga_events
            .iter()
            .rev()
            .find(|event| event.kind == kind && event.asset == Some(asset) && event.time.0 <= at)
            .map(|event| event.time.0)
    }

    #[test]
    fn bga_index_matches_reverse_search_at_event_boundaries() {
        let chart = chart_with_events(81);
        let index = BgaEventStarts::new(&chart);
        for at in [-1, 0, 33_332, 33_333, 500_000, 866_658, i64::MAX] {
            for kind in [BgaEventKind::Base, BgaEventKind::Layer, BgaEventKind::Layer2] {
                for asset in (0..=13).map(BgaAssetId) {
                    assert_eq!(
                        index.start(&[], kind, asset, at),
                        linear_start(&chart, kind, asset, at)
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "release CPU benchmark; run alone with --ignored --nocapture"]
    fn profile_bga_event_index() {
        use std::{hint::black_box, time::Instant};
        for size in [72, 6_000] {
            let chart = chart_with_events(size);
            let index = BgaEventStarts::new(&chart);
            let queries = (0..7_200)
                .flat_map(|frame| {
                    let group = frame * (size / 3) / 7_200;
                    [BgaEventKind::Base, BgaEventKind::Layer, BgaEventKind::Layer2]
                        .map(|kind| (kind, BgaAssetId(group % 13), i64::from(group) * 33_333))
                })
                .collect::<Vec<_>>();
            let mut times = [Vec::new(), Vec::new()];
            for attempt in 0..10 {
                let variant = attempt % 2;
                let start = Instant::now();
                let values = queries
                    .iter()
                    .map(|&(kind, asset, at)| {
                        if variant == 0 {
                            linear_start(black_box(&chart), kind, asset, at)
                        } else {
                            index.start(&[], kind, asset, at)
                        }
                    })
                    .collect::<Vec<_>>();
                times[variant].push(start.elapsed().as_micros());
                for (&(kind, asset, at), result) in queries.iter().zip(values) {
                    assert_eq!(result, linear_start(&chart, kind, asset, at));
                }
            }
            for results in &mut times {
                results.sort_unstable();
            }
            eprintln!("BGA events={size}: linear={} indexed={} us", times[0][2], times[1][2]);
        }
    }
}
