use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
    mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel},
};
use std::time::Duration;

use anyhow::Result;

mod retirement;

const CLOCKED_FRAME_PUBLISH_LEAD_US: i64 = 8_000;
const CLOCKED_FRAME_CATCH_UP_TOLERANCE_US: i64 = 8_000;
const CLOCKED_FRAME_WAIT_MAX_SLEEP_US: i64 = 4_000;

/// Skin movies normally loop as opaque RGBA. These options apply only to
/// playback-clock driven decoders, independently of chart BGA playback.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClockedVideoOptions {
    pub play_once: bool,
    pub bottom_alpha: bool,
}

/// Transfer the lower grayscale plane into the upper image's alpha channel.
/// Keep the packed dimensions: skin source rectangles address the original movie.
pub fn apply_bottom_alpha(width: u32, height: u32, pixels: &mut [u8]) {
    let expected = (width as usize).checked_mul(height as usize).and_then(|n| n.checked_mul(4));
    if !height.is_multiple_of(2) || expected != Some(pixels.len()) {
        return;
    }
    let (color, mask) = pixels.split_at_mut(pixels.len() / 2);
    for (rgba, gray) in color.as_chunks_mut::<4>().0.iter_mut().zip(mask.as_chunks::<4>().0) {
        rgba[3] = gray[0];
    }
}

#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub pts_us: i64,
    pub pixels: Vec<u8>,
    /// Dimensions of the decoded pixels.
    pub width: u32,
    pub height: u32,
    /// Dimensions before downscaling, used for display geometry.
    pub source_size: [u32; 2],
    pub format: DecodedPixelFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodedPixelFormat {
    Rgba,
    /// Tightly packed Y, U, then V planes, using limited-range BT.601.
    Yuv420,
}

/// Opens a video file, or a song archive entry already read into memory. Seeking and
/// reopening work on the in-memory bytes, so BGA loops never need a temporary file.
pub(crate) fn open_input(path: &Path) -> Result<ffmpeg_next::format::context::Input> {
    match bmz_song_resource::read(path) {
        Some(bytes) => {
            let io = ffmpeg_next::format::context::StreamIo::from_read_seek(std::io::Cursor::new(
                bytes?,
            ))?;
            let name = path.file_name().and_then(|name| name.to_str());
            Ok(ffmpeg_next::format::input_from_stream(io, name, None)?)
        }
        None => Ok(ffmpeg_next::format::input(path)?),
    }
}

/// Container/stream duration used as an exact loop period during offline export.
pub fn video_duration_us(path: &Path) -> Result<i64> {
    bmz_ffmpeg::ensure_init().map_err(|e| anyhow::anyhow!(e))?;
    let input = open_input(path)?;
    let selected = select_video_stream(&input)?;
    let stream =
        input.stream(selected.index).ok_or_else(|| anyhow::anyhow!("video stream missing"))?;
    let duration = if stream.duration() > 0 && selected.time_base_den > 0 {
        (i128::from(stream.duration()) * i128::from(selected.time_base_num) * 1_000_000
            / i128::from(selected.time_base_den))
        .min(i128::from(i64::MAX)) as i64
    } else {
        input.duration()
    };
    anyhow::ensure!(
        duration > 0,
        "video duration unavailable for offline loop: {}",
        path.display()
    );
    Ok(duration)
}

pub struct VideoBgaDecoder {
    path: PathBuf,
    follow_playback_time: bool,
    receiver: Option<Receiver<ChannelMessage>>,
    clocked_frames: Option<Arc<Mutex<ClockedFrameState>>>,
    pending: VecDeque<DecodedFrame>,
    current: Option<DecodedFrame>,
    status: DecodeStatus,
    playback_target_us: Arc<AtomicI64>,
    channel_decode: Arc<ChannelDecodeState>,
    stop_decode: Arc<AtomicBool>,
    restart_clocked_decode: Arc<AtomicBool>,
    decode_thread: Option<std::thread::JoinHandle<()>>,
    retirement: Option<retirement::Retirement>,
}

struct ChannelMessage {
    generation: u64,
    // EOF travels after the last picture in the same bounded channel.
    frame: Option<DecodedFrame>,
}

struct SelectedVideoStream {
    index: usize,
    time_base_num: i64,
    time_base_den: i64,
    start_time_raw: Option<i64>,
    duration_us: Option<i64>,
    frame_interval_us: i64,
    codec_params: ffmpeg_next::codec::Parameters,
}

#[derive(Debug, Default)]
struct VideoTimestampNormalizer {
    origin_raw: Option<i64>,
    last_us: i64,
}

