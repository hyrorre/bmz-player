use bmz_core::ids::NoteId;

use crate::queue::ScheduledSound;

/// ゲームプレイが 1 フレーム分の音声を送り出すための再生先契約。
///
/// ゲームプレイは毎フレームこの trait だけを通して音声に触れる。実装は
/// gameplay 専用スレッドから呼ばれるので、ロック待ちや I/O でブロックしない。
/// `bmz-audio` の実装は audio callback との競合を `try_lock` の失敗として返す。
///
/// 途中 FAILED 時の停止の仕様は `docs/gameplay-runtime.md` の「途中FAILED時の譜面音声」。
pub trait PlaybackAudioSink {
    /// reservation を一度に渡す。全件を受け付けたら `Ok(())`、1 件も受け付けなかった
    /// ときは受け取った `Vec` をそのまま `Err` で返す。部分受け入れはないので、
    /// 呼び出し側は返された分を元の順でキューへ戻せる。
    fn try_schedule_all(&self, sounds: Vec<ScheduledSound>) -> Result<(), Vec<ScheduledSound>>;

    /// ノーツの音量変更を反映する。`false` は今回受け付けられなかったことを表し、
    /// 呼び出し側は同じ要求を次のフレームへ持ち越す。停止済みや廃棄済みの再生元は
    /// 常に `false` を返す。
    fn set_note_volume(&self, id: NoteId, volume: f32) -> bool;

    /// この再生元の譜面音声を恒久的に停止する。有界のコマンドキューとは別のフラグで、
    /// 以後のコマンドを全て拒否する。再プレイには新しい handle を使う。
    /// 繰り返し呼んでも安全。
    fn stop_playback(&self);
}
