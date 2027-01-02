//! Deterministic, device-independent single-song video generation.
#[cfg(windows)]
use crate::cli::{VideoCodec, VideoEncoder};
use crate::{cli::VideoExportOptions, paths::AppPaths};
use anyhow::{Context, Result, ensure};
use bmz_core::time::TimeUs;
use bmz_render::{
    renderer::{Renderer, SurfaceSize},
    scene::AppSceneSnapshot,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

mod encoder;
pub(crate) use encoder::ExportPublication;
#[cfg(windows)]
pub(crate) mod job;
mod media;
mod prepare;
pub(crate) use prepare::{activate_autoplay_input, registered_slot_selection};
pub(crate) mod queued;
mod scenes;
mod simulation;
mod timing;
#[cfg(windows)]
mod worker;
#[doc(hidden)]
pub use queued::queued_worker_entry;

// Windows gives the executable's main thread 1 MiB. In debug builds, parsing
// the snapshot and preparing Play on top of async main can exceed that stack.
fn run_worker(work: impl FnOnce() -> Result<()> + Send) -> Result<()> {
    #[cfg(all(windows, debug_assertions))]
    {
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("video-export-worker".into())
                .stack_size(4 * 1024 * 1024)
                .spawn_scoped(scope, work)?
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    }
    #[cfg(not(all(windows, debug_assertions)))]
    work()
}
#[cfg(windows)]
#[doc(hidden)]
pub use worker::direct_worker_entry;
#[cfg(test)]
mod tests;

fn initialize_worker_logging(paths: &AppPaths) -> Result<crate::logging::LoggingRuntime> {
    let logging =
        crate::logging::load_startup_logging_config(&paths.config_toml).unwrap_or_default();
    let rust_log = std::env::var("RUST_LOG").ok();
    crate::logging::initialize_logging(paths, logging, rust_log.as_deref())
}

fn random_id() -> Result<uuid::Uuid> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| anyhow::anyhow!("random source failed: {error}"))?;
    Ok(uuid::Uuid::from_bytes(bytes))
}

pub fn run(options: VideoExportOptions, paths: &AppPaths, profile_id: Option<&str>) -> Result<()> {
    // Software exports can run entirely in the CLI process, without a child worker.
    run_worker(|| run_with_snapshot(options, paths, profile_id, None, None))
}

fn run_with_snapshot(
    mut options: VideoExportOptions,
    paths: &AppPaths,
    profile_id: Option<&str>,
    profile: Option<queued::QueuedExportProfile>,
    staged_output: Option<&Path>,
) -> Result<()> {
    let inputs = prepare_export(&mut options, paths, profile_id, profile)?;
    let output = staged_output.unwrap_or(&options.output);
    #[cfg(windows)]
    if options.codec != VideoCodec::Av1
        && options.ffmpeg_video_args.is_empty()
        && matches!(options.encoder, VideoEncoder::Auto | VideoEncoder::Nvenc)
        && std::env::var_os("BMZ_VIDEO_EXPORT_DISABLE_DX12_NVENC").as_deref()
            != Some(std::ffi::OsStr::new("1"))
    {
        let direct = inputs
            .direct_inputs()
            .map_err(|error| {
                anyhow::Error::new(encoder::DirectFailure(format!(
                    "could not send export settings: {error:#}"
                )))
            })
            .and_then(|snapshot| worker::run_direct(&options, output, paths, snapshot));
        match direct {
            Ok(()) => return Ok(()),
            Err(error) if error.is::<encoder::DirectFailure>() => report_direct_fallback(&error),
            Err(error) => return Err(error),
        }
    }
    // The caller has performed only CPU preparation. It can create a D3D12
    // device and start FFmpeg after Windows releases the worker's resources.
    run_attempt(&options, output, paths, inputs, false)
}

fn prepare_export(
    options: &mut VideoExportOptions,
    paths: &AppPaths,
    profile_id: Option<&str>,
    profile: Option<queued::QueuedExportProfile>,
) -> Result<prepare::ExportInputs> {
    crate::stdio::stderr_line(format_args!("Preparing offline video export..."));
    let started = Instant::now();
    let inputs = prepare::load_inputs_with_profile(options, paths, profile_id, profile)?;
    crate::stdio::stderr_line(format_args!(
        "Export preparation: {:.3}s",
        started.elapsed().as_secs_f64()
    ));
    let chart = &inputs.prepared_chart.chart.metadata;
    options.output = crate::cli::resolve_video_output(
        &options.output,
        &inputs.table_level,
        &chart.title,
        &chart.subtitle,
    )?;
    Ok(inputs)
}

