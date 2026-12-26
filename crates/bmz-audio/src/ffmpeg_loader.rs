use std::path::Path;
use std::sync::Arc;

use ffmpeg_next::format::Sample as FfmpegSample;
use ffmpeg_next::{codec, format, frame, media};

use crate::decode_limits::{
    AudioDecodeLimits, DecodeReservation, MAX_AUDIO_CHANNELS, MAX_AUDIO_SAMPLE_RATE,
};
use crate::loader::{
    ChartDecodeBudget, PcmSizeHint, PreparedSample, SampleLoadError, SampleLoader, WavSampleLoader,
    prepare_sanitized_sample, probe_wav_pcm_layout,
};
use crate::sample::DecodedSample;

/// wav/ogg/flac/mp3 等の音声ファイルをデコードするローダー。
/// `bmz-video` の動画デコードと同じく ffmpeg-next を利用する。
///
/// 対応済みの単純な WAV は専用ローダーで直接デコードし、それ以外を ffmpeg へ
/// フォールバックする。細かく分割された BMS keysound ごとに ffmpeg の demuxer と
/// decoder を初期化するコストを避けるためである。
///
/// 出力はインターリーブ済み f32。サンプルレート変換はミキサー側で行うため、
/// ここではフォーマット変換（整数 PCM / planar → f32 packed）のみ行う。
#[derive(Debug, Default)]
pub struct FfmpegSampleLoader {
    packet_yield_interval: Option<usize>,
}

impl FfmpegSampleLoader {
    /// バックグラウンド decode がリアルタイム音声処理を圧迫しないよう、指定した
    /// 音声 packet 数ごとに OS へ実行権を譲るローダーを作る。0 は yield なし。
    pub fn with_packet_yield_interval(packet_yield_interval: usize) -> Self {
        Self {
            packet_yield_interval: (packet_yield_interval != 0).then_some(packet_yield_interval),
        }
    }

    fn load_with_limits(
        &mut self,
        path: &Path,
        limits: AudioDecodeLimits,
        reservation: &mut DecodeReservation<'_>,
    ) -> Result<DecodedSample, SampleLoadError> {
        reservation.check().map_err(|message| decode_error(path, message))?;
        if let Some(sample) = try_load_native_wav(path, limits, reservation)? {
            return Ok(sample);
        }
        reservation.resize(0).map_err(|message| decode_error(path, message))?;
        if let Err(message) = bmz_ffmpeg::ensure_init() {
            return Err(decode_error(path, message));
        }
        let mut sample = decode_audio(path, self.packet_yield_interval, limits, reservation)
            .map_err(|message| decode_error(path, message))?;
        sample.sanitize_pcm(path);
        Ok(sample)
    }
}

impl SampleLoader for FfmpegSampleLoader {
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

    fn duration_ms_hint(&mut self, path: &Path) -> Option<i64> {
        if is_wav(path)
            && let Some(duration_ms) = probe_wav_pcm_layout(path).and_then(|wav| wav.duration_ms())
        {
            return Some(duration_ms);
        }
        bmz_ffmpeg::ensure_init().ok()?;
        probe_audio_duration_ms(path).ok()
    }

    fn resampled_bytes_hint(
        &mut self,
        path: &Path,
        _volwav: f32,
        output_rate: u32,
    ) -> Option<PcmSizeHint> {
        if is_wav(path)
            && let Some(layout) = probe_wav_pcm_layout(path)
        {
            return layout.size_hint(output_rate);
        }
        bmz_ffmpeg::ensure_init().ok()?;
        let input = open_input(path).ok()?;
        let stream = input.streams().best(media::Type::Audio)?;
        let duration = u128::try_from(stream.duration()).ok()?;
        let time_base = stream.time_base();
        let numerator = u128::try_from(time_base.numerator()).ok()?;
        let denominator = u128::try_from(time_base.denominator()).ok()?;
        let parameters = stream.parameters();
        // The stream keeps the codec parameters alive for the lifetime of input.
        let (channels, source_rate) = unsafe {
            let parameters = &*parameters.as_ptr();
            (parameters.ch_layout.nb_channels, parameters.sample_rate)
        };
        let source_rate = u32::try_from(source_rate).ok()?;
        if duration == 0 || numerator == 0 || source_rate == 0 {
            return None;
        }
        let frames = duration
            .checked_mul(numerator)?
            .checked_mul(u128::from(source_rate))?
            .checked_div(denominator)?;
        PcmSizeHint::from_layout(
            u16::try_from(channels).ok()?,
            source_rate,
            u64::try_from(frames).ok()?,
            output_rate,
        )
    }
}

