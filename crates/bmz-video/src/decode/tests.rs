use super::*;

#[test]
fn video_dimension_limits_accept_boundaries_and_defer_unknown_parameters() {
    for (width, height) in [(0, 0), (0, 8192), (8192, 1), (1, 8192), (8192, 2025)] {
        validate_video_dimensions(width, height).unwrap();
    }
    for (width, height) in [(8193, 1), (1, 8193), (8192, 2026), (u32::MAX, u32::MAX)] {
        assert!(validate_video_dimensions(width, height).is_err(), "{width}x{height}");
    }
}

#[test]
fn oversized_frame_is_rejected_before_scaler_or_rgba_allocation() {
    let mut decoded = ffmpeg_next::frame::Video::empty();
    decoded.set_width(8193);
    decoded.set_height(1);
    let mut scaler = None;
    let error =
        rgba_frame_from_video_with_scaler(&decoded, 0, &mut scaler, None, [2, 2]).unwrap_err();
    assert!(error.to_string().contains("maximum dimension"));
    assert!(scaler.is_none());
}

#[test]
fn scaler_rebuilds_when_frame_dimensions_or_pixel_format_change() {
    bmz_ffmpeg::ensure_init().unwrap();
    let mut scaler = None;
    for (format, width, height) in [
        (ffmpeg_next::format::Pixel::YUV420P, 2, 2),
        (ffmpeg_next::format::Pixel::YUV420P, 4, 4),
        (ffmpeg_next::format::Pixel::RGB24, 4, 4),
    ] {
        let mut decoded = ffmpeg_next::frame::Video::new(format, width, height);
        for plane in 0..decoded.planes() {
            decoded.data_mut(plane).fill(128);
        }
        let frame =
            rgba_frame_from_video_with_scaler(&decoded, 0, &mut scaler, None, [0; 2]).unwrap();
        assert_eq!((frame.width, frame.height), (width, height));
        assert_eq!(frame.pixels.len(), width as usize * height as usize * 4);
        assert_eq!(scaler.as_ref().unwrap().context.input().format, format);
    }
}

#[test]
fn rgba_scaler_reuses_its_output_and_preserves_frame_alpha() {
    use ffmpeg_next::{format::Pixel, frame::Video};

    bmz_ffmpeg::ensure_init().unwrap();
    let mut scaler = None;
    let mut rgb = Video::new(Pixel::RGB24, 4, 4);
    rgb.data_mut(0).fill(0);
    let opaque = rgba_frame_from_video_with_scaler(&rgb, 0, &mut scaler, None, [0; 2]).unwrap();
    let output = scaler.as_ref().unwrap().output.data(0).as_ptr();
    assert!(opaque.pixels.as_chunks::<4>().0.iter().all(|pixel| *pixel == [0, 0, 0, 255]));

    let mut decoded = Video::new(Pixel::RGBA, 4, 4);
    for color in [[29, 83, 201, 64], [230, 151, 20, 192]] {
        decoded.data_mut(0).as_chunks_mut::<4>().0.fill(color);
        let frame =
            rgba_frame_from_video_with_scaler(&decoded, 1, &mut scaler, None, [0; 2]).unwrap();
        assert_eq!(scaler.as_ref().unwrap().output.data(0).as_ptr(), output);
        assert!(frame.pixels.as_chunks::<4>().0.iter().all(|pixel| *pixel == color));
    }
    assert!(opaque.pixels.as_chunks::<4>().0.iter().all(|pixel| *pixel == [0, 0, 0, 255]));
}

#[test]
fn scaled_rgba_keeps_source_size_and_covers_the_canvas() {
    bmz_ffmpeg::ensure_init().unwrap();
    let mut decoded = ffmpeg_next::frame::Video::new(ffmpeg_next::format::Pixel::YUV420P, 16, 8);
    for plane in 0..decoded.planes() {
        decoded.data_mut(plane).fill(128);
    }
    let mut scaler = None;
    for (canvas, expected) in [
        ([4, 4], [8, 4]),
        ([8, 2], [8, 4]),
        ([9, 2], [9, 5]),
        ([16, 2], [16, 8]),
        ([2, 8], [16, 8]),
        ([0, 4], [16, 8]),
        ([32, 24], [16, 8]),
        ([2, 2], [4, 2]),
    ] {
        let frame =
            rgba_frame_from_video_with_scaler(&decoded, 17, &mut scaler, None, canvas).unwrap();
        assert_eq!([frame.width, frame.height], expected);
        assert_eq!(frame.source_size, [16, 8]);
        assert_eq!(frame.pts_us, 17);
        assert_eq!(frame.pixels.len(), (expected[0] * expected[1] * 4) as usize);
    }
}

