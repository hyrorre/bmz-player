use crate::cli::{VideoCodec, VideoEncoder, VideoExportOptions};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
};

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

pub(super) fn preflight(options: &VideoExportOptions) -> Result<(String, VideoEncoding)> {
    let output = command(&options.ffmpeg).arg("-encoders").output().context(
        "cannot run FFmpeg; install FFmpeg with the selected video encoder and AAC or specify --ffmpeg PATH",
    )?;
    ensure!(output.status.success(), "FFmpeg encoder discovery failed");
    let encoders = String::from_utf8_lossy(&output.stdout);
    let listed =
        |encoder| encoders.lines().any(|line| line.split_whitespace().nth(1) == Some(encoder));
    ensure!(listed("aac"), "FFmpeg AAC encoder is not available");
    let candidates = candidates(options.codec, options.encoder);
    ensure!(!candidates.is_empty(), "{:?} does not support {:?}", options.encoder, options.codec);
    let mut errors = Vec::new();
    for encoding in candidates {
        if !listed(encoding.name) {
            errors.push(format!("{}: missing from FFmpeg", encoding.name));
            continue;
        }
        // Listing an encoder only verifies the FFmpeg build. Test the codec,
        // device, pixel format and requested dimensions before rendering.
        let mut probe = encoding.command(options);
        probe.args(["-f", "lavfi", "-i"]).arg(format!(
            "color=size={}x{}:rate={},format=rgba",
            options.width,
            options.height,
            options.fps.ffmpeg(),
        ));
        encoding.output_args(&mut probe, options);
        let result = probe.args(["-frames:v", "1", "-f", "null", "-"]).output()?;
        if result.status.success() {
            let version = command(&options.ffmpeg).arg("-version").output()?;
            let version = String::from_utf8_lossy(&version.stdout)
                .lines()
                .next()
                .unwrap_or_default()
                .to_string();
            return Ok((version, encoding));
        }
        let error = String::from_utf8_lossy(&result.stderr);
        errors.push(format!("{}: {}", encoding.name, error.trim()));
    }
    bail!("No working {:?} encoder:\n{}", options.codec, errors.join("\n"))
}

pub struct Encoder {
    pub directory: PathBuf,
    child: Option<Child>,
    stdin: Option<BufWriter<ChildStdin>>,
    audio: Option<BufWriter<File>>,
}

impl Encoder {
    pub(super) fn new(options: &VideoExportOptions, encoding: VideoEncoding) -> Result<Self> {
        let parent =
            options.output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let directory = parent.join(format!(".bmz-export-{}", super::random_id()?));
        fs::create_dir(&directory).context("cannot create export temporary directory")?;
        let mut encoder = Self { directory, child: None, stdin: None, audio: None };
        encoder.audio = Some(BufWriter::new(File::create(encoder.directory.join("audio.f32"))?));
        let stderr = File::create(encoder.directory.join("ffmpeg.log"))?;
        let mut command = encoding.command(options);
        command
            .args(["-f", "rawvideo", "-pixel_format", "rgba", "-video_size"])
            .arg(format!("{}x{}", options.width, options.height))
            .args(["-framerate", &options.fps.ffmpeg(), "-i", "pipe:0"]);
        encoding.output_args(&mut command, options);
        let mut child = command
            .arg(encoder.directory.join("video.mp4"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()?;
        encoder.stdin = child.stdin.take().map(BufWriter::new);
        encoder.child = Some(child);
        Ok(encoder)
    }
    pub fn frame(&mut self, rgba: &[u8]) -> Result<()> {
        self.stdin.as_mut().context("encoder closed")?.write_all(rgba).with_context(|| {
            format!(
                "video encoding failed: {}",
                fs::read_to_string(self.directory.join("ffmpeg.log")).unwrap_or_default()
            )
        })
    }
    pub fn audio(&mut self, pcm: &[f32]) -> Result<()> {
        let writer = self.audio.as_mut().context("audio closed")?;
        for sample in pcm {
            ensure!(sample.is_finite(), "non-finite mixed audio sample");
            writer.write_all(&sample.clamp(-1.0, 1.0).to_le_bytes())?;
        }
        Ok(())
    }
    pub fn finish(
        &mut self,
        options: &VideoExportOptions,
        metadata: Option<&serde_json::Value>,
    ) -> Result<()> {
        if let Some(mut input) = self.stdin.take() {
            input.flush()?;
        }
        if let Some(mut audio) = self.audio.take() {
            audio.flush()?;
        }
        let status = self.child.as_mut().context("encoder missing")?.wait()?;
        self.child = None;
        ensure!(
            status.success(),
            "FFmpeg video encoding failed: {}",
            fs::read_to_string(self.directory.join("ffmpeg.log")).unwrap_or_default()
        );
        let mut muxer = command(&options.ffmpeg);
        muxer
            .arg("-i")
            .arg(self.directory.join("video.mp4"))
            .args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i"])
            .arg(self.directory.join("audio.f32"))
            .args([
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-b:a",
                "320k",
                "-movflags",
                "+faststart",
            ]);
        if options.codec == VideoCodec::Hevc {
            muxer.args(["-tag:v", "hvc1"]);
        }
        let output = muxer.arg(self.directory.join("complete.mp4")).output()?;
        ensure!(
            output.status.success(),
            "FFmpeg mux failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if let Some(metadata) = metadata {
            let staged = self.directory.join("metadata.json");
            fs::write(&staged, serde_json::to_vec_pretty(metadata)?)?;
            publish(&staged, &options.output.with_extension("export.json"), options.overwrite)?;
        }
        publish(&self.directory.join("complete.mp4"), &options.output, options.overwrite)?;
        Ok(())
    }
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
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stdin.take();
        self.audio.take();
        // This directory was uniquely created by this invocation; no user files are stored here.
        let _ = fs::remove_dir_all(&self.directory);
    }
}