fn is_wav(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("wav"))
}

fn try_load_native_wav(
    path: &Path,
    limits: AudioDecodeLimits,
    reservation: &mut DecodeReservation<'_>,
) -> Result<Option<DecodedSample>, SampleLoadError> {
    if !is_wav(path) {
        return Ok(None);
    }
    // Large WAVs retain incremental decoding and cancellation through FFmpeg.
    const NATIVE_WAV_FAST_PATH_BYTES: u64 = 16 * 1024 * 1024;
    if bmz_song_resource::file_len(path).is_some_and(|size| size > NATIVE_WAV_FAST_PATH_BYTES) {
        return Ok(None);
    }

    match WavSampleLoader.load_with_limits(path, limits, reservation) {
        Ok(sample)
            if sample.channels != 0
                && sample.frames.len().is_multiple_of(sample.channels as usize) =>
        {
            Ok(Some(sample))
        }
        Ok(_) => {
            tracing::debug!(path = %path.display(), "native WAV decode found an incomplete sample frame; falling back to ffmpeg");
            Ok(None)
        }
        // WAVEFORMATEXTENSIBLE や圧縮 WAV、壊れた PCM packet の補正などは
        // 対応範囲の広い ffmpeg に任せる。
        Err(SampleLoadError::Decode { message, .. }) => {
            tracing::debug!(path = %path.display(), %message, "native WAV decode unavailable; falling back to ffmpeg");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Opens a file, or an archive entry already read into memory, without a temporary file.
fn open_input(path: &Path) -> Result<format::context::Input, String> {
    let opened = match bmz_song_resource::read(path) {
        Some(bytes) => {
            let bytes = bytes.map_err(|e| format!("failed to read input: {e}"))?;
            let io = format::context::StreamIo::from_read_seek(std::io::Cursor::new(bytes))
                .map_err(|e| format!("failed to create input stream: {e}"))?;
            // The name only hints the demuxer, like the extension of a real file.
            let name = path.file_name().and_then(|name| name.to_str());
            format::input_from_stream(io, name, None)
        }
        None => format::input(path),
    };
    opened.map_err(|e| format!("failed to open input: {e}"))
}

fn probe_audio_duration_ms(path: &Path) -> Result<i64, String> {
    let ictx = open_input(path)?;
    let stream = ictx
        .streams()
        .best(media::Type::Audio)
        .ok_or_else(|| "no audio stream found".to_string())?;
    let duration = stream.duration();
    let time_base = stream.time_base();
    if duration <= 0 || time_base.denominator() <= 0 {
        return Err("audio stream has no duration".to_string());
    }
    let duration_ms = (duration as i128)
        .saturating_mul(time_base.numerator() as i128)
        .saturating_mul(1_000)
        .saturating_div(time_base.denominator() as i128);
    (duration_ms > 0)
        .then_some(duration_ms.min(i64::MAX as i128) as i64)
        .ok_or_else(|| "audio stream has no duration".to_string())
}

fn decode_audio(
    path: &Path,
    packet_yield_interval: Option<usize>,
    limits: AudioDecodeLimits,
    reservation: &mut DecodeReservation<'_>,
) -> Result<DecodedSample, String> {
    reservation.check()?;
    let mut ictx = open_input(path)?;

    let stream = ictx
        .streams()
        .best(media::Type::Audio)
        .ok_or_else(|| "no audio stream found".to_string())?;
    let stream_index = stream.index();
    let codec_id = stream.parameters().id();
    let duration = stream.duration();
    let time_base = stream.time_base();

    let context = codec::context::Context::from_parameters(stream.parameters())
        .map_err(|e| format!("failed to build codec context: {e}"))?;
    let mut decoder =
        context.decoder().audio().map_err(|e| format!("failed to open audio decoder: {e}"))?;
    let decoder_channels = decoder.channels();
    if decoder_channels > MAX_AUDIO_CHANNELS || decoder.rate() > MAX_AUDIO_SAMPLE_RATE {
        return Err("audio stream exceeds channel count or sample rate limit".into());
    }
    reservation.observe_source_rate(decoder.rate());

    let mut frames: Vec<f32> = Vec::new();
    if duration > 0 && time_base.denominator() > 0 && decoder_channels > 0 && decoder.rate() > 0 {
        let estimate = (duration as u128)
            .saturating_mul(time_base.numerator().max(0) as u128)
            .saturating_mul(u128::from(decoder.rate()))
            .saturating_mul(u128::from(decoder_channels))
            / time_base.denominator() as u128;
        if let Ok(estimate) = usize::try_from(estimate)
            && limits.check_samples(decoder_channels, decoder.rate(), estimate).is_ok()
        {
            reservation.reserve_samples(&mut frames, estimate, limits)?;
        }
    }
    let mut out_channels: u16 = 0;
    let mut out_rate: u32 = 0;

    let receive_frames = |decoder: &mut ffmpeg_next::decoder::Audio,
                          out_channels: &mut u16,
                          out_rate: &mut u32,
                          frames: &mut Vec<f32>,
                          reservation: &mut DecodeReservation<'_>|
     -> Result<(), String> {
        let mut decoded = frame::Audio::empty();
        while decoder.receive_frame(&mut decoded).is_ok() {
            let channels = decoded.channels().max(1);
            let rate = decoded.rate();
            limits.check_format(channels, rate)?;
            reservation.observe_source_rate(rate);
            if *out_rate == 0 {
                *out_channels = channels;
                *out_rate = rate;
            }
            let required = decoded
                .samples()
                .checked_mul(usize::from(*out_channels))
                .and_then(|samples| frames.len().checked_add(samples))
                .ok_or_else(|| "decoded audio sample count overflow".to_string())?;
            limits.check_samples(*out_channels, *out_rate, required)?;
            reservation.reserve_samples(frames, required, limits)?;
            append_frame_samples(&decoded, *out_channels, frames)?;
        }
        Ok(())
    };

    let mut packets_since_yield = 0usize;
    for (stream, packet) in ictx.packets() {
        if stream.index() != stream_index {
            continue;
        }
        reservation.check()?;

        let mut packet = packet;
        let discarded_bytes = trim_incomplete_pcm_packet(&mut packet, codec_id, decoder_channels);
        if discarded_bytes != 0 {
            tracing::debug!(
                path = %path.display(),
                discarded_bytes,
                "discarded incomplete PCM sample bytes"
            );
        }
        if packet.size() == 0 {
            continue;
        }

        decoder.send_packet(&packet).map_err(|e| format!("send_packet failed: {e}"))?;
        receive_frames(&mut decoder, &mut out_channels, &mut out_rate, &mut frames, reservation)?;
        packets_since_yield = packets_since_yield.saturating_add(1);
        if packet_yield_interval.is_some_and(|interval| packets_since_yield >= interval) {
            std::thread::yield_now();
            packets_since_yield = 0;
        }
    }

    decoder.send_eof().map_err(|e| format!("send_eof failed: {e}"))?;
    receive_frames(&mut decoder, &mut out_channels, &mut out_rate, &mut frames, reservation)?;

    if out_rate == 0 {
        return Err("no audio frames were decoded".to_string());
    }

    Ok(DecodedSample { channels: out_channels, sample_rate: out_rate, frames })
}

/// PCM packet の末尾にあるフレーム未満のデータを破棄する。
///
/// beatoraja も PCM のデータ長をサンプルフレーム境界へ切り捨ててから再生する。
/// WAV の `data` chunk が奇数バイトになる古い BMS 音源では、16-bit mono の場合に
/// 末尾 1 byte が残り、ffmpeg の PCM decoder が `Invalid PCM packet` を返すため、
/// `pcm_s16le` に限定して decoder へ渡す前に補正する。
fn trim_incomplete_pcm_packet(
    packet: &mut ffmpeg_next::Packet,
    codec_id: codec::Id,
    channels: u16,
) -> usize {
    let bytes_per_frame = match codec_id {
        codec::Id::PCM_S16LE => channels.max(1) as usize * 2,
        _ => return 0,
    };
    let discarded_bytes = packet.size() % bytes_per_frame;
    if discarded_bytes != 0 {
        packet.shrink(packet.size() - discarded_bytes);
    }
    discarded_bytes
}

/// デコード済みオーディオフレームを f32 インターリーブに変換して `frames` に追記する。
fn append_frame_samples(
    audio: &frame::Audio,
    channels: u16,
    frames: &mut Vec<f32>,
) -> Result<(), String> {
    let samples = audio.samples();
    if samples == 0 || channels == 0 {
        return Ok(());
    }
    let channels = channels as usize;
    let format = audio.format();
    let bytes_per = format.bytes();
    if bytes_per == 0 {
        return Err(format!("unsupported sample format: {}", format.name()));
    }

    let planes = audio.planes();
    if planes == 0 {
        return Ok(());
    }

    frames.reserve(samples * channels);

    if format.is_planar() {
        // planar: チャンネルごとに別プレーン。
        // frame::Audio::data() はスライス長を linesize[index] から取るが、ffmpeg は
        // 音声では linesize[0] しか設定せず linesize[1..] は 0 のままになる。
        // そのため data(1) 以降は空スライス扱いになり、右チャンネルが無音化する
        // （= キー音が左耳からしか鳴らない）。長さを samples で決める plane::<T>()
        // アクセサ経由で各プレーンを読み出す。
        let mut channel_samples: Vec<Vec<f32>> = Vec::with_capacity(channels);
        for channel in 0..channels {
            let plane = channel.min(planes - 1);
            channel_samples.push(read_planar_plane(audio, format, plane)?);
        }
        for sample_index in 0..samples {
            for channel in &channel_samples {
                frames.push(channel.get(sample_index).copied().unwrap_or(0.0));
            }
        }
    } else {
        // packed: プレーン 0 にインターリーブで格納されている。
        let buf = audio.data(0);
        let total = samples * channels;
        for index in 0..total {
            let offset = index * bytes_per;
            if offset + bytes_per > buf.len() {
                break;
            }
            frames.push(sample_to_f32(format, buf, offset)?);
        }
    }

    Ok(())
}

/// planar 音声の 1 プレーン（= 1 チャンネル）を f32 サンプル列として読み出す。
///
/// `plane::<T>()` はスライス長を `linesize` ではなく `samples()` から決めるため、
/// ffmpeg が linesize[1..] を 0 のままにしていても正しい長さで読み出せる。
fn read_planar_plane(
    audio: &frame::Audio,
    format: FfmpegSample,
    plane: usize,
) -> Result<Vec<f32>, String> {
    let values = match format {
        FfmpegSample::U8(_) => {
            audio.plane::<u8>(plane).iter().map(|&v| (v as f32 - 128.0) / 128.0).collect()
        }
        FfmpegSample::I16(_) => {
            audio.plane::<i16>(plane).iter().map(|&v| v as f32 / 32_768.0).collect()
        }
        FfmpegSample::I32(_) => {
            audio.plane::<i32>(plane).iter().map(|&v| v as f32 / 2_147_483_648.0).collect()
        }
        FfmpegSample::F32(_) => audio.plane::<f32>(plane).to_vec(),
        FfmpegSample::F64(_) => audio.plane::<f64>(plane).iter().map(|&v| v as f32).collect(),
        FfmpegSample::I64(_) => {
            return Err("planar 64-bit integer audio is not supported".to_string());
        }
        FfmpegSample::None => return Err("decoder produced no sample format".to_string()),
        // ffmpeg-next adds variants according to the linked FFmpeg version.
        #[allow(unreachable_patterns)]
        _ => return Err(format!("unsupported sample format: {}", format.name())),
    };
    Ok(values)
}

/// `buf[offset..]` の 1 サンプルを `format` に従って f32 (-1.0..=1.0 目安) に変換する。
/// ffmpeg はネイティブエンディアンでデコードするため `from_ne_bytes` を使う。
fn sample_to_f32(format: FfmpegSample, buf: &[u8], offset: usize) -> Result<f32, String> {
    let need = format.bytes();
    if offset + need > buf.len() {
        return Ok(0.0);
    }
    let value = match format {
        FfmpegSample::U8(_) => (buf[offset] as f32 - 128.0) / 128.0,
        FfmpegSample::I16(_) => {
            i16::from_ne_bytes([buf[offset], buf[offset + 1]]) as f32 / 32_768.0
        }
        FfmpegSample::I32(_) => {
            i32::from_ne_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]])
                as f32
                / 2_147_483_648.0
        }
        FfmpegSample::I64(_) => {
            let bytes: [u8; 8] = buf[offset..offset + 8].try_into().unwrap();
            i64::from_ne_bytes(bytes) as f32 / 9_223_372_036_854_775_808.0
        }
        FfmpegSample::F32(_) => {
            f32::from_ne_bytes([buf[offset], buf[offset + 1], buf[offset + 2], buf[offset + 3]])
        }
        FfmpegSample::F64(_) => {
            let bytes: [u8; 8] = buf[offset..offset + 8].try_into().unwrap();
            f64::from_ne_bytes(bytes) as f32
        }
        FfmpegSample::None => return Err("decoder produced no sample format".to_string()),
        #[allow(unreachable_patterns)]
        _ => return Err(format!("unsupported sample format: {}", format.name())),
    };
    Ok(value)
}

