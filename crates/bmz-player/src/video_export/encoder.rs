use crate::cli::{VideoCodec, VideoEncoder, VideoExportOptions};
use anyhow::{Context, Result, bail, ensure};
use bmz_render::renderer::{OffscreenReadback, ReadbackLayout, Renderer};
use std::{
    fmt,
    fs::{self, File, TryLockError},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[cfg(windows)]
mod nvenc;

#[derive(Debug)]
pub(super) struct DirectFailure(pub String);

impl fmt::Display for DirectFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DirectFailure {}

#[cfg(windows)]
const NVENC_DEFAULT_CQ: u8 = 20;

pub fn command(executable: &Path) -> Command {
    let mut cmd = Command::new(executable);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    cmd
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VideoEncoding {
    pub name: &'static str,
    backend: VideoEncoder,
}

fn candidates(codec: VideoCodec, requested: VideoEncoder) -> Vec<VideoEncoding> {
    use VideoCodec::*;
    use VideoEncoder::*;
    let backends: &[VideoEncoder] = if requested != Auto {
        std::slice::from_ref(&requested)
    } else if cfg!(target_os = "macos") {
        &[VideoToolbox, Software]
    } else if cfg!(target_os = "linux") {
        &[Nvenc, Qsv, Vaapi, Software]
    } else {
        &[Nvenc, Qsv, Amf, Software]
    };
    backends
        .iter()
        .copied()
        .flat_map(|backend| {
            let names: &[&str] = match (backend, codec) {
                (Software, H264) => &["libx264"],
                (Software, Hevc) => &["libx265"],
                (Software, Av1) => &["libsvtav1", "libaom-av1"],
                (Nvenc, H264) => &["h264_nvenc"],
                (Nvenc, Hevc) => &["hevc_nvenc"],
                (Nvenc, Av1) => &["av1_nvenc"],
                (Qsv, H264) => &["h264_qsv"],
                (Qsv, Hevc) => &["hevc_qsv"],
                (Qsv, Av1) => &["av1_qsv"],
                (Amf, H264) => &["h264_amf"],
                (Amf, Hevc) => &["hevc_amf"],
                (Amf, Av1) => &["av1_amf"],
                (VideoToolbox, H264) => &["h264_videotoolbox"],
                (VideoToolbox, Hevc) => &["hevc_videotoolbox"],
                (Vaapi, H264) => &["h264_vaapi"],
                (Vaapi, Hevc) => &["hevc_vaapi"],
                (Vaapi, Av1) => &["av1_vaapi"],
                (VideoToolbox, Av1) | (Auto, _) => &[],
            };
            names.iter().copied().map(move |name| VideoEncoding { name, backend })
        })
        .collect()
}

impl VideoEncoding {
    fn command(self, options: &VideoExportOptions) -> Command {
        let mut command = command(&options.ffmpeg);
        if self.backend == VideoEncoder::Vaapi {
            command.args(["-init_hw_device", "vaapi=video", "-filter_hw_device", "video"]);
        }
        command
    }

    fn output_args(self, command: &mut Command, options: &VideoExportOptions) {
        self.default_output_args(command, options);
        command.args(&options.ffmpeg_video_args);
    }

    fn default_output_args(self, command: &mut Command, options: &VideoExportOptions) {
        command.args(["-an", "-c:v", self.name, "-fps_mode", "passthrough"]);
        match self.backend {
            VideoEncoder::Software => {
                command.args(["-pix_fmt", "yuv420p"]);
            }
            VideoEncoder::Vaapi => {
                command.args(["-vf", "format=nv12,hwupload"]);
            }
            VideoEncoder::VideoToolbox => {
                command.args(["-pix_fmt", "nv12", "-allow_sw", "0"]);
            }
            _ => {
                command.args(["-pix_fmt", "nv12"]);
            }
        }
        match self.name {
            "libx264" => {
                command.args(["-preset", "medium"]);
            }
            "libx265" => {
                command.args(["-preset", "fast"]);
            }
            "libsvtav1" => {
                command.args(["-preset", "8"]);
            }
            "libaom-av1" => {
                command.args(["-cpu-used", "6"]);
            }
            _ => {}
        }
        #[cfg(windows)]
        if matches!(self.name, "h264_nvenc" | "hevc_nvenc") {
            command.args([
                "-preset",
                "p4",
                "-tune",
                "hq",
                "-rc",
                "vbr",
                "-g",
                "250",
                "-bf",
                "0",
                "-rc-lookahead",
                "0",
                "-multipass",
                "disabled",
                "-profile:v",
                if options.codec == VideoCodec::H264 { "high" } else { "main" },
            ]);
            if let Some(bitrate) = options.bitrate_kbps {
                command.args([
                    "-b:v",
                    &format!("{bitrate}k"),
                    "-maxrate",
                    &format!("{bitrate}k"),
                    "-bufsize",
                    &format!("{}k", u64::from(bitrate) * 2),
                ]);
            } else {
                command.args(["-b:v", "0", "-cq", &NVENC_DEFAULT_CQ.to_string()]);
            }
            return;
        }
        if let Some(bitrate) = options.bitrate_kbps {
            command.arg("-b:v").arg(format!("{bitrate}k"));
        } else if self.backend == VideoEncoder::Software {
            let crf = match options.codec {
                VideoCodec::H264 => "18",
                VideoCodec::Hevc => "23",
                VideoCodec::Av1 => "30",
            };
            command.args(["-crf", crf]);
            if self.name == "libaom-av1" {
                command.args(["-b:v", "0"]);
            }
        }
    }
}

struct ProbeProcess {
    child: Child,
    output: File,
}

impl ProbeProcess {
    fn spawn(command: &mut Command, directory: &Path, capture_errors: bool) -> Result<Self> {
        // Use a file so the probe can wait for cancellation without blocking on a pipe.
        let output =
            tempfile::tempfile_in(directory).context("cannot create FFmpeg probe output file")?;
        command.stdin(Stdio::null()).stdout(output.try_clone()?);
        command.stderr(if capture_errors {
            Stdio::from(output.try_clone()?)
        } else {
            Stdio::null()
        });
        let child = command.spawn().context(
            "cannot run FFmpeg; install FFmpeg with the selected video encoder and AAC or specify --ffmpeg PATH",
        )?;
        Ok(Self { child, output })
    }

    fn output(mut self, cancelled: &AtomicBool) -> Result<(ExitStatus, String)> {
        loop {
            ensure!(!cancelled.load(Ordering::Acquire), "FFmpeg discovery cancelled");
            if let Some(status) = self.child.try_wait()? {
                self.output.rewind()?;
                let mut bytes = Vec::new();
                self.output.read_to_end(&mut bytes)?;
                return Ok((status, String::from_utf8_lossy(&bytes).into_owned()));
            }
            std::thread::park_timeout(Duration::from_millis(5));
        }
    }
}

impl Drop for ProbeProcess {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn discover_ffmpeg(
    options: &VideoExportOptions,
    directory: &Path,
    cancelled: &AtomicBool,
) -> Result<(String, String)> {
    ensure!(!cancelled.load(Ordering::Acquire), "FFmpeg discovery cancelled");
    // Each FFmpeg start takes about 0.1 s on Windows, so both queries run at once.
    let start =
        |argument| ProbeProcess::spawn(command(&options.ffmpeg).arg(argument), directory, false);
    let encoders = start("-encoders")?;
    let version = start("-version")?;
    let (status, encoders) = encoders.output(cancelled)?;
    let (_, version) = version.output(cancelled)?;
    ensure!(status.success(), "FFmpeg encoder discovery failed");
    ensure!(encoder_listed(&encoders, "aac"), "FFmpeg AAC encoder is not available");
    let version = version.lines().next().unwrap_or_default().to_owned();
    Ok((version, encoders))
}

/// FFmpeg discovery and the output probes overlap GPU device setup.
pub(super) struct EncoderProbe {
    cancelled: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<Result<ProbeResult>>>,
}

struct ProbeResult {
    version: String,
    readback: Option<VideoEncoding>,
}

impl EncoderProbe {
    pub fn start(options: &VideoExportOptions, output: &Path, allow_direct: bool) -> Result<Self> {
        let options = options.clone();
        let directory = output_parent(output).to_owned();
        let probe_readback = !(cfg!(windows) && allow_direct);
        Self::spawn(move |cancelled| {
            let (version, encoders) = discover_ffmpeg(&options, &directory, cancelled)?;
            if !options.ffmpeg_mux_args.is_empty() {
                probe_mp4_muxer(&options, &directory, cancelled)?;
            }
            let readback = probe_readback
                .then(|| probe_readback_encoder(&options, &directory, &encoders, cancelled))
                .transpose()?;
            Ok(ProbeResult { version, readback })
        })
    }

    fn spawn(
        work: impl FnOnce(&AtomicBool) -> Result<ProbeResult> + Send + 'static,
    ) -> Result<Self> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let thread = std::thread::Builder::new()
            .name("bmz-export-ffmpeg-probe".into())
            .spawn(move || work(&worker_cancelled))
            .context("could not start FFmpeg discovery")?;
        Ok(Self { cancelled, thread: Some(thread) })
    }

    fn finish(mut self) -> Result<ProbeResult> {
        self.thread
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("FFmpeg discovery panicked"))?
    }
}

impl Drop for EncoderProbe {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.cancelled.store(true, Ordering::Release);
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn encoder_listed(encoders: &str, name: &str) -> bool {
    encoders.lines().any(|line| line.split_whitespace().nth(1) == Some(name))
}

fn mp4_mux_options(command: &mut Command, options: &VideoExportOptions) {
    command.args(["-movflags", "+faststart"]).args(&options.ffmpeg_mux_args);
}

fn pcm_input(command: &mut Command, input: impl AsRef<std::ffi::OsStr>) {
    command.args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i"]).arg(input);
}

fn probe_mp4_muxer(
    options: &VideoExportOptions,
    directory: &Path,
    cancelled: &AtomicBool,
) -> Result<()> {
    ensure!(!cancelled.load(Ordering::Acquire), "FFmpeg MP4 probe cancelled");
    let work =
        tempfile::tempdir_in(directory).context("could not create FFmpeg MP4 probe directory")?;
    // The extra options apply to the container. AAC exercises the real muxer
    // without requiring a video encoder or using an NVENC session.
    let pcm = work.path().join("probe.f32");
    fs::write(&pcm, [0; 2 * 4 * 2048]).context("could not write FFmpeg MP4 probe audio")?;
    let mut probe = command(&options.ffmpeg);
    pcm_input(&mut probe, &pcm);
    probe.args(["-c:a", "aac"]);
    mp4_mux_options(&mut probe, options);
    let (status, error) =
        ProbeProcess::spawn(probe.arg(work.path().join("probe.mp4")), directory, true)?
            .output(cancelled)?;
    ensure!(status.success(), "FFmpeg MP4 options probe failed: {}", error.trim());
    Ok(())
}

fn probe_readback_encoder(
    options: &VideoExportOptions,
    directory: &Path,
    encoders: &str,
    cancelled: &AtomicBool,
) -> Result<VideoEncoding> {
    let candidates = candidates(options.codec, options.encoder);
    ensure!(!candidates.is_empty(), "{:?} does not support {:?}", options.encoder, options.codec);
    let mut errors = Vec::new();
    for encoding in candidates {
        ensure!(!cancelled.load(Ordering::Acquire), "FFmpeg discovery cancelled");
        if !encoder_listed(encoders, encoding.name) {
            errors.push(format!("{}: missing from FFmpeg", encoding.name));
            continue;
        }
        // Listing an encoder only verifies the FFmpeg build. Test the codec,
        // device, pixel format and requested dimensions before rendering.
        let mut probe = encoding.command(options);
        let custom = !options.ffmpeg_video_args.is_empty();
        if custom {
            probe.args(["-loglevel", "warning"]);
        }
        probe.args(["-f", "lavfi", "-i"]).arg(format!(
            "color=size={}x{}:rate={},format=rgba",
            options.width,
            options.height,
            options.fps.ffmpeg(),
        ));
        encoding.output_args(&mut probe, options);
        let process = ProbeProcess::spawn(
            probe.args(["-frames:v", "1", "-f", "null", "-"]),
            directory,
            true,
        )?;
        let (status, error) = process.output(cancelled)?;
        // FFmpeg may exit successfully after ignoring an option for this encoder.
        if status.success() && !(custom && error.contains("has not been used for any stream")) {
            return Ok(encoding);
        }
        errors.push(format!("{}: {}", encoding.name, error.trim()));
    }
    bail!("No working {:?} encoder:\n{}", options.codec, errors.join("\n"))
}

/// Frames the GPU can copy while FFmpeg consumes earlier ones.
const READBACK_SLOTS: usize = 3;
/// Copied frames that can wait for FFmpeg before rendering waits.
const QUEUED_FRAMES: usize = 2;

struct ReadbackEncoder {
    child: Option<Child>,
    writer: Option<PipeWriter>,
    log: PathBuf,
    slots: Vec<OffscreenReadback>,
    /// The slot to fill next. It holds the oldest pending frame when every slot is busy.
    next: usize,
}

impl ReadbackEncoder {
    fn new(
        options: &VideoExportOptions,
        encoding: VideoEncoding,
        mut allocate_readback: impl FnMut() -> Result<OffscreenReadback>,
        directory: &Path,
    ) -> Result<Self> {
        let mut slots = vec![allocate_readback()?];
        let layout = slots[0].layout();
        while slots.len() < READBACK_SLOTS {
            match allocate_readback() {
                Ok(slot) if slot.layout() == layout => slots.push(slot),
                Ok(_) => break,
                Err(error) => {
                    tracing::warn!(%error, slots = slots.len(), "using fewer video readback buffers");
                    break;
                }
            }
        }
        let log = directory.join("ffmpeg.log");
        let mut command = encoding.command(options);
        command
            .args(["-f", "rawvideo", "-pixel_format", pixel_format(layout), "-video_size"])
            .arg(format!("{}x{}", options.width, options.height))
            .args(["-framerate", &options.fps.ffmpeg(), "-i", "pipe:0"]);
        encoding.output_args(&mut command, options);
        let mut child = command
            .arg(directory.join("video.mp4"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(File::create(&log)?)
            .spawn()?;
        let stdin = child.stdin.take().context("FFmpeg stdin is piped")?;
        let mut encoder = Self { child: Some(child), writer: None, log, slots, next: 0 };
        encoder.writer = Some(PipeWriter::spawn(stdin, "bmz-export-video-writer", QUEUED_FRAMES)?);
        Ok(encoder)
    }

    fn capture(&mut self) -> Result<()> {
        let slot = self.next;
        if self.slots[slot].is_pending() {
            self.write_frame(slot)?;
        }
        self.slots[slot].enqueue()?;
        self.next = (slot + 1) % self.slots.len();
        Ok(())
    }

    fn write_frame(&mut self, slot: usize) -> Result<()> {
        let writer = self.writer.as_mut().context("encoder closed")?;
        let mut frame = writer.buffer();
        self.slots[slot].read_into(&mut frame)?;
        if writer.send(frame) {
            return Ok(());
        }
        let error = writer.finish().err().map_or_else(String::new, |error| error.to_string());
        bail!(
            "video encoding failed ({error}): {}",
            fs::read_to_string(&self.log).unwrap_or_default()
        )
    }

    fn finish(&mut self) -> Result<()> {
        // Pending frames are written in the order they were captured.
        for offset in 0..self.slots.len() {
            let slot = (self.next + offset) % self.slots.len();
            if self.slots[slot].is_pending() {
                self.write_frame(slot)?;
            }
        }
        if let Some(mut writer) = self.writer.take() {
            writer.finish().with_context(|| {
                format!(
                    "video encoding failed: {}",
                    fs::read_to_string(&self.log).unwrap_or_default()
                )
            })?;
        }
        let status = self.child.as_mut().context("encoder missing")?.wait()?;
        self.child = None;
        ensure!(
            status.success(),
            "FFmpeg video encoding failed: {}",
            fs::read_to_string(&self.log).unwrap_or_default()
        );
        Ok(())
    }
}

impl Drop for ReadbackEncoder {
    fn drop(&mut self) {
        if let Some(writer) = &mut self.writer {
            writer.close();
        }
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        // The writer stops once FFmpeg's pipe closes.
        if let Some(mut writer) = self.writer.take() {
            let _ = writer.finish();
        }
    }
}

fn pixel_format(layout: ReadbackLayout) -> &'static str {
    match layout {
        ReadbackLayout::Rgba => "rgba",
        ReadbackLayout::Nv12 => "nv12",
    }
}

/// Writes chunks to an FFmpeg pipe on its own thread, so rendering continues
/// while FFmpeg encodes the previous chunks.
struct PipeWriter {
    frames: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    spare: std::sync::mpsc::Receiver<Vec<u8>>,
    thread: Option<std::thread::JoinHandle<std::io::Result<()>>>,
}

impl PipeWriter {
    fn spawn(mut stdin: ChildStdin, name: &str, depth: usize) -> Result<Self> {
        let (frames, queued) = std::sync::mpsc::sync_channel::<Vec<u8>>(depth);
        let (returned, spare) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                for frame in queued {
                    stdin.write_all(&frame)?;
                    let _ = returned.send(frame);
                }
                // Dropping stdin tells FFmpeg that the last chunk was sent.
                Ok(())
            })
            .context("could not start an FFmpeg pipe writer")?;
        Ok(Self { frames: Some(frames), spare, thread: Some(thread) })
    }

    /// A buffer returned by the writer, or a new one while the pipeline fills.
    fn buffer(&self) -> Vec<u8> {
        self.spare.try_recv().unwrap_or_default()
    }

    /// False when the writer stopped. [`Self::finish`] reports why.
    fn send(&self, frame: Vec<u8>) -> bool {
        self.frames.as_ref().is_some_and(|frames| frames.send(frame).is_ok())
    }

    fn close(&mut self) {
        self.frames = None;
    }

    fn finish(&mut self) -> std::io::Result<()> {
        self.close();
        match self.thread.take() {
            Some(thread) => thread
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("FFmpeg pipe writer panicked"))),
            None => Ok(()),
        }
    }
}

