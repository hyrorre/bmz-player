use std::path::{Path, PathBuf};

/// beatoraja `AudioDriver.getPaths()` と同じ `#WAV` 拡張子探索順。
pub const BEATORAJA_SOUND_EXTENSIONS: &[&str] = &["wav", "flac", "ogg", "mp3"];

/// `#WAV` 指定パスから、存在する音声候補を beatoraja と同じ順で返す。
///
/// 指定ファイルが存在する場合も先頭候補に入れ、その後に同じ stem の別拡張子を
/// `wav -> flac -> ogg -> mp3` で追加する。書庫内のパスは読み込み済みの書庫一覧で判定する。
pub fn sound_asset_candidates(path: &Path) -> Vec<PathBuf> {
    sound_candidates_with(&Default::default(), path).collect()
}

/// Finds the first candidate without stat-ing later fallbacks. A decoder that
/// fails must then request the full list to retain beatoraja's fallback order.
pub fn first_sound_asset_candidate(path: &Path) -> Option<PathBuf> {
    sound_candidates_with(&Default::default(), path).next()
}

/// Share the resolver across a batch, stopping at the first successful decode.
pub fn sound_candidates_with<'a>(
    resolver: &'a bmz_song_resource::FileResolver,
    path: &'a Path,
) -> impl Iterator<Item = PathBuf> + 'a {
    let original_ext = path.extension().and_then(|ext| ext.to_str());
    let declared = resolver.resolve(path);
    // On case-sensitive volumes a corrupt a.WAV and a valid a.wav may
    // coexist. Keep the original lowercase retry, skipping resolved aliases.
    let retry_of = declared
        .as_ref()
        .filter(|_| original_ext.is_some_and(|ext| ext.bytes().any(|b| b.is_ascii_uppercase())))
        .cloned();
    declared.into_iter().chain(
        BEATORAJA_SOUND_EXTENSIONS
            .iter()
            .copied()
            .filter(move |extension| original_ext != Some(*extension))
            .filter_map(move |extension| resolver.resolve(&path.with_extension(extension)))
            .filter(move |candidate| Some(candidate) != retry_of.as_ref()),
    )
}

pub fn sound_asset_exists(path: &Path) -> bool {
    first_sound_asset_candidate(path).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_case_archive_retries_only_distinct_audio_entries() {
        let set = std::sync::Arc::new(bmz_song_resource::SongResourceSet::new(
            "case-retry.zip",
            "audio",
            ["Song/A.WAV".into(), "Song/A.OGG".into()],
        ));
        bmz_song_resource::install(set.clone());
        assert_eq!(
            sound_asset_candidates(&set.path("song/a.WAV")),
            [set.path("Song/A.WAV"), set.path("Song/A.OGG")]
        );
    }

    #[test]
    fn candidates_follow_beatoraja_audio_order() {
        let temp = temp_dir("audio-order");
        let dir = temp.path().to_path_buf();
        let requested = dir.join("foo.wav");
        let flac = dir.join("foo.flac");
        let ogg = dir.join("foo.ogg");
        let mp3 = dir.join("foo.mp3");
        std::fs::write(&ogg, b"dummy").unwrap();
        std::fs::write(&flac, b"dummy").unwrap();
        std::fs::write(&mp3, b"dummy").unwrap();

        assert_eq!(first_sound_asset_candidate(&requested), Some(flac.clone()));
        assert_eq!(sound_asset_candidates(&requested), vec![flac, ogg, mp3]);
    }

    #[test]
    fn candidates_keep_declared_file_first() {
        let temp = temp_dir("declared-first");
        let dir = temp.path().to_path_buf();
        let requested = dir.join("foo.ogg");
        let wav = dir.join("foo.wav");
        std::fs::write(&requested, b"dummy").unwrap();
        std::fs::write(&wav, b"dummy").unwrap();

        assert_eq!(first_sound_asset_candidate(&requested), Some(requested.clone()));
        assert_eq!(sound_asset_candidates(&requested), vec![requested, wav]);
    }

    #[test]
    fn missing_path_without_fallback_has_no_candidates() {
        let temp = temp_dir("missing");
        let dir = temp.path().to_path_buf();

        assert!(sound_asset_candidates(&dir.join("missing.wav")).is_empty());
    }

    #[test]
    fn resource_case_nested_names_and_extension_order() {
        let root = temp_dir("case");
        let dir = root.path().join("Music.V2/音Sound");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["Kick.WaV", "BGM.OGG", "Bgm.FlAc", "test.wav", "HEY.WAV"] {
            std::fs::write(dir.join(name), name).unwrap();
        }
        let base = root.path().join("music.v2/音sound");
        for (requested, expected) in [
            ("kick.wav", "Kick.WaV"),
            ("bgm.wav", "Bgm.FlAc"),
            ("bgm.ogg", "BGM.OGG"),
            ("test.WAV", "test.wav"),
            ("HEY.wav", "HEY.WAV"),
        ] {
            let found = first_sound_asset_candidate(&base.join(requested)).unwrap();
            assert_eq!(std::fs::read_to_string(found).unwrap(), expected);
        }
        if !dir.join("kick.wav").exists() {
            std::fs::write(dir.join("kick.wav"), "exact").unwrap();
            assert_eq!(
                first_sound_asset_candidate(&dir.join("kick.wav")).unwrap(),
                dir.join("kick.wav")
            );
            assert_eq!(
                first_sound_asset_candidate(&base.join("kick.wav")).unwrap(),
                dir.join("kick.wav")
            );
            assert_eq!(
                first_sound_asset_candidate(&dir.join("KICK.WAV")).unwrap(),
                dir.join("Kick.WaV")
            );
        }
    }

    fn temp_dir(label: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(&format!("bmz-chart-sound-asset-{label}-"))
            .tempdir()
            .unwrap()
    }
}
