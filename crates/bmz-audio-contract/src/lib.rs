//! プレイ用の音声時計と再生スケジュールの共有契約。
//!
//! オーディオデバイス・デコード・FFmpeg には依存しない。
//!
//! # データの流れ
//!
//! 1. `GameSession` が譜面の時刻に応じた発音を [`queue::ScheduledSound`] として
//!    [`queue::AudioScheduler`]（通常は [`queue::ScheduledSoundQueue`]）へ積む
//! 2. `GameplayRuntime` がフレームの最後に予約をまとめて
//!    [`PlaybackAudioSink::try_schedule_all`] へ渡す。実装はエンジンのコマンドキューで、
//!    受け付けられなかった分はそのまま返す
//! 3. 音声 callback が [`queue::ScheduledSoundQueue::resolve_times`] で期限を出力
//!    フレームへ解決して鳴らす
//!
//! [`clock::AudioClock`] は譜面時刻・出力フレーム・システム時刻の換算と再生速度を
//! 持ち、判定・描画・音声が同じ時計を共有する。
//!
//! [`queue::ScheduledSoundQueue::resolve_times`]、[`queue::retime_output_frame`]、
//! [`clock::duration_to_frames`]、[`clock::output_gap_tolerance`] はバックエンド
//! （`bmz-audio`）向けで、ゲームプレイは使わない。別 crate に分かれたため `pub` に
//! している。

pub mod clock;
pub mod queue;
mod sink;

pub use sink::PlaybackAudioSink;

/// 正規化の最大増幅量（+7 dB）。長押しやシークで復帰する音にも同じ上限を使う。
pub const MAX_PLAY_GAIN: f32 = 2.238_721_1;