enum FrameSink {
    Readback(Box<ReadbackEncoder>),
    #[cfg(windows)]
    Dx12(Box<nvenc::Dx12Nvenc>),
}

/// Encodes the mixed PCM to AAC while frames render, so muxing only copies streams.
struct AudioEncoder {
    child: Option<Child>,
    writer: Option<PipeWriter>,
    log: PathBuf,
}

impl AudioEncoder {
    /// About one second of 60 fps frames can wait before mixing waits for FFmpeg.
    const QUEUED_CHUNKS: usize = 64;

    fn new(options: &VideoExportOptions, directory: &Path) -> Result<Self> {
        let log = directory.join("audio.log");
        let mut command = command(&options.ffmpeg);
        pcm_input(&mut command, "pipe:0");
        let mut child = command
            .args(["-c:a", "aac", "-b:a", "320k"])
            .args(&options.ffmpeg_audio_args)
            .arg(directory.join("audio.m4a"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(File::create(&log)?)
            .spawn()
            .context("could not start the FFmpeg audio encoder")?;
        let stdin = child.stdin.take().context("FFmpeg stdin is piped")?;
        let mut encoder = Self { child: Some(child), writer: None, log };
        encoder.writer =
            Some(PipeWriter::spawn(stdin, "bmz-export-audio-writer", Self::QUEUED_CHUNKS)?);
        Ok(encoder)
    }

    fn write(&mut self, pcm: &[f32]) -> Result<()> {
        let writer = self.writer.as_mut().context("audio closed")?;
        let mut bytes = writer.buffer();
        bytes.clear();
        bytes.reserve(pcm.len() * 4);
        for sample in pcm {
            ensure!(sample.is_finite(), "non-finite mixed audio sample");
            bytes.extend_from_slice(&sample.clamp(-1.0, 1.0).to_le_bytes());
        }
        if writer.send(bytes) {
            return Ok(());
        }
        let error = writer.finish().err().map_or_else(String::new, |error| error.to_string());
        bail!(
            "audio encoding failed ({error}): {}",
            fs::read_to_string(&self.log).unwrap_or_default()
        )
    }

    fn finish(&mut self) -> Result<()> {
        if let Some(mut writer) = self.writer.take() {
            writer.finish().with_context(|| {
                format!(
                    "audio encoding failed: {}",
                    fs::read_to_string(&self.log).unwrap_or_default()
                )
            })?;
        }
        let status = self.child.as_mut().context("audio encoder missing")?.wait()?;
        self.child = None;
        ensure!(
            status.success(),
            "FFmpeg audio encoding failed: {}",
            fs::read_to_string(&self.log).unwrap_or_default()
        );
        Ok(())
    }
}

impl Drop for AudioEncoder {
    fn drop(&mut self) {
        if let Some(writer) = &mut self.writer {
            writer.close();
        }
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(mut writer) = self.writer.take() {
            let _ = writer.finish();
        }
    }
}

pub(super) struct Encoder {
    directory: PathBuf,
    video: Option<FrameSink>,
    audio: Option<AudioEncoder>,
}

fn output_parent(output: &Path) -> &Path {
    output.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

impl Encoder {
    pub(super) fn new(
        options: &VideoExportOptions,
        output: &Path,
        renderer: &Renderer,
        probe: EncoderProbe,
    ) -> Result<(Self, String, VideoEncoding)> {
        let ProbeResult { version, readback } = probe.finish()?;
        let parent = output_parent(output);
        let directory = parent.join(format!(".bmz-export-{}", super::random_id()?));
        fs::create_dir(&directory).context("cannot create export temporary directory")?;
        let mut encoder = Self { directory, video: None, audio: None };
        encoder.audio = Some(AudioEncoder::new(options, &encoder.directory)?);
        #[cfg(windows)]
        if readback.is_none() {
            let frame = renderer
                .nvidia_dx12_offscreen()
                .ok_or_else(|| DirectFailure("NVIDIA DX12 render target unavailable".into()))?;
            let encoding = candidates(options.codec, VideoEncoder::Nvenc)[0];
            let direct =
                nvenc::Dx12Nvenc::new(frame, options, &encoder.directory.join("video.bitstream"))
                    .map_err(|error| DirectFailure(format!("{error:#}")))?;
            encoder.video = Some(FrameSink::Dx12(Box::new(direct)));
            return Ok((encoder, version, encoding));
        }
        let encoding = readback.context("readback encoder was not probed")?;
        // NV12 conversion on the GPU reduces the readback to 1.5 bytes per pixel and
        // removes FFmpeg's RGB conversion. RGBA remains for comparisons and odd sizes.
        let nv12 = renderer.supports_nv12_readback()
            && std::env::var_os("BMZ_VIDEO_EXPORT_RGBA_READBACK").as_deref()
                != Some(std::ffi::OsStr::new("1"));
        encoder.video = Some(FrameSink::Readback(Box::new(ReadbackEncoder::new(
            options,
            encoding,
            || {
                if nv12 {
                    renderer.offscreen_readback_nv12().or_else(|error| {
                        tracing::warn!(%error, "using RGBA video readback");
                        renderer.offscreen_readback()
                    })
                } else {
                    renderer.offscreen_readback()
                }
            },
            &encoder.directory,
        )?)));
        Ok((encoder, version, encoding))
    }

    /// Pixels sent to FFmpeg by the readback transport.
    pub fn readback_pixel_format(&self) -> Option<&'static str> {
        match self.video.as_ref()? {
            FrameSink::Readback(encoder) => Some(pixel_format(encoder.slots[0].layout())),
            #[cfg(windows)]
            FrameSink::Dx12(_) => None,
        }
    }

    pub fn transport(&self) -> &'static str {
        match self.video.as_ref().expect("video encoder initialized") {
            FrameSink::Readback(_) => "readback",
            #[cfg(windows)]
            FrameSink::Dx12(_) => "dx12_nvenc",
        }
    }

    pub fn capture(&mut self) -> Result<()> {
        match self.video.as_mut().context("video encoder closed")? {
            FrameSink::Readback(encoder) => encoder.capture(),
            #[cfg(windows)]
            FrameSink::Dx12(encoder) => encoder.capture(),
        }
    }

    pub fn audio(&mut self, pcm: &[f32]) -> Result<()> {
        self.audio.as_mut().context("audio closed")?.write(pcm)
    }

    pub fn finish(
        &mut self,
        options: &VideoExportOptions,
        output: &Path,
        metadata: Option<&serde_json::Value>,
    ) -> Result<()> {
        // FFmpeg encoded the audio during rendering. This waits for its last frames.
        if let Some(mut audio) = self.audio.take() {
            audio.finish()?;
        }
        let mut muxer = command(&options.ffmpeg);
        let direct = self.transport() == "dx12_nvenc";
        match self.video.take().context("video encoder closed")? {
            FrameSink::Readback(mut encoder) => {
                encoder.finish()?;
                muxer.arg("-i").arg(self.directory.join("video.mp4"));
            }
            #[cfg(windows)]
            FrameSink::Dx12(mut encoder) => {
                encoder.finish()?;
                muxer
                    .args([
                        "-fflags",
                        "+genpts",
                        "-f",
                        if options.codec == VideoCodec::H264 { "h264" } else { "hevc" },
                        "-framerate",
                        &options.fps.ffmpeg(),
                        "-i",
                    ])
                    .arg(self.directory.join("video.bitstream"));
            }
        }
        muxer
            .arg("-i")
            .arg(self.directory.join("audio.m4a"))
            .args(["-map", "0:v:0", "-map", "1:a:0", "-c:v", "copy", "-c:a", "copy"]);
        if options.codec == VideoCodec::Hevc {
            muxer.args(["-tag:v", "hvc1"]);
        }
        if direct {
            // Each packet is one frame in display order. Rebuild its clock in the
            // demuxer's time base, then use an exact rational time scale in MP4.
            let rate = options.fps;
            let ticks = format!("{}/({}*TB)", rate.denominator, rate.numerator);
            muxer.args([
                "-bsf:v",
                &format!("setts=ts=round(N*{ticks}):duration=round({ticks})"),
                "-video_track_timescale",
                &rate.numerator.to_string(),
            ]);
        }
        let video = self.directory.join("complete.mp4");
        mp4_mux_options(&mut muxer, options);
        let muxed = muxer.arg(&video).output()?;
        if direct && !muxed.status.success() {
            return Err(DirectFailure(format!(
                "FFmpeg could not mux NVENC packets: {}",
                String::from_utf8_lossy(&muxed.stderr)
            ))
            .into());
        }
        ensure!(
            muxed.status.success(),
            "FFmpeg mux failed: {}",
            String::from_utf8_lossy(&muxed.stderr)
        );
        let staged_metadata = metadata
            .map(|metadata| -> Result<_> {
                let staged = self.directory.join("metadata.json");
                fs::write(&staged, serde_json::to_vec_pretty(metadata)?)?;
                Ok(staged)
            })
            .transpose()?;
        publish_export(&video, staged_metadata.as_deref(), output, options.overwrite)
    }
}

fn publish_export(
    video: &Path,
    metadata: Option<&Path>,
    output: &Path,
    overwrite: bool,
) -> Result<()> {
    ExportPublication::acquire(output, None)?.publish(video, metadata, overwrite)
}

pub(crate) struct ExportPublication<'a> {
    output: &'a Path,
    _lock: File,
}

