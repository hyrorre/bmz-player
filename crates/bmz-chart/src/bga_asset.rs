use std::path::{Path, PathBuf};

use crate::model::BgaAssetKind;

pub const BEATORAJA_BGA_VIDEO_EXTENSIONS: &[&str] =
    &["mp4", "wmv", "m4v", "webm", "mpg", "mpeg", "m1v", "m2v", "avi"];
pub const BMZ_EXTRA_BGA_VIDEO_EXTENSIONS: &[&str] = &["mkv", "mov"];
pub const BEATORAJA_BGA_IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "gif", "bmp", "png", "tga"];
/// beatoraja reads a declared `.webp` as-is but never substitutes it for another extension.
pub const BMZ_EXTRA_BGA_IMAGE_EXTENSIONS: &[&str] = &["webp"];

pub fn bga_asset_kind(path: &Path) -> BgaAssetKind {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some(extension) if is_bga_video_extension(extension) => BgaAssetKind::Video,
        _ => BgaAssetKind::Static,
    }
}

pub fn is_bga_video_extension(extension: &str) -> bool {
    BEATORAJA_BGA_VIDEO_EXTENSIONS
        .iter()
        .chain(BMZ_EXTRA_BGA_VIDEO_EXTENSIONS.iter())
        .any(|candidate| extension.eq_ignore_ascii_case(candidate))
}

pub fn resolve_bga_asset_path(base_dir: &Path, declared: &Path) -> Option<PathBuf> {
    resolve_bga_with(&Default::default(), base_dir, declared)
}

pub fn resolve_bga_with(
    resolver: &bmz_song_resource::FileResolver,
    base_dir: &Path,
    declared: &Path,
) -> Option<PathBuf> {
    let base = base_dir.join(declared);
    let extension = declared.extension().and_then(|ext| ext.to_str());
    let existing = resolver.resolve(&base);
    if let Some(ext) = extension
        && existing.is_some()
    {
        // The extension order outranks path spelling. At the declared
        // extension's position, retain the original (possibly mixed) case.
        let order = if is_beatoraja_video_extension(ext) {
            BEATORAJA_BGA_VIDEO_EXTENSIONS
        } else if is_beatoraja_image_extension(ext) {
            BEATORAJA_BGA_IMAGE_EXTENSIONS
        } else {
            return existing;
        };
        return order
            .iter()
            .take_while(|other| !ext.eq_ignore_ascii_case(other))
            .find_map(|other| resolver.resolve(&base.with_extension(other)))
            .or(existing);
    }

    BEATORAJA_BGA_VIDEO_EXTENSIONS
        .iter()
        .chain(BMZ_EXTRA_BGA_VIDEO_EXTENSIONS)
        .chain(BEATORAJA_BGA_IMAGE_EXTENSIONS)
        .chain(BMZ_EXTRA_BGA_IMAGE_EXTENSIONS)
        .find_map(|ext| resolver.resolve(&base.with_extension(ext)))
        .or(existing)
}

fn is_beatoraja_video_extension(extension: &str) -> bool {
    BEATORAJA_BGA_VIDEO_EXTENSIONS.iter().any(|candidate| extension.eq_ignore_ascii_case(candidate))
}