impl VideoTimestampNormalizer {
    fn with_origin_raw(origin_raw: Option<i64>) -> Self {
        Self { origin_raw, last_us: 0 }
    }

    fn frame_pts_us(
        &mut self,
        decoded: &ffmpeg_next::frame::Video,
        time_base_num: i64,
        time_base_den: i64,
    ) -> i64 {
        self.timestamp_us(
            decoded.timestamp().or_else(|| decoded.pts()),
            time_base_num,
            time_base_den,
        )
    }

    fn timestamp_us(
        &mut self,
        timestamp_raw: Option<i64>,
        time_base_num: i64,
        time_base_den: i64,
    ) -> i64 {
        if time_base_den == 0 {
            return self.last_us;
        }
        let Some(timestamp_raw) = timestamp_raw else {
            return self.last_us;
        };
        let origin_raw = *self.origin_raw.get_or_insert(timestamp_raw);
        let elapsed_raw = i128::from(timestamp_raw) - i128::from(origin_raw);
        let elapsed_us =
            elapsed_raw.saturating_mul(i128::from(time_base_num)).saturating_mul(1_000_000)
                / i128::from(time_base_den);
        self.last_us = elapsed_us.clamp(0, i128::from(i64::MAX)) as i64;
        self.last_us
    }
}