impl<'a> ExportPublication<'a> {
    pub(crate) fn acquire(
        output: &'a Path,
        check_cancelled: Option<&dyn Fn() -> Result<()>>,
    ) -> Result<Self> {
        if let Some(check_cancelled) = check_cancelled {
            check_cancelled()?;
        }
        let lock = open_export_publication_lock(output)?;
        if let Some(check_cancelled) = check_cancelled {
            loop {
                check_cancelled()?;
                match lock.try_lock() {
                    Ok(()) => break,
                    Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(25)),
                    Err(TryLockError::Error(error)) => {
                        return Err(error).context("could not lock export publication");
                    }
                }
            }
        } else {
            lock.lock().context("could not lock export publication")?;
        }
        Ok(Self { output, _lock: lock })
    }

    pub(crate) fn publish(
        self,
        video: &Path,
        metadata: Option<&Path>,
        overwrite: bool,
    ) -> Result<()> {
        publish_locked(video, metadata, self.output, overwrite)
    }
}

fn publish_locked(
    video: &Path,
    metadata: Option<&Path>,
    output: &Path,
    overwrite: bool,
) -> Result<()> {
    let Some(metadata) = metadata else { return publish(video, output, overwrite) };
    let sidecar = output.with_extension("export.json");
    let backup = if overwrite {
        let parent =
            output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let directory =
            tempfile::Builder::new().prefix(".bmz-export-backup-").tempdir_in(parent)?;
        let previous = directory.path().join("previous.export.json");
        let backed_up = fs::hard_link(&sidecar, &previous).or_else(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Err(error)
            } else {
                fs::copy(&sidecar, &previous).map(|_| ())
            }
        });
        match backed_up {
            Ok(()) => Some(directory),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error).context("could not back up previous export metadata"),
        }
    } else {
        None
    };
    // A locked sidecar fails before touching the video. Restore the sidecar if the video fails.
    publish(metadata, &sidecar, overwrite).context("could not publish export metadata")?;
    if let Err(error) = publish(video, output, overwrite) {
        let restore = match &backup {
            Some(directory) => fs::rename(directory.path().join("previous.export.json"), &sidecar),
            None => fs::remove_file(&sidecar),
        };
        if let Err(restore_error) = restore {
            if let Some(directory) = backup {
                bail!(
                    "could not publish video ({error:#}) or restore metadata ({restore_error}). Previous metadata: {}",
                    directory.keep().join("previous.export.json").display()
                );
            }
            bail!("could not publish video ({error:#}) or remove new metadata ({restore_error})");
        }
        return Err(error).context("could not publish video");
    }
    Ok(())
}