#[cfg(test)]
pub(crate) fn queued_difficulty_tables_for_test(
    options: &mut VideoExportOptions,
    paths: &AppPaths,
    profile_id: Option<&str>,
    profile: queued::QueuedExportProfile,
) -> Result<bmz_render::snapshot::DifficultyTableMemberships> {
    Ok(prepare_export(options, paths, profile_id, Some(profile))?.start()?.difficulty_tables)
}

#[cfg(all(test, windows))]
fn run_in_process_for_test(
    mut options: VideoExportOptions,
    paths: &AppPaths,
    profile_id: Option<&str>,
    direct: bool,
) -> Result<()> {
    let inputs = prepare_export(&mut options, paths, profile_id, None)?;
    run_attempt(&options, &options.output, paths, inputs, direct)
}

#[cfg(windows)]
fn report_direct_fallback(error: &anyhow::Error) {
    crate::stdio::stderr_line(format_args!(
        "DX12 NVENC unavailable, using CPU readback: {error:#}"
    ));
}

pub(crate) fn ensure_output_available(
    output: &Path,
    metadata: bool,
    overwrite: bool,
) -> Result<()> {
    ensure!(
        overwrite
            || (!output.exists() && (!metadata || !output.with_extension("export.json").exists())),
        "output already exists; use --overwrite"
    );
    Ok(())
}