fn is_beatoraja_image_extension(extension: &str) -> bool {
    BEATORAJA_BGA_IMAGE_EXTENSIONS.iter().any(|candidate| extension.eq_ignore_ascii_case(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_declared_image_to_same_stem_image_by_beatoraja_order() {
        let temp = temp_dir("image-order");
        let dir = temp.path().to_path_buf();
        std::fs::write(dir.join("bga.png"), b"png").unwrap();

        let resolved = resolve_bga_asset_path(&dir, Path::new("bga.bmp"));

        assert_eq!(resolved.as_deref(), Some(dir.join("bga.png").as_path()));
    }

    #[test]
    fn resolves_existing_declared_image_by_beatoraja_order() {
        let temp = temp_dir("existing-image-order");
        let dir = temp.path().to_path_buf();
        std::fs::write(dir.join("bga.bmp"), b"bmp").unwrap();
        std::fs::write(dir.join("bga.jpg"), b"jpg").unwrap();

        let resolved = resolve_bga_asset_path(&dir, Path::new("bga.bmp"));

        assert_eq!(resolved.as_deref(), Some(dir.join("bga.jpg").as_path()));
    }

    #[test]
    fn resolves_declared_video_to_same_stem_video_by_beatoraja_order() {
        let temp = temp_dir("video-order");
        let dir = temp.path().to_path_buf();
        std::fs::write(dir.join("movie.mp4"), b"mp4").unwrap();
        std::fs::write(dir.join("movie.avi"), b"avi").unwrap();

        let resolved = resolve_bga_asset_path(&dir, Path::new("movie.mpg"));

        assert_eq!(resolved.as_deref(), Some(dir.join("movie.mp4").as_path()));
    }

    #[test]
    fn resolves_existing_declared_video_by_beatoraja_order() {
        let temp = temp_dir("existing-video-order");
        let dir = temp.path().to_path_buf();
        std::fs::write(dir.join("movie.mpg"), b"mpg").unwrap();
        std::fs::write(dir.join("movie.mp4"), b"mp4").unwrap();

        let resolved = resolve_bga_asset_path(&dir, Path::new("movie.mpg"));

        assert_eq!(resolved.as_deref(), Some(dir.join("movie.mp4").as_path()));
    }

    #[test]
    fn resolves_missing_declared_path_to_video_before_image() {
        let temp = temp_dir("missing-video-first");
        let dir = temp.path().to_path_buf();
        std::fs::write(dir.join("asset.png"), b"png").unwrap();
        std::fs::write(dir.join("asset.webm"), b"webm").unwrap();

        let resolved = resolve_bga_asset_path(&dir, Path::new("asset.bmp"));

        assert_eq!(resolved.as_deref(), Some(dir.join("asset.webm").as_path()));
    }

    #[test]
    fn resolves_missing_declared_image_to_webp_after_beatoraja_images() {
        let temp = temp_dir("webp-fallback");
        let dir = temp.path().to_path_buf();
        std::fs::write(dir.join("bga.webp"), b"webp").unwrap();
        std::fs::write(dir.join("both.webp"), b"webp").unwrap();
        std::fs::write(dir.join("both.tga"), b"tga").unwrap();

        let webp = resolve_bga_asset_path(&dir, Path::new("bga.bmp"));
        let beatoraja_first = resolve_bga_asset_path(&dir, Path::new("both.bmp"));
        let declared = resolve_bga_asset_path(&dir, Path::new("both.webp"));

        assert_eq!(webp.as_deref(), Some(dir.join("bga.webp").as_path()));
        assert_eq!(beatoraja_first.as_deref(), Some(dir.join("both.tga").as_path()));
        assert_eq!(declared.as_deref(), Some(dir.join("both.webp").as_path()));
        assert_eq!(bga_asset_kind(Path::new("bga.webp")), BgaAssetKind::Static);
    }

    #[test]
    fn classifies_beatoraja_video_extensions() {
        for extension in ["m4v", "webm", "m1v", "m2v"] {
            assert_eq!(
                bga_asset_kind(Path::new(&format!("movie.{extension}"))),
                BgaAssetKind::Video
            );
        }
    }

    #[test]
    fn keeps_bmz_extra_video_extensions() {
        assert_eq!(bga_asset_kind(Path::new("movie.mkv")), BgaAssetKind::Video);
        assert_eq!(bga_asset_kind(Path::new("movie.mov")), BgaAssetKind::Video);
    }

    #[test]
    fn resource_case_respects_declared_kind_and_extension_order() {
        let root = temp_dir("case");
        let dir = root.path().join("Layer.V2");
        std::fs::create_dir(&dir).unwrap();
        for name in [
            "a.PNG",
            "a.jpg",
            "a.MP4",
            "Miss.PnG",
            "Miss.Mp4",
            "clip.v2.MoV",
            "clip.v2.WeBP",
            "only.MkV",
        ] {
            std::fs::write(dir.join(name), name).unwrap();
        }
        for (requested, expected) in [
            ("a.PNG", "a.jpg"),
            ("a.png", "a.jpg"),
            ("miss.png", "Miss.PnG"),
            ("miss.bmp", "Miss.Mp4"),
            ("miss", "Miss.Mp4"),
            ("clip.v2.png", "clip.v2.MoV"),
            ("clip.v2.webp", "clip.v2.WeBP"),
            ("only", "only.MkV"),
        ] {
            let found = resolve_bga_asset_path(root.path(), &Path::new("layer.v2").join(requested))
                .unwrap();
            assert_eq!(std::fs::read_to_string(found).unwrap(), expected);
        }
    }

    fn temp_dir(label: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(&format!("bmz-bga-asset-{label}-")).tempdir().unwrap()
    }
}