#[cfg(not(unix))]
fn open_export_publication_lock(output: &Path) -> Result<File> {
    let parent = output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let locks = parent.join(".bmz-video-locks");
    fs::create_dir_all(&locks).context("could not create export publication lock directory")?;
    let name = output.file_name().context("export path has no file name")?;
    // Keep the file so waiting and future publishers lock the same file.
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(locks.join(name).with_extension("lck"))
        .context("could not open export publication lock")
}

#[cfg(unix)]
fn open_export_publication_lock(output: &Path) -> Result<File> {
    use std::ffi::OsString;
    use std::io::ErrorKind;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let parent = output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    // Reserve four bytes for the markers so the lock cannot be an MP4 or sidecar name.
    let mut name = OsString::from(".bv");
    name.push(output.file_stem().context("export path has no file stem")?);
    name.push("~");
    let path = parent.join(name);
    let mut options = File::options();
    options.read(true).write(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let lock = match options.open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let staged = tempfile::NamedTempFile::new_in(parent)?;
            // Install the lock with shared permissions in one step, even with a restrictive umask.
            staged.as_file().set_permissions(fs::Permissions::from_mode(0o666))?;
            match staged.persist_noclobber(&path) {
                Ok(file) => file,
                Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
                    options.open(&path).context("could not open export publication lock")?
                }
                Err(error) => {
                    return Err(error.error).context("could not install export publication lock");
                }
            }
        }
        Err(error) => return Err(error).context("could not open export publication lock"),
    };
    ensure!(lock.metadata()?.is_file(), "export publication lock is not a regular file");
    Ok(lock)
}