#[test]
fn yuv_fast_path_requires_native_size_and_supported_color_metadata() {
    use ffmpeg_next::{color, format::Pixel};
    bmz_ffmpeg::ensure_init().unwrap();
    let mut decoded = ffmpeg_next::frame::Video::new(Pixel::YUV420P, 2048, 1088);
    for (plane, value) in [16, 128, 240].into_iter().enumerate() {
        decoded.data_mut(plane).fill(value);
    }
    let mut scaler = None;
    let frame = playback_frame(&decoded, 10, &mut scaler, None, [2048, 1088], true).unwrap();
    assert_eq!(frame.format, DecodedPixelFormat::Yuv420);
    assert_eq!(frame.pixels.len(), 2048 * 1088 * 3 / 2);
    assert_eq!(frame.pixels[0], 16);
    assert_eq!(frame.pixels[2048 * 1088], 128);
    assert_eq!(frame.pixels[2048 * 1088 * 5 / 4], 240);
    let scaled = playback_frame(&decoded, 10, &mut scaler, None, [1280, 720], true).unwrap();
    assert_eq!(scaled.format, DecodedPixelFormat::Rgba);
    decoded.set_color_space(color::Space::BT709);
    let tagged = playback_frame(&decoded, 10, &mut scaler, None, [2048, 1088], true).unwrap();
    assert_eq!(tagged.format, DecodedPixelFormat::Rgba);
}

#[test]
fn oversized_y4m_stream_is_rejected_before_opening_its_decoder() {
    let stamp =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let path =
        std::env::temp_dir().join(format!("bmz-video-limit-{}-{stamp}.y4m", std::process::id()));
    let mut bytes = b"YUV4MPEG2 W8194 H2 F10:1 Ip A1:1 C420jpeg\nFRAME\n".to_vec();
    bytes.resize(bytes.len() + 8194 * 2 * 3 / 2, 128);
    std::fs::write(&path, bytes).unwrap();
    let result = decode_first_frame(&path);
    std::fs::remove_file(path).unwrap();
    assert!(result.unwrap_err().to_string().contains("maximum dimension"));
}

fn frame(pts_us: i64) -> DecodedFrame {
    DecodedFrame {
        pts_us,
        pixels: vec![pts_us as u8],
        width: 1,
        height: 1,
        source_size: [1, 1],
        format: DecodedPixelFormat::Rgba,
    }
}

fn queued_frame(generation: u64, pts_us: i64) -> ChannelMessage {
    ChannelMessage { generation, frame: Some(frame(pts_us)) }
}

fn decoder_with_pending(pending: impl IntoIterator<Item = i64>) -> VideoBgaDecoder {
    let (_sender, receiver) = sync_channel(1);
    VideoBgaDecoder {
        path: PathBuf::new(),
        follow_playback_time: false,
        receiver: Some(receiver),
        clocked_frames: None,
        pending: pending.into_iter().map(frame).collect(),
        current: Some(frame(0)),
        status: DecodeStatus::Running,
        playback_target_us: Arc::new(AtomicI64::new(0)),
        channel_decode: Arc::new(ChannelDecodeState::default()),
        stop_decode: Arc::new(AtomicBool::new(false)),
        restart_clocked_decode: Arc::new(AtomicBool::new(false)),
        decode_thread: None,
        retirement: None,
    }
}

#[test]
#[ignore = "release teardown probe; run alone with --ignored --nocapture"]
fn profile_video_decoder_drop_wait() {
    assert!(!std::hint::black_box(cfg!(debug_assertions)), "run with --release");
    for delay_ms in [10, 50, 200] {
        let mut decoder = decoder_with_pending([]);
        decoder.retirement = Some(retirement::Retirement::new().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        decoder.decode_thread = Some(std::thread::spawn(move || {
            tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(delay_ms));
        }));
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let start = std::time::Instant::now();
        drop(decoder);
        eprintln!(
            "video worker_delay_ms={delay_ms} drop_ms={:.3}",
            start.elapsed().as_secs_f64() * 1e3
        );
        // Avoid overlapping the next sample after asynchronous retirement is introduced.
        std::thread::sleep(Duration::from_millis(delay_ms + 10));
    }
}