#[derive(Default)]
struct VideoDecodeContext {
    scaler: Option<RgbaVideoScaler>,
    timestamp_normalizer: VideoTimestampNormalizer,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum DecodeStatus {
    #[default]
    Running,
    Finished,
    Failed,
}

#[derive(Default)]
struct ClockedFrameState {
    frame: Option<DecodedFrame>,
    status: DecodeStatus,
    recycled_rgba: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClockedDrainStatus {
    Continue,
    Restart,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClockedFrameWait {
    Reached,
    Rewound,
    Stopped,
}

impl VideoBgaDecoder {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_inner(path, None, ChannelDecodeState::default())
    }

    /// Use a fresh input and decoder on restart for deterministic offline frame timing.
    pub fn open_for_export(path: &Path) -> Result<Self> {
        Self::open_inner(path, None, ChannelDecodeState::for_export())
    }

    /// Open a chart video for live playback at the given canvas size.
    pub fn open_for_playback(path: &Path, canvas_size: [u32; 2]) -> Result<Self> {
        Self::open_inner(path, None, ChannelDecodeState::for_playback(canvas_size, false))
    }

    /// Allow packed YUV420 for the live renderer when the source is eligible.
    pub fn open_for_gpu_playback(path: &Path, canvas_size: [u32; 2]) -> Result<Self> {
        Self::open_inner(path, None, ChannelDecodeState::for_playback(canvas_size, true))
    }

    /// Open a decoder that follows the playback clock reported by `poll_frame`.
    ///
    /// This is intended for skin movie sources: the decode thread coalesces overdue
    /// frames instead of queueing every decoded frame, closer to beatoraja's
    /// SkinSourceMovie behavior.
    pub fn open_following_playback_time(path: &Path) -> Result<Self> {
        Self::open_clocked(path, ClockedVideoOptions::default())
    }

    pub fn open_clocked(path: &Path, options: ClockedVideoOptions) -> Result<Self> {
        Self::open_inner(path, Some(options), ChannelDecodeState::default())
    }

    fn open_inner(
        path: &Path,
        clocked: Option<ClockedVideoOptions>,
        channel_decode: ChannelDecodeState,
    ) -> Result<Self> {
        bmz_ffmpeg::ensure_init().map_err(|e| anyhow::anyhow!(e))?;
        let retirement = Some(retirement::Retirement::new()?);

        let path_buf = path.to_path_buf();
        let stop_decode = Arc::new(AtomicBool::new(false));
        let restart_clocked_decode = Arc::new(AtomicBool::new(false));
        let playback_target_us = Arc::new(AtomicI64::new(0));
        let channel_decode = Arc::new(channel_decode);
        if let Some(options) = clocked {
            let clocked_frames = Arc::new(Mutex::new(ClockedFrameState::default()));
            let thread_playback_target_us = Arc::clone(&playback_target_us);
            let thread_stop_decode = Arc::clone(&stop_decode);
            let thread_restart_decode = Arc::clone(&restart_clocked_decode);
            let thread_clocked_frames = Arc::clone(&clocked_frames);
            let path = path_buf.clone();

            let decode_thread = std::thread::Builder::new()
                .name("bmz-video-decode".to_string())
                .spawn(move || {
                    let result = decode_video_following_playback_time(
                        &path,
                        Arc::clone(&thread_clocked_frames),
                        thread_playback_target_us,
                        thread_stop_decode,
                        thread_restart_decode,
                        options,
                    );
                    if let Err(e) = result {
                        finish_clocked_frames(&thread_clocked_frames, DecodeStatus::Failed);
                        tracing::warn!(path = %path.display(), error = %e, "video decode thread error");
                    } else {
                        finish_clocked_frames(&thread_clocked_frames, DecodeStatus::Finished);
                    }
                })?;

            return Ok(Self {
                path: path_buf,
                follow_playback_time: true,
                receiver: None,
                clocked_frames: Some(clocked_frames),
                pending: VecDeque::new(),
                current: None,
                status: DecodeStatus::Running,
                playback_target_us,
                channel_decode,
                stop_decode,
                restart_clocked_decode,
                decode_thread: Some(decode_thread),
                retirement,
            });
        }

        let (sender, receiver) = sync_channel(4);
        let thread_stop_decode = Arc::clone(&stop_decode);
        let thread_playback_target_us = Arc::clone(&playback_target_us);
        let thread_channel_decode = Arc::clone(&channel_decode);
        let path = path_buf.clone();
        let decode_thread =
            std::thread::Builder::new().name("bmz-video-decode".to_string()).spawn(move || {
                if let Err(e) = decode_video_restartable(
                    &path,
                    sender,
                    thread_stop_decode,
                    thread_channel_decode,
                    thread_playback_target_us,
                ) {
                    tracing::warn!(path = %path.display(), error = %e, "video decode thread error");
                }
            })?;

        Ok(Self {
            path: path_buf,
            follow_playback_time: false,
            receiver: Some(receiver),
            clocked_frames: None,
            pending: VecDeque::new(),
            current: None,
            status: DecodeStatus::Running,
            playback_target_us,
            channel_decode,
            stop_decode,
            restart_clocked_decode,
            decode_thread: Some(decode_thread),
            retirement,
        })
    }

    /// Seek to the start and begin decoding from the first frame again.
    ///
    /// Keeps the decode thread and ffmpeg input open (beatoraja `stop`/`play` style).
    /// Wake the worker even when the playback target is already zero.
    pub fn restart(&mut self) {
        self.restart_at(0);
    }

    /// Seek directly to the keyframe at or before `video_offset_us`, then decode forward.
    ///
    /// Channel mode uses FFmpeg seek on the existing input. Clocked mode keeps its existing
    /// rewind-and-rebase behavior because it is used by looping skin movie sources.
    pub fn restart_at(&mut self, video_offset_us: i64) {
        let video_offset_us = video_offset_us.max(0);
        if self.follow_playback_time {
            self.restart_clocked(video_offset_us);
            self.wake_decoder();
            return;
        }
        self.channel_decode.recycle(self.current.take());
        for frame in self.pending.drain(..) {
            self.channel_decode.recycle(Some(frame));
        }
        // Only EOF leaves a channel worker waiting for another seek. Once
        // disconnected it cannot decode another frame, even after a restart.
        if self.status != DecodeStatus::Failed {
            self.status = DecodeStatus::Running;
        }
        self.playback_target_us.store(video_offset_us, Ordering::Release);

        if let Some(receiver) = self.receiver.as_ref() {
            loop {
                match receiver.try_recv() {
                    Ok(queued) => self.channel_decode.recycle(queued.frame),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        // The worker may have exited since the last poll.
                        self.status = DecodeStatus::Failed;
                        return;
                    }
                }
            }
        }
        // A blocked sender can still publish an old frame after the drain.
        // Its generation lets the receiver discard it after the restart.
        self.channel_decode.restart_at(video_offset_us);
        self.wake_decoder();
    }