fn decode_error(path: &Path, message: impl Into<String>) -> SampleLoadError {
    SampleLoadError::Decode { path: path.to_path_buf(), message: message.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_limits::MAX_SAMPLE_BYTES;

    #[test]
    fn packed_dsd_reports_unsupported_format_when_available() {
        let format = FfmpegSample::from("dsd");
        if format == FfmpegSample::None {
            return;
        }
        assert_eq!(sample_to_f32(format, &[0], 0).unwrap_err(), "unsupported sample format: dsd");
    }

    #[test]
    fn long_silent_wav_respects_small_native_and_ffmpeg_limits() {
        bmz_ffmpeg::ensure_init().unwrap();
        let path = write_pcm16_wav(&vec![0; 44_100 * 30]);
        for limits in [
            AudioDecodeLimits { seconds: 1, bytes: MAX_SAMPLE_BYTES },
            AudioDecodeLimits { seconds: 60, bytes: 1024 },
        ] {
            let native =
                WavSampleLoader.load_with_limits(&path, limits, &mut DecodeReservation::new(None));
            assert!(matches!(native, Err(SampleLoadError::Limit { .. })));
            let ffmpeg = decode_audio(&path, None, limits, &mut DecodeReservation::new(None));
            assert!(ffmpeg.unwrap_err().contains("limit"));
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn large_valid_wav_uses_incremental_ffmpeg_and_keeps_all_samples() {
        let count = 16 * 1024 * 1024 / size_of::<i16>() + 1;
        let path = write_pcm16_wav(&vec![0; count]);
        assert!(
            try_load_native_wav(
                &path,
                AudioDecodeLimits::default(),
                &mut DecodeReservation::new(None)
            )
            .unwrap()
            .is_none()
        );
        let sample = FfmpegSampleLoader::default().load(&path).unwrap();
        assert_eq!(sample.frames.len(), count);
        assert!(sample.frames.iter().all(|sample| *sample == 0.0));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_and_ffmpeg_accept_exact_decoded_size_and_reject_one_sample_more() {
        bmz_ffmpeg::ensure_init().unwrap();
        let path = write_pcm16_wav(&vec![0; 44_100]);
        let exact = AudioDecodeLimits { seconds: 1, bytes: 44_100 * size_of::<f32>() };
        let native = WavSampleLoader
            .load_with_limits(&path, exact, &mut DecodeReservation::new(None))
            .unwrap();
        let ffmpeg = decode_audio(&path, None, exact, &mut DecodeReservation::new(None)).unwrap();
        assert_eq!(native.frames.len(), 44_100);
        assert_eq!(ffmpeg.frames, native.frames);
        let below = AudioDecodeLimits { bytes: exact.bytes - size_of::<f32>(), ..exact };
        assert!(
            WavSampleLoader
                .load_with_limits(&path, below, &mut DecodeReservation::new(None))
                .is_err()
        );
        assert!(decode_audio(&path, None, below, &mut DecodeReservation::new(None)).is_err());
        std::fs::remove_file(path).unwrap();
    }

    /// PCM16 mono WAV をメモリ上に組み立てる。
    fn write_pcm16_wav(samples: &[i16]) -> std::path::PathBuf {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        write_pcm16_wav_data(&data)
    }

    /// 指定バイト列を PCM16 mono WAV の data chunk として書き出す。
    fn write_pcm16_wav_data(data: &[u8]) -> std::path::PathBuf {
        write_pcm16_wav_data_with_channels(data, 1)
    }

    fn write_pcm16_wav_data_with_channels(data: &[u8], channels: u16) -> std::path::PathBuf {
        let sample_rate = 44_100_u32;
        let padding = data.len() % 2;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data.len() as u32 + padding as u32).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * u32::from(channels) * 2).to_le_bytes());
        bytes.extend_from_slice(&(channels * 2).to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
        if padding != 0 {
            bytes.push(0);
        }

        static NEXT_FILE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "bmz-ffmpeg-loader-{}-{}-{}.wav",
            std::process::id(),
            NEXT_FILE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn append_frame_samples_planar_keeps_both_channels() {
        use ffmpeg_next::ChannelLayout;
        use ffmpeg_next::format::sample::Type;

        // planar ステレオフレームを組み立てる。ffmpeg は linesize[1] を 0 のままにするため、
        // 旧実装では右チャンネル（plane 1）が空スライス扱いになり無音化していた。
        let mut audio =
            frame::Audio::new(FfmpegSample::F32(Type::Planar), 3, ChannelLayout::STEREO);
        audio.set_rate(48_000);
        audio.plane_mut::<f32>(0).copy_from_slice(&[0.1, 0.2, 0.3]);
        audio.plane_mut::<f32>(1).copy_from_slice(&[-0.1, -0.2, -0.3]);

        let mut frames = Vec::new();
        append_frame_samples(&audio, 2, &mut frames).unwrap();

        // L/R が交互に並んだインターリーブになっていること（右が 0.0 に潰れていない）。
        assert_eq!(frames, vec![0.1, -0.1, 0.2, -0.2, 0.3, -0.3]);
    }

    /// Opt-in real-asset regression; copyrighted BMS assets stay outside the repo.
    #[test]
    #[ignore = "set BMZ_PCM_REGRESSION_CHART to a The Formula BMS path"]
    fn formula_pcm_regression() {
        use crate::engine::AudioEngine;
        use crate::loader::{LoadedSampleStatus, load_chart_samples};
        use crate::loudness::{analyze_chart_loudness, play_normalization_gain_for_analysis};
        use crate::queue::ScheduledSound;

        let path = std::path::PathBuf::from(std::env::var_os("BMZ_PCM_REGRESSION_CHART").unwrap());
        let source = path.parent().unwrap().join("bassl - Marker #8.ogg");
        bmz_ffmpeg::ensure_init().unwrap();
        let raw = decode_audio(
            &source,
            None,
            AudioDecodeLimits::default(),
            &mut DecodeReservation::new(None),
        )
        .unwrap();
        let raw_peak = raw.frames.iter().fold(0.0f32, |peak, v| peak.max(v.abs()));
        assert!(raw_peak > 1_000.0, "fixture must reproduce corrupt PCM: {raw_peak}");
        let repaired = FfmpegSampleLoader::default().load(&source).unwrap();
        let repaired_peak = repaired.frames.iter().fold(0.0f32, |peak, v| peak.max(v.abs()));
        let replaced = raw.frames.iter().zip(&repaired.frames).filter(|(a, b)| a != b).count();
        assert!(replaced > 0);
        assert!(
            repaired
                .frames
                .iter()
                .all(|v| v.is_finite() && v.abs() <= crate::sample::MAX_PCM_AMPLITUDE)
        );
        assert_eq!(raw.frames.len(), repaired.frames.len());
        for (&raw, &safe) in raw.frames.iter().zip(&repaired.frames) {
            if raw.is_finite() && raw.abs() <= crate::sample::MAX_PCM_AMPLITUDE {
                assert_eq!(raw, safe);
            }
        }

        let chart = bmz_chart::import::import_chart(&path, Some(0), false).unwrap().chart;
        let asset = chart
            .sounds
            .iter()
            .find(|s| s.path.file_name().unwrap() == "bassl - Marker #8.wav")
            .unwrap();
        assert!(
            chart.bgm_events.iter().any(|e| e.sound == asset.id)
                || chart
                    .lane_notes
                    .iter()
                    .flatten()
                    .any(|n| n.sound == Some(asset.id) || n.layered_sounds.contains(&asset.id))
        );
        let mut engine = AudioEngine::new(48_000);
        let reports =
            load_chart_samples(&mut engine, &chart, &mut FfmpegSampleLoader::default()).unwrap();
        assert!(
            reports
                .iter()
                .any(|r| r.path == source && matches!(r.status, LoadedSampleStatus::Loaded))
        );
        assert!(
            reports.iter().all(|r| matches!(r.status, LoadedSampleStatus::Loaded)),
            "failed loads: {:?}",
            reports
                .iter()
                .filter(|r| !matches!(r.status, LoadedSampleStatus::Loaded))
                .collect::<Vec<_>>()
        );
        let analysis = analyze_chart_loudness(&chart, &engine.samples, 48_000).unwrap();
        let gain = play_normalization_gain_for_analysis(analysis);
        assert!((0.03..=1.0).contains(&gain), "gain must remain above -30.46 dB: {gain}");
        let mut events = Vec::new();
        for event in &chart.bgm_events {
            events.push((event.time, event.sound));
        }
        for note in chart.lane_notes.iter().flatten() {
            if let Some(sound) = note.sound {
                events.push((note.time, sound));
            }
            for &sound in &note.layered_sounds {
                events.push((note.time, sound));
            }
        }
        for volume in [1.0, gain] {
            let mut playback = AudioEngine::new(48_000);
            playback.samples = engine.samples.clone();
            playback.schedule_all(events.iter().map(|(time, sound)| {
                ScheduledSound::one_shot(
                    (time.0.max(0) as u64 * 48_000) / 1_000_000,
                    *sound,
                    volume,
                    0.0,
                )
            }));
            let mut output = vec![0.0; 4096];
            let mut energy = 0.0f64;
            let end = (chart.end_time.0.max(0) as u64 * 48_000) / 1_000_000 + 48_000;
            for start in (0..end).step_by(2048) {
                playback.render_stereo(start, &mut output);
                assert!(output.iter().all(|v| v.is_finite() && v.abs() < 100.0));
                energy += output.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
            }
            let rms = (energy / (end * 2) as f64).sqrt();
            assert!(rms > 0.005, "rendered chart must be audible: rms={rms}");
            eprintln!("render volume={volume:.6} rms={rms:.6}");
        }
        eprintln!(
            "raw_peak={raw_peak} repaired_peak={repaired_peak} replaced={replaced} loaded={} analysis={analysis:?} gain={gain} gain_db={}",
            reports.len(),
            20.0 * gain.log10()
        );
    }

    #[test]
    fn ffmpeg_loader_decodes_pcm16_wav() {
        let path = write_pcm16_wav(&[0, 16_384, -16_384, i16::MAX]);
        let mut loader = FfmpegSampleLoader::default();

        let sample = loader.load(&path).unwrap();

        assert_eq!(sample.channels, 1);
        assert_eq!(sample.sample_rate, 44_100);
        assert_eq!(sample.frames.len(), 4);
        assert!((sample.frames[0]).abs() < 1e-4);
        assert!((sample.frames[1] - 0.5).abs() < 1e-3);
        assert!((sample.frames[2] + 0.5).abs() < 1e-3);

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_wav_fast_path_decodes_supported_pcm() {
        let path = write_pcm16_wav(&[0, 16_384, -16_384, i16::MAX]);

        let sample = try_load_native_wav(
            &path,
            AudioDecodeLimits::default(),
            &mut DecodeReservation::new(None),
        )
        .unwrap()
        .unwrap();

        assert_eq!(sample.channels, 1);
        assert_eq!(sample.sample_rate, 44_100);
        assert_eq!(sample.frames.len(), 4);
        assert!((sample.frames[1] - 0.5).abs() < 1e-3);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_wav_fast_path_matches_ffmpeg_pcm_output() {
        let path = write_pcm16_wav(&[0, 16_384, -16_384, i16::MAX]);

        let native = try_load_native_wav(
            &path,
            AudioDecodeLimits::default(),
            &mut DecodeReservation::new(None),
        )
        .unwrap()
        .unwrap();
        bmz_ffmpeg::ensure_init().unwrap();
        let ffmpeg = decode_audio(
            &path,
            None,
            AudioDecodeLimits::default(),
            &mut DecodeReservation::new(None),
        )
        .unwrap();

        assert_eq!(native.channels, ffmpeg.channels);
        assert_eq!(native.sample_rate, ffmpeg.sample_rate);
        assert_eq!(native.frames.len(), ffmpeg.frames.len());
        for (native, ffmpeg) in native.frames.iter().zip(&ffmpeg.frames) {
            assert!((native - ffmpeg).abs() < 1e-6);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn ffmpeg_loader_discards_incomplete_pcm16_sample_byte() {
        let path = write_pcm16_wav_data(&[0, 0, 0xff, 0x7f, 0x12]);
        let mut loader = FfmpegSampleLoader::default();

        assert!(
            try_load_native_wav(
                &path,
                AudioDecodeLimits::default(),
                &mut DecodeReservation::new(None)
            )
            .unwrap()
            .is_none()
        );
        let sample = loader.load(&path).unwrap();

        assert_eq!(sample.channels, 1);
        assert_eq!(sample.frames.len(), 2);
        assert!((sample.frames[0]).abs() < 1e-4);
        assert!((sample.frames[1] - 1.0).abs() < 1e-3);

        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn ffmpeg_loader_discards_incomplete_pcm16_stereo_frame() {
        let path = write_pcm16_wav_data_with_channels(&[0, 0, 0xff, 0x7f, 0x12, 0x34], 2);
        let mut loader = FfmpegSampleLoader::default();

        assert!(
            try_load_native_wav(
                &path,
                AudioDecodeLimits::default(),
                &mut DecodeReservation::new(None)
            )
            .unwrap()
            .is_none()
        );
        let sample = loader.load(&path).unwrap();

        assert_eq!(sample.channels, 2);
        assert_eq!(sample.frames.len(), 2);
        assert!((sample.frames[0]).abs() < 1e-4);
        assert!((sample.frames[1] - 1.0).abs() < 1e-3);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn ffmpeg_loader_reports_stream_duration_without_decoding_samples() {
        let path = write_pcm16_wav(&vec![0; 44_100]);
        let mut loader = FfmpegSampleLoader::default();

        let duration_ms = loader.duration_ms_hint(&path).unwrap();

        assert_eq!(duration_ms, 1_000);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn ffmpeg_loader_can_yield_between_background_decode_packets() {
        assert_eq!(
            FfmpegSampleLoader::with_packet_yield_interval(8).packet_yield_interval,
            Some(8)
        );
        assert_eq!(FfmpegSampleLoader::with_packet_yield_interval(0).packet_yield_interval, None);
    }
}