fn run_attempt(
    options: &VideoExportOptions,
    output: &Path,
    paths: &AppPaths,
    inputs: prepare::ExportInputs,
    allow_direct: bool,
) -> Result<()> {
    ensure_output_available(output, options.metadata, options.overwrite)?;
    let mut phases = timing::ExportTiming::default();
    let setup_started = Instant::now();
    let probe = encoder::EncoderProbe::start(options, output, allow_direct)?;
    let renderer_error = |error: anyhow::Error| {
        if allow_direct { encoder::DirectFailure(format!("{error:#}")).into() } else { error }
    };
    let mut renderer = Renderer::default();
    // The direct NVENC worker can only consume a DX12 target. The parent
    // retries with normal backend selection and readback on DirectFailure.
    #[cfg(windows)]
    if allow_direct {
        renderer.set_backend(bmz_render::renderer::WgpuBackend::Dx12);
    }
    timing::ExportTiming::measure(&mut phases.device, || {
        renderer.attach_offscreen_for_video(
            SurfaceSize { width: options.width, height: options.height },
            allow_direct,
        )
    })
    .map_err(renderer_error)?;
    let (mut encoder, ffmpeg_version, encoding) =
        timing::ExportTiming::measure(&mut phases.encoder, || {
            encoder::Encoder::new(options, output, &renderer, probe)
        })?;
    let transport = encoder.transport();
    crate::stdio::stderr_line(format_args!("Video encoder: {} ({})", encoding.name, transport));
    let chart_path = inputs.chart_path.clone();
    let mut prepared = inputs.start()?;
    let skin_started = Instant::now();
    let manifest =
        crate::skin_loader::load_default_skin_into_renderer_from_paths(&mut renderer, paths)?;
    let skin_key_mode = prepared.play.session.key_modes().input();
    let selection = crate::skin_loader::play_skin_selection_for_session(
        &prepared.profile.skin,
        skin_key_mode,
        prepared.mode,
    );
    let skin_path = if selection.path.is_empty() {
        crate::skin_loader::default_session_skin_path(paths, selection.key_mode, prepared.mode)
    } else {
        paths.resolve_path_ref(selection.path)?
    };
    let mut runtime_state = crate::app::offline_skin_load_state(
        &prepared.play,
        &prepared.profile,
        prepared.best,
        prepared.mode,
    );
    runtime_state.screen_size = renderer.render_target_size();
    runtime_state.mixer = prepared.profile.audio_mix.mixer;
    let context = paths.skin_path_context(&prepared.profile.skin, &skin_path)?;
    let library_roots = context.policy().root_paths();
    let mut decoded = crate::skin_loader::decode_beatoraja_skin_request(
        crate::skin_loader::BeatorajaSkinDecodeRequest {
            pinned_sources: None,
            skin_path: context.entry_file(),
            kind: crate::skin_loader::SkinKind::Play,
            options: selection.options,
            files: selection.files,
            runtime_state: &runtime_state,
            library_roots: &library_roots,
            document_cache: None,
            source_cache: None,
            texture_cache: None,
            font_cache: None,
            installed_fonts: None,
        },
    )?;
    let mut media = timing::ExportTiming::measure(&mut phases.media_load, || {
        media::Media::load(&prepared.play.session.chart, &chart_path, &decoded, &mut renderer)
    })?;
    let system_handle =
        bmz_audio::command::AudioEngineHandle::new(bmz_audio::engine::AudioEngine::new(48_000));
    let skin_audio = crate::skin_audio::SkinAudioRuntime::install(
        system_handle.clone(),
        &decoded.document,
        std::mem::take(&mut decoded.audio_assets),
    )
    .decode_inline();
    let timing =
        media.presentation_timing(simulation::SceneTiming::from_document(&decoded.document));
    crate::skin_loader::install_decoded_skin(&mut renderer, decoded, manifest.clone())?;
    phases.skin = skin_started.elapsed().saturating_sub(phases.media_load);
    prepared.play.audio.spectrum().set_enabled(renderer.play_skin_document().is_some_and(
        |document| {
            document
                .qwilight_visualizer
                .iter()
                .any(|v| v.kind == bmz_render::skin::QwilightVisualizerKind::Spectrum)
        },
    ));
    // 実プレイと同じく、DST_NOTE2 を持つプレイスキンでは見逃しノーツを落として描く。
    prepared.play.session.missed_note_fall = renderer
        .play_skin_document()
        .and_then(|document| document.note.as_ref())
        .is_some_and(|note| note.dst2 != i32::MIN);
    let fadeout_ms = renderer
        .play_skin_document()
        .map_or(0, |d| d.fadeout)
        .max(renderer.play_skin_timer_animation_duration_ms(2));
    let fadeout_ms = if fadeout_ms <= 0 {
        bmz_render::snapshot::DEFAULT_PLAY_FADEOUT_DURATION_MS
    } else {
        fadeout_ms
    };
    let fc_ms = renderer
        .play_skin_timer_animation_duration_ms(48)
        .max(renderer.play_skin_timer_animation_duration_ms(49));
    let mut metadata = options.metadata.then(|| {
        let profile = prepared.metadata_profile();
        serde_json::json!({
            "format_version": 1, "bmz_version": env!("CARGO_PKG_VERSION"), "ffmpeg": ffmpeg_version,
            "video_encoder": encoding.name, "video_transport": encoder.transport(),
            "readback_pixel_format": encoder.readback_pixel_format(),
            "options": options, "profile_id": profile.id, "skin": skin_path,
            "play_settings": profile.play, "judge_settings": profile.judge,
            "lane_settings": profile.lane, "audio_settings": profile.audio_mix,
            "skin_settings": profile.skin,
            "chart_sha256": crate::storage::common::hash_to_hex(&prepared.play.session.chart.identity.file_sha256),
            "random_seed": prepared.seed, "replay": prepared.replay,
            "applied_arrange": {
                "p1": prepared.play.applied_arrange.arrange.as_str(), "p2": prepared.play.applied_arrange.arrange_2p.as_str(),
                "seed_p1": prepared.play.applied_arrange.seed, "seed_p2": prepared.play.applied_arrange.seed_2p,
                "bms_random_choices": prepared.play.applied_arrange.bms_random_choices,
                "bms_switch_choices": prepared.play.applied_arrange.bms_switch_choices,
                "lane_pattern": prepared.play.applied_arrange.pattern,
            },
            "interval": if options.skip_decide && options.skip_result {"play_skin_entry_through_exit"} else {"scenes"}, "sample_rate": 48000,
            "physical_input_offset_us": 0,
        })
    });
    let timing = simulation::SceneTiming {
        completion_us: i64::from(renderer.play_skin_clear_completion_ms()) * 1000,
        ..timing
    };
    let mut simulation = simulation::Simulation::new(
        prepared,
        timing,
        fadeout_ms,
        fc_ms,
        system_handle,
        skin_audio,
        paths,
    )?;
    phases.setup = setup_started.elapsed();
    let started = Instant::now();
    let mut timeline = scenes::Timeline::new(options, simulation.estimated_exit_us());
    if !options.skip_decide {
        let initial_mix = simulation.prepared.profile.audio_mix.clone();
        let decide = scenes::Screen::load(
            &simulation,
            &media,
            &mut renderer,
            &manifest,
            paths,
            crate::skin_loader::SkinKind::Decide,
        )?;
        decide.render(
            &mut timeline,
            &mut renderer,
            &mut media,
            &mut encoder,
            &mut simulation.prepared.profile,
            renderer_error,
        )?;
        if simulation.prepared.profile.audio_mix != initial_mix {
            simulation.sync_audio_mix();
        }
    }
    if !options.skip_result {
        simulation.collect_result();
    }
    let first = timeline.frame;
    loop {
        let frame = timeline.frame - first;
        let scene_us = options.fps.time_us(frame);
        let simulate_started = Instant::now();
        simulation.advance_to(options.fps.samples(frame), |pcm| encoder.audio(pcm))?;
        if simulation.exit_us.is_some_and(|end| scene_us >= end) && frame > 0 {
            phases.simulate += simulate_started.elapsed();
            break;
        }
        let mut snapshot = simulation.snapshot(scene_us, &media.catalog);
        snapshot.current_fps = options.fps.numerator / options.fps.denominator;
        let chart_us = snapshot.time.0;
        phases.simulate += simulate_started.elapsed();
        timing::ExportTiming::measure(&mut phases.media, || {
            media.update(
                &simulation.prepared.play.session,
                &simulation.prepared.play.render_snapshot_cache,
                &mut snapshot,
                &mut renderer,
                chart_us,
                scene_us,
            )
        })?;
        timing::ExportTiming::measure(&mut phases.render, || -> Result<()> {
            renderer.render_scene(AppSceneSnapshot::Play(snapshot)).map_err(renderer_error)?;
            simulation.acknowledge_frame();
            simulation.apply_skin_lua_effects(
                renderer.take_skin_lua_effects(bmz_render::renderer::SkinRuntimeScene::Play),
            );
            Ok(())
        })?;
        timing::ExportTiming::measure(&mut phases.capture, || timeline.capture(&mut encoder))?;
    }
    // Play keeps its own sample origin so prepending Decide never moves a judgement.
    // At fractional FPS, the difference of two floors can leave one sample.
    let expected = options.fps.samples(timeline.frame) - options.fps.samples(first);
    if expected > simulation.cursor {
        encoder.audio(&[0.0, 0.0])?;
    }
    timeline.finish_scene("play", first, &skin_path);
    if !options.skip_result {
        let result = scenes::Screen::load(
            &simulation,
            &media,
            &mut renderer,
            &manifest,
            paths,
            crate::skin_loader::SkinKind::Result,
        )?;
        result.render(
            &mut timeline,
            &mut renderer,
            &mut media,
            &mut encoder,
            &mut simulation.prepared.profile,
            renderer_error,
        )?;
    }
    let frame = timeline.frame;
    if let Some(metadata) = metadata.as_mut() {
        metadata["frames"] = frame.into();
        metadata["audio_samples"] = options.fps.samples(frame).into();
        metadata["scenes"] = timeline.scenes.into();
        metadata["scene_exit_us"] = simulation.exit_us.into();
        metadata["ex_score"] = simulation.prepared.play.session.score.ex_score().into();
        metadata["judge_counts"] =
            serde_json::json!(format!("{:?}", simulation.prepared.play.session.score));
    }
    phases.frames = started.elapsed();
    timing::ExportTiming::measure(&mut phases.finish, || {
        encoder.finish(options, output, metadata.as_ref())
    })?;
    crate::stdio::stderr_line(format_args!("Exported {} ({frame} frames)", output.display()));
    crate::stdio::stderr_line(format_args!("{}", phases.summary()));
    Ok(())
}