    fn wake_decoder(&self) {
        if let Some(handle) = &self.decode_thread {
            handle.thread().unpark();
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Apply a new canvas size to subsequent channel frames without seeking.
    /// Previously queued frames remain usable during a resize.
    pub fn set_playback_canvas_size(&mut self, size: [u32; 2]) {
        self.channel_decode.set_canvas_size(size);
    }

    /// Offline selection waits for the first future PTS or EOF, so decode speed
    /// cannot affect the selected picture. Use `open`, not the live clock mode.
    pub fn frame_at_blocking(&mut self, video_offset_us: i64) -> Result<Option<&DecodedFrame>> {
        self.frame_at_blocking_with_change(video_offset_us).map(|(frame, _)| frame)
    }

    /// Also reports whether offline selection advanced to a new picture on this call,
    /// so a caller keeping the previous picture can avoid a redundant upload.
    pub fn frame_at_blocking_with_change(
        &mut self,
        video_offset_us: i64,
    ) -> Result<(Option<&DecodedFrame>, bool)> {
        anyhow::ensure!(!self.follow_playback_time, "offline selection requires channel mode");
        let mut changed = false;
        while self.pending.front().is_some_and(|f| f.pts_us <= video_offset_us) {
            self.channel_decode.recycle(self.current.take());
            self.current = self.pending.pop_front();
            changed = true;
        }
        while self.pending.is_empty() && self.status == DecodeStatus::Running {
            self.wake_decoder();
            let receiver = self.receiver.as_ref().expect("channel decoder");
            match receiver.recv() {
                Ok(queued) if queued.generation != self.channel_decode.generation() => {
                    self.channel_decode.recycle(queued.frame);
                }
                Ok(ChannelMessage { frame: Some(frame), .. })
                    if frame.pts_us <= video_offset_us =>
                {
                    self.channel_decode.recycle(self.current.replace(frame));
                    changed = true;
                }
                Ok(ChannelMessage { frame: Some(frame), .. }) => self.pending.push_back(frame),
                Ok(ChannelMessage { frame: None, .. }) => self.status = DecodeStatus::Finished,
                Err(_) => self.status = DecodeStatus::Failed,
            }
        }
        anyhow::ensure!(
            self.status != DecodeStatus::Failed,
            "video decoder failed: {}",
            self.path.display()
        );
        Ok((self.current.as_ref(), changed))
    }

    /// チャンネルをdrainして `video_offset_us` 以下の最新フレームを返す。
    pub fn poll_frame(&mut self, video_offset_us: i64) -> Option<&DecodedFrame> {
        if self.follow_playback_time {
            // Only the caller writes the playback target. It can see a
            // scene reset even if the decoder never saw the previous tick.
            let previous = self.playback_target_us.load(Ordering::Relaxed);
            if clocked_playback_target_rewound(video_offset_us, previous) {
                self.restart_clocked(video_offset_us);
            } else {
                self.playback_target_us.store(video_offset_us, Ordering::Release);
            }
            self.wake_decoder();
            return self.poll_clocked_frame();
        }

        self.playback_target_us.store(video_offset_us, Ordering::Release);
        let Some(receiver) = self.receiver.as_ref() else {
            return self.current.as_ref();
        };

        // video_offset_us 以下の pending frame は最新候補だけへ畳み込む。
        // 通常は future frame を 1 枚だけ pending に置くが、旧状態や test helper が
        // 複数枚を持っていても presentation order のまま安全に compact する。
        let mut latest_due = None;
        while self.pending.front().is_some_and(|frame| frame.pts_us <= video_offset_us) {
            self.channel_decode.recycle(latest_due.take());
            latest_due = self.pending.pop_front();
        }

        // future frame がすでに pending にある間は receiver を drain しない。
        // 最初の future frame を受信した時点でも止め、残りを bounded channel 側に
        // 留める。ここで全件を pending へ移すと sync_channel(4) の backpressure が
        // 実質解除され、高解像度動画の RGBA frame を動画末尾まで先読みしてしまう。
        if self.pending.is_empty() && self.status == DecodeStatus::Running {
            let decode_generation = self.channel_decode.generation();
            loop {
                match receiver.try_recv() {
                    Ok(queued) if queued.generation != decode_generation => {
                        self.channel_decode.recycle(queued.frame);
                    }
                    Ok(ChannelMessage { frame: Some(frame), .. })
                        if frame.pts_us <= video_offset_us =>
                    {
                        self.channel_decode.recycle(latest_due.replace(frame));
                    }
                    Ok(ChannelMessage { frame: Some(frame), .. }) => {
                        self.pending.push_back(frame);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Ok(ChannelMessage { frame: None, .. }) => {
                        self.status = DecodeStatus::Finished;
                        break;
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.status = DecodeStatus::Failed;
                        break;
                    }
                }
            }
        }

        if let Some(frame) = latest_due {
            self.channel_decode.recycle(self.current.replace(frame));
        }

        // Publish returned buffers before waking a decoder parked on a full channel.
        self.wake_decoder();

        self.current.as_ref()
    }

    fn restart_clocked(&mut self, video_offset_us: i64) {
        let Some(frames) = self.clocked_frames.as_ref() else { return };
        let Ok(mut state) = frames.lock() else {
            self.status = DecodeStatus::Failed;
            return;
        };
        // A terminated worker cannot restart. Preserve its result even
        // when it finished or failed just before the request.
        self.status = state.status;
        if self.status != DecodeStatus::Running {
            return;
        }
        self.playback_target_us.store(video_offset_us, Ordering::Release);
        self.restart_clocked_decode.store(true, Ordering::Release);
        for previous in self.current.take().into_iter().chain(state.frame.take()) {
            recycle_clocked_rgba(&mut state, previous.pixels);
        }
    }

    fn poll_clocked_frame(&mut self) -> Option<&DecodedFrame> {
        let Some(frames) = self.clocked_frames.as_ref() else {
            return self.current.as_ref();
        };
        let Ok(mut state) = frames.lock() else {
            self.status = DecodeStatus::Failed;
            return self.current.as_ref();
        };
        if let Some(frame) = state.frame.take()
            && let Some(previous) = self.current.replace(frame)
        {
            recycle_clocked_rgba(&mut state, previous.pixels);
        }
        self.status = state.status;
        self.current.as_ref()
    }

    pub fn is_finished(&self) -> bool {
        self.status != DecodeStatus::Running && self.pending.is_empty()
    }

    /// True once a frame request or restart has observed a worker failure.
    pub fn has_failed(&self) -> bool {
        self.status == DecodeStatus::Failed
    }
}

impl Drop for VideoBgaDecoder {
    fn drop(&mut self) {
        self.stop_decode.store(true, Ordering::Release);
        self.wake_decoder();
        if let Some(retirement) = self.retirement.take() {
            retirement.retire(self);
            return;
        }
        // Test-only synthetic decoders do not need admission/retirement.
        drop(self.receiver.take());
        if let Some(handle) = self.decode_thread.take()
            && handle.join().is_err()
        {
            tracing::warn!("video decode thread panicked before join");
        }
    }
}

pub fn decode_first_frame(path: &Path) -> Result<DecodedFrame> {
    bmz_ffmpeg::ensure_init().map_err(|e| anyhow::anyhow!(e))?;

    let mut ictx = open_input(path)?;
    let selected = select_video_stream(&ictx)?;
    let mut decoder = open_video_decoder(&selected)?;
    let mut decoded = ffmpeg_next::frame::Video::empty();
    let mut timestamp_normalizer = VideoTimestampNormalizer::default();

    for (stream, packet) in ictx.packets() {
        if stream.index() != selected.index {
            continue;
        }
        decoder.send_packet(&packet)?;
        match decoder.receive_frame(&mut decoded) {
            Ok(()) => {
                let pts_us = timestamp_normalizer.frame_pts_us(
                    &decoded,
                    selected.time_base_num,
                    selected.time_base_den,
                );
                return rgba_frame_from_video(&decoded, pts_us);
            }
            Err(ffmpeg_next::Error::Other { errno: ffmpeg_next::error::EAGAIN }) => {}
            Err(ffmpeg_next::Error::Eof) => {
                return Err(anyhow::anyhow!("video ended before first frame"));
            }
            Err(e) => return Err(e.into()),
        }
    }

    decoder.send_eof()?;
    match decoder.receive_frame(&mut decoded) {
        Ok(()) => {
            let pts_us = timestamp_normalizer.frame_pts_us(
                &decoded,
                selected.time_base_num,
                selected.time_base_den,
            );
            rgba_frame_from_video(&decoded, pts_us)
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelDecodePassEnd {
    Stop,
    Restart,
    Eof,
}

#[derive(Debug, Clone, Copy)]
struct ChannelDecodePassStart<'a> {
    generation: u64,
    direct_seeked: bool,
    path: &'a Path,
}

struct ChannelFrameCatchUp<T> {
    published_any: bool,
    last_skipped: Option<T>,
}

impl<T> Default for ChannelFrameCatchUp<T> {
    fn default() -> Self {
        Self { published_any: false, last_skipped: None }
    }
}

impl<T> ChannelFrameCatchUp<T> {
    fn should_skip(&self, pts_us: i64, playback_target_us: i64) -> bool {
        self.published_any && should_skip_frame_conversion(pts_us, playback_target_us)
    }

    fn record_skipped(&mut self, frame: T) {
        self.last_skipped = Some(frame);
    }

    fn record_published(&mut self) {
        self.published_any = true;
        self.last_skipped = None;
    }

    fn take_last_skipped(&mut self) -> Option<T> {
        self.last_skipped.take()
    }
}

#[path = "decode/channel.rs"]
mod channel_decode;
#[path = "decode/clocked.rs"]
mod clocked_decode;
#[path = "decode/ffmpeg.rs"]
mod ffmpeg_decode;

use channel_decode::*;
use clocked_decode::*;
use ffmpeg_decode::*;

#[cfg(test)]
#[path = "decode/tests.rs"]
mod tests;