#[test]
#[ignore = "release video queue probe; run alone with --ignored --nocapture"]
fn profile_video_idle_queues() {
    assert!(!std::hint::black_box(cfg!(debug_assertions)), "run with --release");
    let stamp =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("bmz-idle-{}-{stamp}.y4m", std::process::id()));
    let mut bytes = b"YUV4MPEG2 W640 H360 F30:1 Ip A1:1 C420jpeg\n".to_vec();
    for _ in 0..12 {
        bytes.extend_from_slice(b"FRAME\n");
        bytes.resize(bytes.len() + 640 * 360 * 3 / 2, 128);
    }
    std::fs::write(&path, bytes).unwrap();
    for count in [2, 32] {
        let mut decoders: Vec<_> =
            (0..count).map(|_| VideoBgaDecoder::open(&path).unwrap()).collect();
        for decoder in &mut decoders {
            decoder.frame_at_blocking(0).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
        let before = CHANNEL_WAIT_COUNT.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(200));
        let waits = CHANNEL_WAIT_COUNT.load(Ordering::Relaxed) - before;
        for decoder in &decoders {
            decoder.stop_decode.store(true, Ordering::Release);
        }
        let mut retained = 0usize;
        for decoder in &mut decoders {
            if let Some(handle) = decoder.decode_thread.take() {
                handle.thread().unpark();
                handle.join().unwrap();
            }
            retained += decoder
                .pending
                .iter()
                .chain(decoder.current.iter())
                .map(|frame| frame.pixels.len())
                .sum::<usize>();
            retained += decoder
                .receiver
                .as_ref()
                .unwrap()
                .try_iter()
                .filter_map(|message| message.frame.map(|frame| frame.pixels.len()))
                .sum::<usize>();
        }
        eprintln!(
            "video inactive_decoders={count} wait_entries_200ms={waits} queued_and_selected_mib={:.2}",
            retained as f64 / (1024.0 * 1024.0)
        );
        drop(decoders);
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn video_retirement_does_not_wait_for_a_blocked_native_worker() {
    let mut decoder = decoder_with_pending([100]);
    decoder.retirement = Some(retirement::Retirement::new().unwrap());
    let (release, blocked) = std::sync::mpsc::channel();
    let (done, completed) = std::sync::mpsc::channel();
    decoder.decode_thread = Some(std::thread::spawn(move || {
        let _ = blocked.recv_timeout(Duration::from_secs(5));
        let _ = done.send(());
    }));
    drop(decoder);
    assert!(matches!(completed.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
    release.send(()).unwrap();
    completed.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn choose_beatoraja_video_stream_keeps_best_when_bitrate_is_valid() {
    let selected = choose_beatoraja_video_stream(1, [(0, 100), (1, 10), (2, 100), (6, 100)]);

    assert_eq!(selected, 1);
}

#[test]
fn choose_beatoraja_video_stream_advances_from_low_bitrate_best() {
    let selected = choose_beatoraja_video_stream(0, [(0, 0), (1, 0), (2, 100), (6, 100)]);

    assert_eq!(selected, 2);
}

#[test]
fn choose_beatoraja_video_stream_falls_back_to_best_when_no_valid_retry_exists() {
    let selected = choose_beatoraja_video_stream(0, [(0, 0), (1, 0), (6, 100)]);

    assert_eq!(selected, 0);
}

#[test]
fn only_vc1_packet_submission_permission_errors_are_skipped() {
    use ffmpeg_next::{Error, codec::Id};

    let eperm = Error::Other { errno: ffmpeg_next::error::EPERM };
    assert!(is_skippable_video_packet_error(Id::VC1, eperm));
    assert!(!is_skippable_video_packet_error(Id::WMV2, eperm));
    assert!(!is_skippable_video_packet_error(Id::VC1, Error::InvalidData));
    assert!(!is_skippable_video_packet_error(
        Id::VC1,
        Error::Other { errno: ffmpeg_next::error::ENOMEM },
    ));
}

#[test]
fn restart_rewinds_channel_decoder_to_first_frame() {
    let path = repo_root().join("data/songs/bga-compat/movie.webm");
    let mut decoder = VideoBgaDecoder::open(&path).expect("fixture movie must open");

    let mut first_pts = None;
    for _ in 0..200 {
        if let Some(frame) = decoder.poll_frame(1_000_000) {
            first_pts = Some(frame.pts_us);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(first_pts, Some(0), "decoder should produce the first frame");

    // Consume any buffered later frames so restart has work to do.
    for _ in 0..50 {
        let _ = decoder.poll_frame(1_000_000);
        std::thread::sleep(Duration::from_millis(2));
    }

    decoder.restart();

    let mut first_after_restart = None;
    for _ in 0..200 {
        if let Some(frame) = decoder.poll_frame(0) {
            first_after_restart = Some(frame.pts_us);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(first_after_restart, Some(0));
}

#[test]
fn export_restart_preserves_elementary_video_frames_and_timestamps() {
    // Release FFmpeg builds disable encoders.
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/export-restart.m1v");
    let frames = |decoder: &mut VideoBgaDecoder| {
        (0..18)
            .map(|index| {
                let frame = decoder.frame_at_blocking(index * 40_000).unwrap().unwrap();
                (frame.pts_us, frame.pixels.clone())
            })
            .collect::<Vec<_>>()
    };
    let mut export = VideoBgaDecoder::open_for_export(&path).unwrap();
    let first = frames(&mut export);
    assert_ne!(first[0].1, first[8].1);
    for _ in 0..2 {
        export.restart();
        assert!(frames(&mut export) == first, "restarting must reproduce the first pass");
    }
}

#[test]
fn export_yuv420_uses_the_same_frame_times_after_restart() {
    let path = std::env::temp_dir().join(format!("bmz-export-planes-{}.y4m", std::process::id()));
    let mut bytes = b"YUV4MPEG2 W2048 H1088 F25:1 Ip A1:1 C420jpeg\n".to_vec();
    for level in [32, 112, 220] {
        bytes.extend_from_slice(b"FRAME\n");
        bytes.resize(bytes.len() + 2048 * 1088, level);
        bytes.resize(bytes.len() + 2048 * 1088 / 2, 128);
    }
    std::fs::write(&path, bytes).unwrap();
    let mut export = VideoBgaDecoder::open_for_export(&path).unwrap();
    let mut rgba = VideoBgaDecoder::open(&path).unwrap();
    let frames = |decoder: &mut VideoBgaDecoder, format| {
        [0, 20_000, 40_000, 79_999, 120_000].map(|time| {
            let frame = decoder.frame_at_blocking(time).unwrap().unwrap();
            assert_eq!(frame.format, format);
            assert_eq!(frame.source_size, [2048, 1088]);
            frame.pts_us
        })
    };
    let reference = frames(&mut rgba, DecodedPixelFormat::Rgba);
    assert_eq!(frames(&mut export, DecodedPixelFormat::Yuv420), reference);
    export.restart();
    assert_eq!(frames(&mut export, DecodedPixelFormat::Yuv420), reference);
    drop((export, rgba));
    for _ in 0..100 {
        if std::fs::remove_file(&path).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("could not remove the retired video fixture");
}

#[test]
fn channel_catch_up_publishes_the_same_final_picture_as_full_decode() {
    bmz_ffmpeg::ensure_init().unwrap();
    let decode = |target_us| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/export-restart.m1v");
        let (sender, receiver) = sync_channel(2);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker = std::thread::spawn(move || {
            decode_video_restartable(
                &path,
                sender,
                worker_stop,
                Arc::new(ChannelDecodeState::default()),
                Arc::new(AtomicI64::new(target_us)),
            )
        });
        let mut frames = Vec::new();
        loop {
            worker.thread().unpark();
            let message = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
            let Some(frame) = message.frame else { break };
            frames.push((frame.pts_us, frame.pixels));
        }
        stop.store(true, Ordering::Release);
        worker.thread().unpark();
        worker.join().unwrap().unwrap();
        frames
    };

    // MPEG-1 delays the final picture until the decoder is flushed.
    let all = decode(0);
    assert_eq!(all.len(), 16);
    assert_ne!(all[14].1, all[15].1);
    let caught_up = decode(1_000_000);
    assert_eq!(caught_up.len(), 2);
    assert_eq!(caught_up[0], all[0]);
    assert_eq!(caught_up[1], all[15]);
}

#[test]
fn channel_catch_up_preserves_latest_skipped_frame_for_eof() {
    let mut catch_up = ChannelFrameCatchUp::default();

    assert!(!catch_up.should_skip(0, 1_000_000));
    catch_up.record_published();
    for pts_us in [100_000, 200_000, 300_000] {
        assert!(catch_up.should_skip(pts_us, 1_000_000));
        catch_up.record_skipped(pts_us);
    }

    assert_eq!(catch_up.take_last_skipped(), Some(300_000));
}

#[test]
fn direct_seek_catch_up_skips_the_landing_keyframe() {
    let mut catch_up = ChannelFrameCatchUp { published_any: true, last_skipped: None };

    for pts_us in [700_000, 900_000] {
        assert!(catch_up.should_skip(pts_us, 1_000_000));
        catch_up.record_skipped(pts_us);
    }
    assert!(!catch_up.should_skip(995_000, 1_000_000));
    assert_eq!(catch_up.take_last_skipped(), Some(900_000));
}

#[test]
fn channel_send_stops_while_queue_is_full() {
    let (sender, _receiver) = sync_channel(1);
    sender.try_send(queued_frame(0, 0)).unwrap();
    let stop_decode = Arc::new(AtomicBool::new(false));
    let channel = Arc::new(ChannelDecodeState::default());
    let thread_stop_decode = Arc::clone(&stop_decode);
    let handle = std::thread::spawn(move || {
        send_decoded_frame(&sender, frame(1), 0, &thread_stop_decode, &channel).unwrap()
    });

    std::thread::sleep(Duration::from_millis(5));
    stop_decode.store(true, Ordering::Release);
    handle.thread().unpark();
    assert_eq!(handle.join().unwrap(), ChannelDecodePassEnd::Stop);
}

#[test]
fn channel_send_restarts_while_queue_is_full() {
    let (sender, _receiver) = sync_channel(1);
    sender.try_send(queued_frame(0, 0)).unwrap();
    let stop_decode = Arc::new(AtomicBool::new(false));
    let channel = Arc::new(ChannelDecodeState::default());
    let thread_channel = Arc::clone(&channel);
    let handle = std::thread::spawn(move || {
        send_decoded_frame(&sender, frame(1), 0, &stop_decode, &thread_channel).unwrap()
    });

    std::thread::sleep(Duration::from_millis(5));
    channel.restart_at(0);
    handle.thread().unpark();
    assert_eq!(handle.join().unwrap(), ChannelDecodePassEnd::Restart);
}

#[test]
fn decode_first_frame_reads_data_song_video_fixture() {
    let frame = decode_first_frame(&repo_root().join("data/songs/bga-compat/movie.webm"))
        .expect("fixture movie must decode");

    assert_eq!(frame.pts_us, 0);
    assert_eq!(frame.width, 2);
    assert_eq!(frame.height, 2);
    assert_eq!(frame.pixels.len(), 2 * 2 * 4);
}

#[test]
fn video_timestamp_normalizer_starts_nonzero_timestamps_at_zero() {
    let mut normalizer = VideoTimestampNormalizer::default();

    assert_eq!(normalizer.timestamp_us(Some(48_003), 1, 90_000), 0);
    assert_eq!(normalizer.timestamp_us(Some(51_006), 1, 90_000), 33_366);
    assert_eq!(normalizer.timestamp_us(None, 1, 90_000), 33_366);
    assert_eq!(normalizer.timestamp_us(Some(48_003), 1, 90_000), 0);
}

#[test]
fn video_timestamp_normalizer_preserves_seeked_stream_timeline() {
    let mut normalizer = VideoTimestampNormalizer::with_origin_raw(Some(48_003));

    assert_eq!(normalizer.timestamp_us(Some(48_003), 1, 90_000), 0);
    assert_eq!(normalizer.timestamp_us(Some(138_003), 1, 90_000), 1_000_000);
}

#[test]
fn timestamp_raw_to_us_uses_stream_time_base_and_saturates() {
    assert_eq!(timestamp_raw_to_us(48_003, 1, 90_000), 533_366);
    assert_eq!(timestamp_raw_to_us(10, 1, 0), 0);
    assert_eq!(timestamp_raw_to_us(i64::MAX, i64::MAX, 1), i64::MAX);
}

#[test]
fn video_timestamp_normalizer_handles_missing_and_invalid_timestamps() {
    let mut normalizer = VideoTimestampNormalizer::default();

    assert_eq!(normalizer.timestamp_us(None, 1, 90_000), 0);
    assert_eq!(normalizer.timestamp_us(Some(10), 1, 0), 0);
    assert_eq!(normalizer.timestamp_us(Some(10), 1, 90_000), 0);
    assert_eq!(normalizer.timestamp_us(Some(5), 1, 90_000), 0);
}

#[test]
fn video_timestamp_normalizer_saturates_extreme_values() {
    let mut normalizer = VideoTimestampNormalizer::default();

    assert_eq!(normalizer.timestamp_us(Some(i64::MIN), 1, 1), 0);
    assert_eq!(normalizer.timestamp_us(Some(i64::MAX), i64::MAX, 1), i64::MAX);
}

fn decoder_with_channel(
    pending: impl IntoIterator<Item = i64>,
) -> (SyncSender<ChannelMessage>, VideoBgaDecoder) {
    let (sender, receiver) = sync_channel(4);
    let decoder = VideoBgaDecoder {
        path: PathBuf::new(),
        follow_playback_time: false,
        receiver: Some(receiver),
        clocked_frames: None,
        pending: pending.into_iter().map(frame).collect(),
        current: Some(frame(0)),
        status: DecodeStatus::Running,
        playback_target_us: Arc::new(AtomicI64::new(0)),
        channel_decode: Arc::new(ChannelDecodeState::default()),
        stop_decode: Arc::new(AtomicBool::new(false)),
        restart_clocked_decode: Arc::new(AtomicBool::new(false)),
        decode_thread: None,
        retirement: None,
    };
    (sender, decoder)
}

#[test]
fn poll_frame_wakes_a_decoder_parked_on_a_full_channel_after_draining() {
    let (sender, mut decoder) = decoder_with_channel([]);
    for pts_us in [10, 20, 30, 40] {
        sender.try_send(queued_frame(0, pts_us)).unwrap();
    }
    let stop_decode = Arc::new(AtomicBool::new(false));
    let channel = Arc::clone(&decoder.channel_decode);
    let (sent_tx, sent_rx) = std::sync::mpsc::channel();
    decoder.decode_thread = Some(std::thread::spawn(move || {
        let end = send_decoded_frame(&sender, frame(50), 0, &stop_decode, &channel);
        let _ = sent_tx.send(end.unwrap());
    }));
    // Let the producer find the channel full and park.
    std::thread::sleep(Duration::from_millis(20));
    assert!(sent_rx.try_recv().is_err());

    assert_eq!(decoder.poll_frame(25).unwrap().pts_us, 20);
    // No further poll: the drain itself must have woken the producer.
    assert_eq!(
        sent_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        ChannelDecodePassEnd::Eof,
        "frame sent into the freed slot"
    );
}

#[test]
fn offline_selection_waits_for_a_future_frame_instead_of_reusing_stale_data() {
    let (sender, mut decoder) = decoder_with_channel([]);
    let producer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(25));
        sender.send(queued_frame(0, 10)).unwrap();
        sender.send(queued_frame(0, 20)).unwrap();
        sender.send(queued_frame(0, 30)).unwrap();
    });
    assert_eq!(decoder.frame_at_blocking(25).unwrap().unwrap().pts_us, 20);
    producer.join().unwrap();
    assert!(
        decoder.frame_at_blocking(35).is_err(),
        "disconnect is a failure, not a successful EOF"
    );
    assert!(decoder.has_failed());
    assert!(decoder.frame_at_blocking(50).is_err());
}

#[test]
fn channel_restart_preserves_failure_but_allows_rewinding_eof() {
    for eof in [true, false] {
        let (sender, mut decoder) = decoder_with_channel([]);
        if eof {
            sender.send(ChannelMessage { generation: 0, frame: None }).unwrap();
        } else {
            drop(sender);
        }
        assert_eq!(decoder.poll_frame(10).unwrap().pts_us, 0);
        assert!(decoder.is_finished());
        decoder.restart_at(1234);
        assert_eq!(decoder.has_failed(), !eof);
        assert_eq!(decoder.is_finished(), !eof);
        decoder.restart();
        assert_eq!(decoder.has_failed(), !eof);
    }
}

#[test]
fn channel_restart_detects_a_disconnect_before_the_next_poll() {
    for queued in [false, true] {
        let (sender, mut decoder) = decoder_with_channel([]);
        assert!(decoder.poll_frame(0).is_some());
        assert!(!decoder.is_finished());
        if queued {
            sender.send(queued_frame(0, 10)).unwrap();
        }
        drop(sender);

        decoder.restart_at(1234);
        assert!(decoder.has_failed());
        assert!(decoder.is_finished());
        assert_eq!(decoder.channel_decode.generation(), 0);
        assert!(decoder.poll_frame(1234).is_none());
        assert!(decoder.frame_at_blocking(1234).is_err());
    }
}

#[test]
fn live_channel_distinguishes_eof_from_failure_after_the_last_picture() {
    for eof in [true, false] {
        let (sender, mut decoder) = decoder_with_channel([]);
        sender.send(queued_frame(0, 10)).unwrap();
        if eof {
            sender.send(ChannelMessage { generation: 0, frame: None }).unwrap();
        }
        drop(sender);
        for time in [10, 20] {
            assert_eq!(decoder.poll_frame(time).unwrap().pts_us, 10);
            assert!(decoder.is_finished());
            assert_eq!(decoder.has_failed(), !eof);
        }
    }
}

#[test]
fn offline_selection_holds_last_frame_at_verified_eof() {
    let (sender, mut decoder) = decoder_with_channel([10]);
    sender.send(queued_frame(0, 20)).unwrap();
    sender.send(ChannelMessage { generation: 0, frame: None }).unwrap();
    assert_eq!(decoder.frame_at_blocking(100).unwrap().unwrap().pts_us, 20);
    assert_eq!(decoder.frame_at_blocking(200).unwrap().unwrap().pts_us, 20);
}

#[test]
fn offline_selection_reports_only_newly_selected_pictures() {
    let (sender, mut decoder) = decoder_with_channel([10, 20, 30]);
    decoder.current = None;
    sender.send(ChannelMessage { generation: 0, frame: None }).unwrap();
    for (time, expected_pts, expected_change) in [
        (0, None, false),
        (10, Some(10), true),
        (15, Some(10), false),
        (25, Some(20), true),
        (30, Some(30), true),
        (100, Some(30), false),
    ] {
        let (frame, changed) = decoder.frame_at_blocking_with_change(time).unwrap();
        assert_eq!((frame.map(|frame| frame.pts_us), changed), (expected_pts, expected_change));
    }
}

#[test]
fn poll_frame_skips_overdue_intermediate_frames() {
    let mut decoder = decoder_with_pending([10, 20, 30]);

    let frame = decoder.poll_frame(25).unwrap();

    assert_eq!(frame.pts_us, 20);
    assert_eq!(decoder.pending.len(), 1);
    assert_eq!(decoder.pending.front().unwrap().pts_us, 30);
}

#[test]
fn poll_frame_keeps_current_when_next_frame_is_future() {
    let mut decoder = decoder_with_pending([10, 20]);

    let frame = decoder.poll_frame(5).unwrap();

    assert_eq!(frame.pts_us, 0);
    assert_eq!(decoder.pending.len(), 2);
}

#[test]
fn poll_frame_compacts_received_overdue_frames_before_pending_queue() {
    let (sender, mut decoder) = decoder_with_channel([]);
    sender.send(queued_frame(0, 10)).unwrap();
    sender.send(queued_frame(0, 20)).unwrap();
    sender.send(queued_frame(0, 30)).unwrap();

    let frame = decoder.poll_frame(25).unwrap();

    assert_eq!(frame.pts_us, 20);
    assert_eq!(decoder.pending.len(), 1);
    assert_eq!(decoder.pending.front().unwrap().pts_us, 30);
}

#[test]
fn poll_frame_prefers_newer_received_due_frame_over_pending_due_frames() {
    let (sender, mut decoder) = decoder_with_channel([10, 20, 30]);
    sender.send(queued_frame(0, 40)).unwrap();
    sender.send(queued_frame(0, 50)).unwrap();

    let frame = decoder.poll_frame(45).unwrap();

    assert_eq!(frame.pts_us, 40);
    assert_eq!(decoder.pending.len(), 1);
    assert_eq!(decoder.pending.front().unwrap().pts_us, 50);
}

#[test]
fn poll_frame_keeps_future_frames_in_bounded_channel() {
    let (sender, mut decoder) = decoder_with_channel([]);
    for pts_us in [10, 20, 30, 40] {
        sender.try_send(queued_frame(0, pts_us)).unwrap();
    }

    let frame = decoder.poll_frame(0).unwrap();

    assert_eq!(frame.pts_us, 0);
    assert_eq!(decoder.pending.len(), 1);
    assert_eq!(decoder.pending.front().unwrap().pts_us, 10);
    sender.try_send(queued_frame(0, 50)).expect("poll should release exactly one channel slot");
    assert!(matches!(
        sender.try_send(queued_frame(0, 60)),
        Err(std::sync::mpsc::TrySendError::Full(_))
    ));

    for _ in 0..100 {
        let frame = decoder.poll_frame(0).unwrap();
        assert_eq!(frame.pts_us, 0);
    }

    assert_eq!(decoder.pending.len(), 1);
    assert!(matches!(
        sender.try_send(queued_frame(0, 60)),
        Err(std::sync::mpsc::TrySendError::Full(_))
    ));
}

#[test]
fn poll_frame_drops_frames_from_before_restart() {
    let (sender, mut decoder) = decoder_with_channel([]);
    decoder.restart();

    sender.send(queued_frame(0, 100)).unwrap();
    sender.send(queued_frame(1, 0)).unwrap();

    let pts_us = decoder.poll_frame(0).unwrap().pts_us;

    assert_eq!(decoder.channel_decode.generation(), 1);
    assert_eq!(pts_us, 0);
    assert!(decoder.pending.is_empty());
}

#[test]
fn polling_does_not_replace_the_requested_channel_restart_position() {
    let (_sender, mut decoder) = decoder_with_channel([10, 20]);

    decoder.restart_at(1_234_567);

    decoder.poll_frame(1_300_000);
    assert_eq!(decoder.playback_target_us.load(Ordering::Acquire), 1_300_000);
    assert_eq!(decoder.channel_decode.restart_position(), (1, 1_234_567));
    assert!(decoder.current.is_none());
    assert!(decoder.pending.is_empty());

    decoder.restart();
    decoder.poll_frame(30_000);
    assert_eq!(decoder.channel_decode.restart_position(), (2, 0));
}

#[test]
fn previous_channel_generation_cannot_finish_a_restart() {
    let (sender, mut decoder) = decoder_with_channel([]);
    // A queued EOF belongs to the previous pass. Its worker is still alive.
    sender.send(ChannelMessage { generation: 0, frame: None }).unwrap();
    decoder.restart();
    assert!(!decoder.is_finished());
    sender.send(ChannelMessage { generation: 0, frame: None }).unwrap();

    assert!(decoder.poll_frame(0).is_none());
    assert!(!decoder.is_finished());
    sender.send(queued_frame(1, 0)).unwrap();
    sender.send(queued_frame(1, 10)).unwrap();
    assert_eq!(decoder.frame_at_blocking(0).unwrap().unwrap().pts_us, 0);
}

#[test]
fn poll_frame_updates_playback_target_for_clocked_decoder() {
    let target = Arc::new(AtomicI64::new(0));
    let mut decoder = VideoBgaDecoder {
        path: PathBuf::new(),
        follow_playback_time: true,
        receiver: None,
        clocked_frames: Some(Arc::new(Mutex::new(ClockedFrameState::default()))),
        pending: VecDeque::new(),
        current: None,
        status: DecodeStatus::Running,
        playback_target_us: Arc::clone(&target),
        channel_decode: Arc::new(ChannelDecodeState::default()),
        stop_decode: Arc::new(AtomicBool::new(false)),
        restart_clocked_decode: Arc::new(AtomicBool::new(false)),
        decode_thread: None,
        retirement: None,
    };

    assert!(decoder.poll_frame(123_456).is_none());

    assert_eq!(target.load(Ordering::Acquire), 123_456);
}

#[test]
fn clocked_poll_accepts_received_frame_without_pts_gate() {
    let frames = Arc::new(Mutex::new(ClockedFrameState::default()));
    let target = Arc::new(AtomicI64::new(0));
    let mut decoder = VideoBgaDecoder {
        path: PathBuf::new(),
        follow_playback_time: true,
        receiver: None,
        clocked_frames: Some(Arc::clone(&frames)),
        pending: VecDeque::new(),
        current: None,
        status: DecodeStatus::Running,
        playback_target_us: Arc::clone(&target),
        channel_decode: Arc::new(ChannelDecodeState::default()),
        stop_decode: Arc::new(AtomicBool::new(false)),
        restart_clocked_decode: Arc::new(AtomicBool::new(false)),
        decode_thread: None,
        retirement: None,
    };
    publish_clocked_frame(&frames, &decoder.restart_clocked_decode, frame(50_000)).unwrap();

    let frame = decoder.poll_frame(10_000).unwrap();

    assert_eq!(frame.pts_us, 50_000);
    assert_eq!(target.load(Ordering::Acquire), 10_000);
}

#[test]
fn clocked_publish_keeps_latest_frame_when_consumer_lags() {
    let frames = Arc::new(Mutex::new(ClockedFrameState::default()));

    let restart = AtomicBool::new(false);
    publish_clocked_frame(&frames, &restart, frame(10)).unwrap();
    publish_clocked_frame(&frames, &restart, frame(20)).unwrap();

    let mut state = frames.lock().unwrap();
    assert_eq!(state.frame.take().unwrap().pts_us, 20);
    assert_eq!(state.recycled_rgba.len(), 1);
}

#[test]
fn clocked_restart_discards_a_picture_still_converting_during_the_seek() {
    let frames = Arc::new(Mutex::new(ClockedFrameState::default()));
    let mut decoder = decoder_with_pending([]);
    decoder.follow_playback_time = true;
    decoder.clocked_frames = Some(Arc::clone(&frames));
    decoder.restart();
    publish_clocked_frame(&frames, &decoder.restart_clocked_decode, frame(200_000)).unwrap();
    assert!(decoder.poll_frame(0).is_none());
    assert!(decoder.restart_clocked_decode.swap(false, Ordering::AcqRel));
    publish_clocked_frame(&frames, &decoder.restart_clocked_decode, frame(0)).unwrap();
    assert_eq!(decoder.poll_frame(0).unwrap().pts_us, 0);
}

#[test]
fn clocked_completion_preserves_last_frame_and_failure_status() {
    for status in [DecodeStatus::Finished, DecodeStatus::Failed] {
        let frames = Arc::new(Mutex::new(ClockedFrameState::default()));
        let mut decoder = decoder_with_pending([]);
        decoder.follow_playback_time = true;
        decoder.receiver = None;
        decoder.clocked_frames = Some(Arc::clone(&frames));
        publish_clocked_frame(&frames, &decoder.restart_clocked_decode, frame(10)).unwrap();
        finish_clocked_frames(&frames, status);
        for time in [10, 20] {
            assert_eq!(decoder.poll_frame(time).unwrap().pts_us, 10);
            assert!(decoder.is_finished());
            assert_eq!(decoder.has_failed(), status == DecodeStatus::Failed);
        }
        decoder.restart();
        assert!(decoder.is_finished());
        assert_eq!(decoder.has_failed(), status == DecodeStatus::Failed);
    }
}

#[test]
fn clocked_conversion_skip_only_drops_stale_frames() {
    assert!(should_skip_frame_conversion(10_000, 20_000));
    assert!(!should_skip_frame_conversion(12_000, 20_000));
    assert!(!should_skip_frame_conversion(25_000, 20_000));
}

#[test]
fn clocked_rewind_detection_ignores_future_frame_waits() {
    assert!(!clocked_playback_target_rewound(10_000, 10_000));
    assert!(!clocked_playback_target_rewound(10_000, 18_000));
    assert!(clocked_playback_target_rewound(10_000, 18_001));
}

#[test]
fn copy_rgba_frame_data_copies_contiguous_rows_at_once() {
    let data = [1, 2, 3, 4, 5, 6, 7, 8];

    let copied = copy_rgba_frame_data(&data, 4, 4, 2);

    assert_eq!(copied, data);
}

#[test]
fn copy_rgba_frame_data_strips_padded_stride() {
    let data = [1, 2, 3, 4, 99, 99, 5, 6, 7, 8, 88, 88];

    let copied = copy_rgba_frame_data(&data, 6, 4, 2);

    assert_eq!(copied, vec![1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn copy_rgba_frame_data_reuses_supplied_buffer() {
    let data = [1, 2, 3, 4, 5, 6, 7, 8];
    let buffer = Vec::with_capacity(64);

    let copied = copy_rgba_frame_data_with_buffer(&data, 4, 4, 2, Some(buffer));

    assert_eq!(copied, data);
    assert!(copied.capacity() >= 64);
}

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
