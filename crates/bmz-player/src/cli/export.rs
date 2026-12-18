use anyhow::{Context, Result, bail, ensure};
#[cfg(windows)]
use serde::Deserialize;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_VIDEO_OUTPUT: &str = "{table} {title} {subtitle}.mp4";

pub(crate) fn resolve_video_output(
    path: &Path,
    table: &str,
    title: &str,
    subtitle: &str,
) -> Result<PathBuf> {
    resolve_video_output_with_stamp(path, table, title, subtitle, None)
}

pub(crate) fn resolve_video_output_with_stamp(
    path: &Path,
    table: &str,
    title: &str,
    subtitle: &str,
    stamp: Option<&str>,
) -> Result<PathBuf> {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Ok(path.to_path_buf());
    };
    if !name.contains(['{', '}']) {
        return Ok(path.to_path_buf());
    }
    ensure!(
        path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")),
        "output must have .mp4 extension"
    );
    let stem = name.get(..name.len().saturating_sub(4)).context("invalid output name")?;
    let mut rest = stem;
    let mut expanded = String::new();
    while let Some((literal, token)) = rest.split_once('{') {
        ensure!(!literal.contains('}'), "unexpected closing brace in output template");
        expanded.push_str(literal);
        let (token, next) = token.split_once('}').context("unclosed output placeholder")?;
        let value = match token {
            "table" => table,
            "title" => title,
            "subtitle" => subtitle,
            "played_at" => stamp.context("unknown output placeholder: {played_at}")?,
            _ => bail!("unknown output placeholder: {{{token}}}"),
        };
        expanded.push_str(
            &crate::paths::sanitize_filename_component(value).replace('{', "｛").replace('}', "｝"),
        );
        rest = next;
    }
    ensure!(!rest.contains('}'), "unexpected closing brace in output template");
    expanded.push_str(rest);
    let mut expanded = crate::paths::sanitize_filename_component(
        &expanded.split_whitespace().collect::<Vec<_>>().join(" "),
    );
    // Keep the play timestamp distinct even when a long title fills the filename budget.
    const MAX_STEM: usize = 180;
    if expanded.len() > MAX_STEM
        && stem.ends_with("{played_at}")
        && let Some(stamp) = stamp.filter(|s| !s.is_empty() && s.len() < MAX_STEM)
    {
        let end = expanded.floor_char_boundary(MAX_STEM - stamp.len() - 1);
        expanded.truncate(expanded[..end].trim_end_matches([' ', '.']).len());
        expanded.push(' ');
        expanded.push_str(stamp);
    }
    let end = expanded.floor_char_boundary(MAX_STEM);
    let stem = expanded[..end].trim_end_matches([' ', '.']);
    let stem = if stem.is_empty() { "Untitled" } else { stem };
    let device = stem.split('.').next().unwrap_or(stem).to_ascii_uppercase();
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            device.strip_prefix(prefix).is_some_and(|number| {
                matches!(
                    number,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
    let prefix = if reserved { "_" } else { "" };
    Ok(path.with_file_name(format!("{prefix}{stem}.mp4")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(windows, derive(Deserialize))]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}

impl FrameRate {
    pub fn parse(value: &str) -> Result<Self> {
        let (n, d) = value.split_once('/').unwrap_or((value, "1"));
        let numerator: u32 = n.parse().context("invalid FPS numerator")?;
        let denominator: u32 = d.parse().context("invalid FPS denominator")?;
        ensure!(
            denominator > 0
                && numerator > 0
                && numerator <= 1_000_000
                && denominator <= 1_000_000
                && u64::from(numerator) <= 240 * u64::from(denominator)
                && numerator >= denominator,
            "FPS must be between 1 and 240"
        );
        Ok(Self { numerator, denominator })
    }
    pub fn time_us(self, frame: u64) -> i64 {
        (u128::from(frame) * u128::from(self.denominator) * 1_000_000 / u128::from(self.numerator))
            as i64
    }
    pub fn samples(self, frame: u64) -> u64 {
        (u128::from(frame) * u128::from(self.denominator) * 48_000 / u128::from(self.numerator))
            as u64
    }
    pub fn ffmpeg(self) -> String {
        format!("{}/{}", self.numerator, self.denominator)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(windows, derive(Deserialize))]
pub struct VideoExportOptions {
    pub play_overrides: super::PlayOverrides,
    pub print_effective_options: bool,
    pub chart: PathBuf,
    pub output: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: FrameRate,
    pub replay_slot: Option<u8>,
    pub overwrite: bool,
    pub metadata: bool,
    pub skip_decide: bool,
    pub skip_result: bool,
    pub battle: bool,
    pub codec: VideoCodec,
    pub encoder: VideoEncoder,
    pub bitrate_kbps: Option<u32>,
    pub ffmpeg: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ffmpeg_video_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ffmpeg_audio_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ffmpeg_mux_args: Vec<String>,
    pub seed: Option<u64>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(windows, derive(Deserialize))]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    #[default]
    H264,
    Hevc,
    Av1,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(windows, derive(Deserialize))]
#[serde(rename_all = "lowercase")]
pub enum VideoEncoder {
    #[default]
    Auto,
    Software,
    Nvenc,
    Qsv,
    Amf,
    VideoToolbox,
    Vaapi,
}

pub(crate) fn ffmpeg_option_names(flag: &str) -> Option<&'static [&'static str]> {
    Some(match flag {
        "--ffmpeg-video-args" => &[
            "-preset",
            "-tune",
            "-crf",
            "-cq",
            "-g",
            "-bf",
            "-profile:v",
            "-level:v",
            "-rc",
            "-maxrate",
            "-bufsize",
            "-rc-lookahead",
            "-multipass",
            "-cpu-used",
            "-threads:v",
            "-spatial-aq",
            "-temporal-aq",
            "-aq-strength",
        ],
        "--ffmpeg-audio-args" => &["-b:a", "-q:a", "-aac_coder"],
        "--ffmpeg-mux-args" => &["-metadata", "-movflags"],
        _ => return None,
    })
}

pub(crate) fn parse_ffmpeg_args(flag: &str, value: &str) -> Result<Vec<String>> {
    let allowed = ffmpeg_option_names(flag).expect("an FFmpeg argument field");
    let mut args = Vec::new();
    let mut argument = String::new();
    let mut quote = None;
    let mut in_argument = false;
    for ch in value.chars() {
        match quote {
            Some(mark) if ch == mark => quote = None,
            Some(_) => argument.push(ch),
            None if ch.is_whitespace() => {
                if in_argument {
                    args.push(std::mem::take(&mut argument));
                    in_argument = false;
                }
            }
            None => {
                in_argument = true;
                if matches!(ch, '\'' | '"') {
                    quote = Some(ch);
                } else {
                    argument.push(ch);
                }
            }
        }
    }
    ensure!(quote.is_none(), "{flag}: unclosed quote");
    if in_argument {
        args.push(argument);
    }
    for pair in args.chunks(2) {
        let option = &pair[0];
        ensure!(allowed.contains(&option.as_str()), "{flag}: unsupported option {option}");
        let argument = pair.get(1).with_context(|| format!("{flag}: {option} requires a value"))?;
        let looks_like_option = argument
            .strip_prefix('-')
            .is_some_and(|suffix| !suffix.starts_with(|c: char| c.is_ascii_digit() || c == '.'));
        ensure!(
            !argument.is_empty()
                && !argument.contains('\0')
                && (!looks_like_option || option == "-movflags"),
            "{flag}: {option} requires a value"
        );
        if option == "-metadata" {
            ensure!(
                argument.split_once('=').is_some_and(|(key, _)| !key.is_empty()),
                "{flag}: -metadata requires KEY=VALUE"
            );
        }
    }
    Ok(args)
}

pub(super) fn parse(args: &[String]) -> Result<VideoExportOptions> {
    ensure!(args.first().is_some_and(|s| s == "video"), "Use: export video PATH -o OUTPUT.mp4");
    let mut options = VideoExportOptions {
        play_overrides: Default::default(),
        print_effective_options: false,
        chart: PathBuf::new(),
        output: DEFAULT_VIDEO_OUTPUT.into(),
        width: 1920,
        height: 1080,
        fps: FrameRate { numerator: 60, denominator: 1 },
        replay_slot: None,
        overwrite: false,
        metadata: false,
        skip_decide: false,
        skip_result: false,
        battle: false,
        codec: VideoCodec::default(),
        encoder: VideoEncoder::default(),
        bitrate_kbps: None,
        ffmpeg: "ffmpeg".into(),
        ffmpeg_video_args: Vec::new(),
        ffmpeg_audio_args: Vec::new(),
        ffmpeg_mux_args: Vec::new(),
        seed: None,
    };
    let mut args = args[1..].iter();
    while let Some(arg) = args.next() {
        if arg == super::SKIP_DECIDE_ARG {
            options.skip_decide = true;
            continue;
        }
        if arg == super::SKIP_RESULT_ARG {
            options.skip_result = true;
            continue;
        }
        if arg == "--overwrite" {
            options.overwrite = true;
            continue;
        }
        if arg == "--metadata" {
            options.metadata = true;
            continue;
        }
        if matches!(arg.as_str(), super::VIEWER_BATTLE_ARG | super::VIEWER_BATTLE_SHORT_ARG) {
            options.battle = true;
            continue;
        }
        if !arg.starts_with('-') {
            ensure!(options.chart.as_os_str().is_empty(), "unexpected positional argument: {arg}");
            options.chart = arg.into();
            continue;
        }
        let (flag, inline) =
            arg.split_once('=').map_or((arg.as_str(), None), |(a, b)| (a, Some(b)));
        let value = inline
            .or_else(|| args.next().map(String::as_str))
            .context("option requires a value")?;
        match flag {
            "-o" | "--output" => options.output = value.into(),
            "--fps" => options.fps = FrameRate::parse(value)?,
            "--resolution" => {
                let (w, h) = value.split_once('x').context("resolution must be WIDTHxHEIGHT")?;
                options.width = w.parse()?;
                options.height = h.parse()?;
            }
            "--replay-slot" => {
                let slot = value.parse()?;
                ensure!((1..=4).contains(&slot), "replay slot must be 1..4");
                options.replay_slot = Some(slot);
            }
            "--ffmpeg" => options.ffmpeg = value.into(),
            "--ffmpeg-video-args" => options.ffmpeg_video_args = parse_ffmpeg_args(flag, value)?,
            "--ffmpeg-audio-args" => options.ffmpeg_audio_args = parse_ffmpeg_args(flag, value)?,
            "--ffmpeg-mux-args" => options.ffmpeg_mux_args = parse_ffmpeg_args(flag, value)?,
            "--codec" => {
                options.codec = match value.to_ascii_lowercase().as_str() {
                    "h264" => VideoCodec::H264,
                    "h265" | "hevc" => VideoCodec::Hevc,
                    "av1" => VideoCodec::Av1,
                    _ => bail!("--codec must be h264, h265 or av1"),
                }
            }
            "--encoder" => {
                options.encoder = match value.to_ascii_lowercase().as_str() {
                    "auto" => VideoEncoder::Auto,
                    "software" => VideoEncoder::Software,
                    "nvenc" => VideoEncoder::Nvenc,
                    "qsv" => VideoEncoder::Qsv,
                    "amf" => VideoEncoder::Amf,
                    "videotoolbox" => VideoEncoder::VideoToolbox,
                    "vaapi" => VideoEncoder::Vaapi,
                    _ => bail!("unknown video encoder: {value}"),
                }
            }
            "--bitrate" => {
                let kbps = value.parse::<u32>().context("--bitrate requires an integer in kbps")?;
                ensure!((1..=1_000_000).contains(&kbps), "--bitrate must be 1..=1000000 kbps");
                options.bitrate_kbps = Some(kbps);
            }
            "--seed" => options.seed = Some(value.parse()?),
            _ => bail!("unknown export option: {flag}"),
        }
    }
    ensure!(!options.chart.as_os_str().is_empty(), "chart PATH is required");
    ensure!(
        options.output.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")),
        "output must have .mp4 extension"
    );
    ensure!(
        options.width > 0
            && options.height > 0
            && options.width <= 8192
            && options.height <= 8192
            && options.width.is_multiple_of(2)
            && options.height.is_multiple_of(2),
        "resolution must have even dimensions between 2 and 8192"
    );
    ensure!(
        options.replay_slot.is_none() || options.seed.is_none(),
        "replay seed cannot be overridden"
    );
    ensure!(
        !options.battle || options.replay_slot.is_none(),
        "--battle is only available for autoplay export"
    );
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_output_expands_a_single_safe_filename_and_metadata_is_opt_in() {
        let options = parse(&["video".into(), "chart.bms".into()]).unwrap();
        assert!(!options.metadata);
        assert!(!options.battle);
        assert_eq!(options.encoder, VideoEncoder::Auto);
        let output =
            resolve_video_output(&options.output, "sl1", "Title/Part", "[ANOTHER]").unwrap();
        assert_eq!(output, Path::new("sl1 Title／Part [ANOTHER].mp4"));
        assert_eq!(
            resolve_video_output(&options.output, "", "CON", "").unwrap(),
            Path::new("_CON.mp4")
        );
        assert_eq!(
            resolve_video_output(&options.output, "", "{subtitle}", "end").unwrap(),
            Path::new("｛subtitle｝ end.mp4")
        );
        assert!(resolve_video_output(Path::new("{unknown}.mp4"), "", "", "").is_err());
    }

    #[test]
    fn played_at_only_templates_still_validate_and_normalize_the_filename() {
        let resolve = |name: &str, stamp: &str| {
            resolve_video_output_with_stamp(Path::new(name), "", "", "", Some(stamp))
        };
        let name = "{played_at}.mp4";
        assert_eq!(resolve(name, "").unwrap(), Path::new("Untitled.mp4"));
        assert_eq!(resolve("CON{played_at}.mp4", "").unwrap(), Path::new("_CON.mp4"));
        assert!(resolve("{played_at}.mkv", "20261218_120000").is_err());
        assert!(resolve_video_output(Path::new(name), "", "", "").is_err());
    }

    #[test]
    fn rational_clock_has_no_accumulated_drift() {
        let fps = FrameRate::parse("60000/1001").unwrap();
        assert_eq!(fps.time_us(60000), 1_001_000_000);
        assert_eq!(fps.samples(60000), 48_048_000);
        assert_eq!(fps.samples(1), 800);
        assert_eq!(fps.samples(2), 1601);
    }
    #[test]
    fn rejects_invalid_arguments() {
        for input in [
            "video c.bms -o a.mp4 --fps 0",
            "video c.bms -o a.mp4 --fps 60/0",
            "video c.bms -o a.mp4 --resolution 1919x1080",
            "video c.bms -o a.mp4 --replay-slot 5",
            "video c.bms --battle --replay-slot 1",
            "video c.bms --codec vp9",
            "video c.bms --encoder unknown",
            "video c.bms --bitrate 0",
            "video c.bms -o a.mp4 --tail-seconds 3",
        ] {
            assert!(
                parse(&input.split_whitespace().map(str::to_string).collect::<Vec<_>>()).is_err()
            );
        }
    }
}