fn publish(source: &Path, destination: &Path, overwrite: bool) -> Result<()> {
    if overwrite {
        fs::rename(source, destination)?;
    } else {
        fs::hard_link(source, destination)
            .context("destination exists or cannot publish completed export")?;
    }
    Ok(())
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.video.take();
        self.audio.take();
        // This directory was uniquely created by this invocation; no user files are stored here.
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_encoder_probe_stops_its_children() {
        const LOCK: &str = "BMZ_TEST_ENCODER_PROBE_LOCK";
        if let Some(path) = std::env::var_os(LOCK).map(PathBuf::from) {
            let lock = File::create(&path).unwrap();
            lock.lock().unwrap();
            fs::write(path.with_extension("ready"), "").unwrap();
            std::thread::sleep(Duration::from_secs(10));
            return;
        }

        let root = tempfile::tempdir().unwrap();
        let locks = [root.path().join("encoders.lock"), root.path().join("version.lock")];
        let paths = locks.clone();
        let probe = EncoderProbe::spawn(move |cancelled| {
            let child = |path: &Path| {
                ProbeProcess::spawn(
                    Command::new(std::env::current_exe()?)
                        .args(["--exact", "video_export::encoder::tests::cancelling_encoder_probe_stops_its_children"])
                        .env(LOCK, path),
                    path.parent().unwrap(),
                    true,
                )
            };
            let first = child(&paths[0])?;
            let _second = child(&paths[1])?;
            first.output(cancelled)?;
            unreachable!("the probe must be cancelled while waiting for output");
        })
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !locks.iter().all(|path| path.with_extension("ready").exists()) {
            assert!(std::time::Instant::now() < deadline, "probe children did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        let started = std::time::Instant::now();
        drop(probe);
        assert!(started.elapsed() < Duration::from_secs(3));
        for path in locks {
            File::options().read(true).write(true).open(path).unwrap().try_lock().unwrap();
        }
    }

    #[test]
    fn failed_video_publication_removes_new_metadata() {
        let root = tempfile::tempdir().unwrap();
        let output = root.path().join("out.mp4");
        let staged_metadata = root.path().join("new.json");
        fs::write(&output, "old video").unwrap();
        fs::write(&staged_metadata, "new metadata").unwrap();

        let error =
            publish_export(&root.path().join("new.mp4"), Some(&staged_metadata), &output, false)
                .unwrap_err();

        assert_eq!(error.to_string(), "could not publish video");
        assert_eq!(fs::read_to_string(&output).unwrap(), "old video");
        assert!(!output.with_extension("export.json").exists());
    }

    #[cfg(windows)]
    #[test]
    fn metadata_free_export_can_publish_a_maximum_length_video_filename() {
        let root = tempfile::tempdir().unwrap();
        let output = root.path().join(format!("{}.mp4", "x".repeat(251)));
        let staged_video = root.path().join("new.mp4");
        fs::write(&staged_video, "new video").unwrap();

        publish_export(&staged_video, None, &output, false).unwrap();

        assert_eq!(fs::read_to_string(output).unwrap(), "new video");
    }

    #[cfg(unix)]
    #[test]
    fn publication_lock_ignores_unrelated_lock_files() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let output = root.path().join("out.mp4");
        let unrelated = output.with_extension("lck");
        let path = root.path().join(".bvout~");
        fs::write(&unrelated, "another application's lock").unwrap();
        fs::set_permissions(&unrelated, fs::Permissions::from_mode(0o444)).unwrap();
        let first = open_export_publication_lock(&output).unwrap();
        assert_eq!(first.metadata().unwrap().permissions().mode() & 0o777, 0o666);
        first.lock().unwrap();
        let second = open_export_publication_lock(&output).unwrap();
        assert!(matches!(second.try_lock(), Err(TryLockError::WouldBlock)));
        drop(first);
        second.try_lock().unwrap();
        assert!(path.is_file());
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "another application's lock");
    }

    #[cfg(windows)]
    #[test]
    fn locked_destination_preserves_the_previous_video_and_metadata() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

        let root = tempfile::tempdir().unwrap();
        let output = root.path().join("out.mp4");
        let sidecar = output.with_extension("export.json");
        let staged_video = root.path().join("new.mp4");
        let staged_metadata = root.path().join("new.json");
        fs::write(&output, "previous video").unwrap();
        fs::write(&sidecar, "previous metadata").unwrap();
        fs::write(&staged_video, "new video").unwrap();

        for locked in [&output, &sidecar] {
            fs::write(&staged_metadata, "new metadata").unwrap();
            let lock = File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(locked)
                .unwrap();
            assert!(publish_export(&staged_video, Some(&staged_metadata), &output, true).is_err());
            assert_eq!(fs::read_to_string(&output).unwrap(), "previous video");
            assert_eq!(fs::read_to_string(&sidecar).unwrap(), "previous metadata");
            assert!(root.path().read_dir().unwrap().all(|entry| {
                !entry.unwrap().file_name().to_string_lossy().starts_with(".bmz-export-backup-")
            }));
            drop(lock);
        }

        publish_export(&staged_video, Some(&staged_metadata), &output, true).unwrap();
        assert_eq!(fs::read_to_string(output).unwrap(), "new video");
        assert_eq!(fs::read_to_string(sidecar).unwrap(), "new metadata");
    }

    #[cfg(windows)]
    #[test]
    fn concurrent_exports_keep_the_successful_video_and_metadata_together() {
        use std::time::{Duration, Instant};

        const STAGING: &str = "BMZ_TEST_EXPORT_PUBLICATION_STAGING";
        if let Some(staged) = std::env::var_os(STAGING).map(PathBuf::from) {
            let overwrite = staged.ends_with("overwrite");
            let output = staged.parent().unwrap().join("out.mp4");
            fs::write(staged.join("ready"), "").unwrap();
            let result = publish_export(
                &staged.join("video"),
                Some(&staged.join("meta")),
                &output,
                overwrite,
            );
            match result {
                Ok(()) => {}
                Err(error) if !overwrite => assert!(
                    error.chain().any(|cause| cause
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists)),
                    "{error:#}"
                ),
                Err(error) => panic!("{error:#}"),
            }
            return;
        }

        let root = tempfile::tempdir().unwrap();
        let output = root.path().join("out.mp4");
        let sidecar = output.with_extension("export.json");
        let held = ExportPublication::acquire(&output, None).unwrap();
        let mut children = Vec::new();
        for name in ["no-overwrite", "overwrite"] {
            let staged = root.path().join(name);
            fs::create_dir(&staged).unwrap();
            fs::write(staged.join("video"), format!("{name} video")).unwrap();
            fs::write(staged.join("meta"), format!("{name} metadata")).unwrap();
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "video_export::encoder::tests::concurrent_exports_keep_the_successful_video_and_metadata_together",
                ])
                .env(STAGING, &staged)
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            children.push((child, staged));
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        while !children.iter().all(|(_, staged)| staged.join("ready").exists()) {
            assert!(Instant::now() < deadline, "publisher did not reach the test boundary");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(200));
        assert!(children.iter_mut().all(|(child, _)| child.try_wait().unwrap().is_none()));
        assert!(!output.exists());
        assert!(!sidecar.exists());
        drop(held);

        for (mut child, _) in children {
            assert!(child.wait().unwrap().success());
        }
        assert_eq!(fs::read_to_string(output).unwrap(), "overwrite video");
        assert_eq!(fs::read_to_string(sidecar).unwrap(), "overwrite metadata");
    }

    #[cfg(windows)]
    #[test]
    fn nvenc_readback_uses_the_direct_encoder_rate_control() {
        for (codec, profile) in [("h264", "high"), ("h265", "main")] {
            for bitrate in [None, Some(8000)] {
                let mut options = vec!["export", "video", "chart.bms", "--codec", codec];
                if bitrate.is_some() {
                    options.extend(["--bitrate", "8000"]);
                }
                let crate::cli::Command::Export(options) =
                    crate::cli::parse_command(options).unwrap()
                else {
                    panic!("expected export");
                };
                let encoding = candidates(options.codec, VideoEncoder::Nvenc)[0];
                let mut command = encoding.command(&options);
                encoding.output_args(&mut command, &options);
                let args = command.get_args().map(|arg| arg.to_str().unwrap()).collect::<Vec<_>>();
                let has = |key, value| args.windows(2).any(|pair| pair == [key, value]);
                for (flag, value) in [
                    ("-preset", "p4"),
                    ("-tune", "hq"),
                    ("-rc", "vbr"),
                    ("-g", "250"),
                    ("-bf", "0"),
                    ("-profile:v", profile),
                    ("-multipass", "disabled"),
                ] {
                    assert!(has(flag, value), "{flag}");
                }
                if bitrate.is_some() {
                    assert!(has("-b:v", "8000k"));
                    assert!(has("-maxrate", "8000k"));
                    assert!(has("-bufsize", "16000k"));
                    assert!(!args.contains(&"-cq"));
                } else {
                    assert!(has("-b:v", "0"));
                    assert!(has("-cq", "20"));
                }
            }
        }
    }

    #[test]
    #[ignore = "requires an offscreen GPU and BMZ_TEST_FFMPEG with libx264"]
    fn readback_encodes_all_frames_with_one_allocated_buffer() {
        let directory = tempfile::tempdir().unwrap();
        let crate::cli::Command::Export(mut options) = crate::cli::parse_command([
            "export",
            "video",
            "chart.bms",
            "-o",
            "out.mp4",
            "--resolution",
            "64x64",
            "--encoder",
            "software",
        ])
        .unwrap() else {
            panic!("expected video export options");
        };
        if let Some(ffmpeg) = std::env::var_os("BMZ_TEST_FFMPEG") {
            options.ffmpeg = ffmpeg.into();
        }
        let mut renderer = Renderer::default();
        renderer
            .attach_offscreen(bmz_render::renderer::SurfaceSize {
                width: options.width,
                height: options.height,
            })
            .unwrap();
        let encoding = candidates(options.codec, options.encoder)[0];
        let mut allocations = 0;
        let mut encoder = ReadbackEncoder::new(
            &options,
            encoding,
            || {
                allocations += 1;
                if allocations == 2 {
                    bail!("injected readback allocation failure");
                }
                renderer.offscreen_readback()
            },
            directory.path(),
        )
        .unwrap();
        assert_eq!(allocations, 2);
        for _ in 0..3 {
            encoder.capture().unwrap();
        }
        encoder.finish().unwrap();
        let output = command(&options.ffmpeg)
            .arg("-i")
            .arg(directory.path().join("video.mp4"))
            .args(["-f", "framehash", "-"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter(|line| !line.starts_with('#') && !line.is_empty())
                .count(),
            3
        );
    }
}
