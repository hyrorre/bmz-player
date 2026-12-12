//! 「保存先」の「キャッシュを削除」。BMZ が作り直せるキャッシュだけを消す。
//!
//! キャッシュの保存先は `BMZ_CACHE_DIR` で他のアプリと共有するフォルダにもできるため、
//! フォルダごと消したり、知らないファイルを消したりはしない。消すのは次のものだけ:
//!
//! - 書庫から取り出した選曲画面の画像・プレビュー・テキスト（`song-archive-assets`）
//! - システム BGM の音量解析の結果
//! - 古い更新ファイル（`updates`。使用中・ダウンロード中のものは更新の処理が残す）
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::paths::is_link_or_reparse_point;

/// 消している途中の書庫アセットを置く名前の接頭辞。途中で終了して残ったものも次回消す。
const DELETING_PREFIX: &str = ".song-archive-assets-deleting-";
/// 専用の子フォルダを目印にする。共有先で外側の名前が偶然一致しても、他の中身は消さない。
const PENDING_ASSETS: &str = ".bmz-archive-assets-v1";

static NEXT_DELETING: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CacheCleanup {
    /// 消したファイルの合計サイズ。
    pub removed_bytes: u64,
    /// 消せなかったもの（パスと理由）。
    pub failures: Vec<String>,
}

/// `cache_dir` の中の、作り直せるキャッシュを消す。消せないファイル（Windows で開かれている
/// ものなど）は飛ばして続ける。
pub fn clean_cache(cache_dir: &Path, current_version: &str) -> CacheCleanup {
    let mut result = CacheCleanup::default();
    if !is_plain_dir(cache_dir) {
        return result;
    }
    // 先に別名へ移す。選曲画面が同時に取り出しても、新しいフォルダに作るので混ざらない。
    let assets = cache_dir.join(crate::song_archive::ASSET_CACHE_DIR);
    if is_plain_dir(&assets) {
        let deleting = cache_dir.join(deleting_dir_name(
            std::process::id(),
            NEXT_DELETING.fetch_add(1, Ordering::Relaxed),
        ));
        // 既存の同名フォルダには移動しない。移動できない場合は元の場所で削除する。
        if std::fs::create_dir(&deleting).is_err() {
            remove_tree(&assets, &mut result);
        } else if std::fs::rename(&assets, deleting.join(PENDING_ASSETS)).is_err() {
            let _ = std::fs::remove_dir(&deleting);
            remove_tree(&assets, &mut result);
        }
    }
    if let Ok(entries) = std::fs::read_dir(cache_dir) {
        for entry in entries.flatten() {
            if entry.file_name().to_str().is_some_and(is_deleting_dir_name)
                && is_plain_dir(&entry.path())
            {
                let pending = entry.path().join(PENDING_ASSETS);
                if is_plain_dir(&pending) {
                    remove_tree(&pending, &mut result);
                    // 空になったときだけ外側も片付ける。
                    let _ = std::fs::remove_dir(entry.path());
                }
            }
        }
    }
    match crate::system_sound_manager::remove_system_bgm_loudness_cache(cache_dir) {
        Ok(removed) => result.removed_bytes += removed.unwrap_or(0),
        Err(error) => result.failures.push(format!("system BGM loudness cache: {error}")),
    }
    let updates = cache_dir.join("updates");
    let before = tree_size(&updates);
    if let Err(error) = bmz_updater::cleanup::prune_update_cache_dir(cache_dir, current_version) {
        result.failures.push(format!("{}: {error:#}", updates.display()));
    }
    result.removed_bytes += before.saturating_sub(tree_size(&updates));
    result
}

fn deleting_dir_name(pid: u32, sequence: u64) -> String {
    format!("{DELETING_PREFIX}{pid}-{sequence}")
}

fn is_deleting_dir_name(name: &str) -> bool {
    let Some((pid, sequence)) = name.strip_prefix(DELETING_PREFIX).and_then(|s| s.split_once('-'))
    else {
        return false;
    };
    let (Ok(pid), Ok(sequence)) = (pid.parse(), sequence.parse()) else {
        return false;
    };
    // 共有先では、符号やゼロ埋めなど BMZ が生成しない表記も除外する。
    pid != 0 && name == deleting_dir_name(pid, sequence)
}

fn is_plain_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_dir() && !is_link_or_reparse_point(&metadata))
}

/// Unix の内部リンクはリンクだけを消す。Windows の再解析ポイントは種類を問わず残す。
fn remove_tree(path: &Path, result: &mut CacheCleanup) {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => return result.failures.push(format!("{}: {error}", path.display())),
    };
    #[cfg(windows)]
    if is_link_or_reparse_point(&metadata) {
        result.failures.push(format!("{}: skipped reparse point", path.display()));
        return;
    }
    if metadata.is_dir() {
        if let Ok(entries) = std::fs::read_dir(path) {
            let children: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
            for child in children {
                remove_tree(&child, result);
            }
        }
        match std::fs::remove_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => result.failures.push(format!("{}: {error}", path.display())),
        }
    } else {
        // 同じキャッシュを使う別の BMZ が同時に消している場合は、もう無いことがある。
        match std::fs::remove_file(path) {
            Ok(()) if metadata.is_file() => result.removed_bytes += metadata.len(),
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => result.failures.push(format!("{}: {error}", path.display())),
        }
    }
}

fn tree_size(path: &Path) -> u64 {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if is_link_or_reparse_point(&metadata) {
        return 0;
    }
    if !metadata.is_dir() {
        return if metadata.is_file() { metadata.len() } else { 0 };
    }
    std::fs::read_dir(path)
        .map(|entries| entries.flatten().map(|entry| tree_size(&entry.path())).sum())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
