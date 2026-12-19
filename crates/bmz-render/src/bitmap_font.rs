use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use encoding_rs::SHIFT_JIS;

use crate::assets::{RgbaImageAsset, load_static_rgba_image};

mod fallback_style;
pub use fallback_style::{BitmapFallbackOutline, BitmapFallbackStyle};

#[derive(Debug, Clone, PartialEq)]
pub struct BitmapFont {
    pub size: i32,
    pub line_height: i32,
    pub base: i32,
    pub ascent: f32,
    pub scale_width: u32,
    pub scale_height: u32,
    // Fonts are shared by the decoded cache and renderer. Large CIM page sets
    // must not duplicate their pixels when a cached font is installed again.
    pub pages: Arc<HashMap<i32, BitmapFontPage>>,
    pub glyphs: Arc<HashMap<char, BitmapFontGlyph>>,
    /// ページ画像から推定した、欠字をベクターフォントで描くときの塗りと縁取り。
    /// スキンの文字色で塗る白いフォントや推定できないフォントでは None。
    pub fallback_style: Option<Arc<BitmapFallbackStyle>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BitmapFontPage {
    pub id: i32,
    pub path: PathBuf,
    pub image: RgbaImageAsset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitmapFontGlyph {
    pub id: char,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub xoffset: i32,
    pub yoffset: i32,
    pub xadvance: i32,
    pub page: i32,
}

pub fn load_bitmap_font(path: &Path) -> Result<BitmapFont> {
    load_bitmap_font_resolving(path, &|page| Ok(Some(resolve_case_insensitive_path(page))))
}

/// Keep the skin resolver in the decode path, including nested page reads.
pub fn load_bitmap_font_with_context(
    path: &Path,
    context: &bmz_skin_assets::SkinPathContext,
) -> Result<BitmapFont> {
    let path = context.resolve_asset(&path.to_string_lossy())?;
    let lr2 = is_lr2_font(&path);
    load_bitmap_font_resolving(&path, &|page| {
        if lr2 {
            context.resolve_optional_asset(&page.to_string_lossy())
        } else {
            context.resolve_asset(&page.to_string_lossy()).map(Some)
        }
    })
}

fn is_lr2_font(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("lr2font"))
}

fn load_bitmap_font_resolving(
    path: &Path,
    resolve_page: &impl Fn(&Path) -> Result<Option<PathBuf>>,
) -> Result<BitmapFont> {
    let bytes = bmz_skin_assets::read(path)
        .with_context(|| format!("failed to read bitmap font: {}", path.display()))?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    if is_lr2_font(path) {
        let (text, _, _) = SHIFT_JIS.decode(&bytes);
        parse_lr2_bitmap_font(&text, base_dir, resolve_page)
    } else {
        parse_bitmap_font(&String::from_utf8_lossy(&bytes), base_dir, resolve_page)
    }
    .with_context(|| format!("failed to parse bitmap font: {}", path.display()))
}

/// Resolve page dependencies without decoding their pixels, for cache validation.
pub fn bitmap_font_page_paths(path: &Path) -> Result<Vec<PathBuf>> {
    Ok(bitmap_font_raw_page_paths(path)?
        .into_iter()
        .map(|path| resolve_case_insensitive_path(&path))
        .collect())
}

/// Validate every nested page before directory enumeration or image decoding.
pub fn bitmap_font_page_paths_with_context(
    path: &Path,
    context: &bmz_skin_assets::SkinPathContext,
) -> Result<Vec<PathBuf>> {
    let path = context.resolve_asset(&path.to_string_lossy())?;
    let lr2 = is_lr2_font(&path);
    let mut pages = Vec::new();
    for page in bitmap_font_raw_page_paths(&path)? {
        if lr2 {
            if let Some(page) = context.resolve_optional_asset(&page.to_string_lossy())? {
                pages.push(page);
            }
        } else {
            pages.push(context.resolve_asset(&page.to_string_lossy())?);
        }
    }
    Ok(pages)
}

fn bitmap_font_raw_page_paths(path: &Path) -> Result<Vec<PathBuf>> {
    let bytes = bmz_skin_assets::read(path)?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let lr2 = is_lr2_font(path);
    let text = if lr2 { SHIFT_JIS.decode(&bytes).0 } else { String::from_utf8_lossy(&bytes) };
    // Keep every declaration: a missing duplicate #T does not replace a valid
    // earlier page in the LR2 parser, so that earlier dependency must survive.
    let mut paths = Vec::new();
    let mut fnt_pages = HashMap::new();
    for line in text.lines().map(str::trim) {
        if lr2 {
            let fields =
                line.trim_start_matches('\u{feff}').split(',').map(str::trim).collect::<Vec<_>>();
            if fields.first().is_some_and(|command| command.eq_ignore_ascii_case("#T"))
                && let Some((_, path)) = lr2_page_path_raw(&fields, base_dir)
            {
                paths.push(path);
            }
        } else if line.starts_with("page ") {
            let fields = parse_fields(line);
            let id = parse_i32(&fields, "id")?;
            let file =
                fields.get("file").ok_or_else(|| anyhow!("bitmap font page missing file"))?;
            fnt_pages.insert(id, base_dir.join(file.replace('\\', "/")));
        }
    }
    paths.extend(fnt_pages.into_values());
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn lr2_page_path_raw(fields: &[&str], base_dir: &Path) -> Option<(i32, PathBuf)> {
    let page = parse_lr2_font_i32(fields.get(1).copied())?;
    let file = fields.get(2).filter(|file| !file.is_empty())?;
    Some((page, base_dir.join(file.trim_matches('"').replace('\\', "/"))))
}

fn parse_lr2_bitmap_font(
    text: &str,
    base_dir: &Path,
    resolve_page: &impl Fn(&Path) -> Result<Option<PathBuf>>,
) -> Result<BitmapFont> {
    let mut size = 0;
    let mut margin = 0;
    let mut page_paths = HashMap::new();
    let mut glyphs = HashMap::new();

    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let line = line.trim_start_matches('\u{feff}');
        let fields = line.split(',').map(str::trim).collect::<Vec<_>>();
        let command = fields.first().and_then(|field| field.strip_prefix('#')).unwrap_or_default();
        match command.to_ascii_uppercase().as_str() {
            "S" => {
                if let Some(value) = parse_lr2_font_i32(fields.get(1).copied()) {
                    size = value;
                }
            }
            "M" => {
                if let Some(value) = parse_lr2_font_i32(fields.get(1).copied()) {
                    margin = value;
                }
            }
            "T" => {
                let Some((page, path)) = lr2_page_path_raw(&fields, base_dir) else {
                    continue;
                };
                let Some(path) = resolve_page(&path)? else { continue };
                if bmz_skin_assets::is_file(&path) {
                    page_paths.insert(page, path);
                }
            }
            "R" => {
                let values = (1..=6)
                    .map(|index| parse_lr2_font_i32(fields.get(index).copied()).unwrap_or_default())
                    .collect::<Vec<_>>();
                let [code, page, x, y, width, height] = values.as_slice() else {
                    continue;
                };
                if !page_paths.contains_key(page) || *x < 0 || *y < 0 || *width < 0 || *height < 0 {
                    continue;
                }
                for ch in lr2_font_chars(*code) {
                    glyphs.insert(
                        ch,
                        BitmapFontGlyph {
                            id: ch,
                            x: *x as u32,
                            y: *y as u32,
                            width: *width as u32,
                            height: *height as u32,
                            xoffset: 0,
                            yoffset: 0,
                            xadvance: width.saturating_add(margin),
                            page: *page,
                        },
                    );
                }
            }
            _ => {}
        }
    }

    if size <= 0 {
        bail!("LR2 bitmap font size must be positive");
    }
    if page_paths.is_empty() {
        bail!("LR2 bitmap font has no pages");
    }
    let line_height = glyphs
        .values()
        .map(|glyph| glyph.height as i32)
        .max()
        .filter(|height| *height > 0)
        .ok_or_else(|| anyhow!("LR2 bitmap font has no glyphs"))?;
    let base = line_height;
    let ascent = base as f32 - bitmap_font_cap_height(&glyphs, 0);

    let mut pages = HashMap::new();
    let mut scale_width = 0;
    let mut scale_height = 0;
    for (id, path) in page_paths {
        let image = load_static_rgba_image(&path)
            .with_context(|| format!("failed to load bitmap font page: {}", path.display()))?;
        scale_width = scale_width.max(image.width);
        scale_height = scale_height.max(image.height);
        pages.insert(id, BitmapFontPage { id, path, image });
    }

    let fallback_style = fallback_style::estimate_fallback_style(&glyphs, &pages).map(Arc::new);
    Ok(BitmapFont {
        size,
        line_height,
        base,
        ascent,
        scale_width,
        scale_height,
        pages: pages.into(),
        glyphs: glyphs.into(),
        fallback_style,
    })
}

fn parse_lr2_font_i32(value: Option<&str>) -> Option<i32> {
    value?.replace('!', "-").replace(' ', "").parse().ok()
}

fn lr2_font_chars(code: i32) -> Vec<char> {
    if code == 288 {
        return vec!['\u{301c}', '\u{ff5e}'];
    }
    let bytes = if code >= 8127 {
        (code.wrapping_add(49281) as u16).to_be_bytes().to_vec()
    } else if code >= 256 {
        (code.wrapping_add(32832) as u16).to_be_bytes().to_vec()
    } else if code >= 0 {
        vec![code as u8]
    } else {
        return Vec::new();
    };
    let (decoded, had_errors) = SHIFT_JIS.decode_without_bom_handling(&bytes);
    if had_errors { Vec::new() } else { decoded.chars().collect() }
}

fn parse_bitmap_font(
    text: &str,
    base_dir: &Path,
    resolve_page: &impl Fn(&Path) -> Result<Option<PathBuf>>,
) -> Result<BitmapFont> {
    let mut size = 0;
    let mut pad_y = 0;
    let mut line_height = 0;
    let mut base = 0;
    let mut scale_width = 0;
    let mut scale_height = 0;
    let mut page_paths = HashMap::new();
    let mut glyphs = HashMap::new();

    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let fields = parse_fields(line);
        if line.starts_with("info ") {
            size = parse_i32(&fields, "size").unwrap_or_default().unsigned_abs() as i32;
            pad_y = parse_padding_y(&fields).unwrap_or_default();
        } else if line.starts_with("common ") {
            line_height = parse_i32(&fields, "lineHeight")?;
            base = parse_i32(&fields, "base").unwrap_or(line_height);
            scale_width = parse_i32(&fields, "scaleW")?.max(1) as u32;
            scale_height = parse_i32(&fields, "scaleH")?.max(1) as u32;
        } else if line.starts_with("page ") {
            let id = parse_i32(&fields, "id")?;
            let file =
                fields.get("file").ok_or_else(|| anyhow!("bitmap font page missing file"))?;
            let path = resolve_page(&base_dir.join(file.replace('\\', "/")))?
                .context("bitmap font page is missing")?;
            page_paths.insert(id, path);
        } else if line.starts_with("char ") {
            let id = parse_i32(&fields, "id")?;
            let Some(ch) = char::from_u32(id as u32) else {
                continue;
            };
            let glyph = BitmapFontGlyph {
                id: ch,
                x: parse_i32(&fields, "x")?.max(0) as u32,
                y: parse_i32(&fields, "y")?.max(0) as u32,
                width: parse_i32(&fields, "width")?.max(0) as u32,
                height: parse_i32(&fields, "height")?.max(0) as u32,
                xoffset: parse_i32(&fields, "xoffset")?,
                yoffset: parse_i32(&fields, "yoffset")?,
                xadvance: parse_i32(&fields, "xadvance")?,
                page: parse_i32(&fields, "page")?,
            };
            glyphs.insert(ch, glyph);
        }
    }

    if page_paths.is_empty() {
        bail!("bitmap font has no pages");
    }
    if line_height <= 0 {
        bail!("bitmap font lineHeight must be positive");
    }

    let ascent = base as f32 - bitmap_font_cap_height(&glyphs, pad_y);

    let mut pages = HashMap::new();
    for (id, path) in page_paths {
        let image = load_static_rgba_image(&path)
            .with_context(|| format!("failed to load bitmap font page: {}", path.display()))?;
        pages.insert(id, BitmapFontPage { id, path, image });
    }

    let fallback_style = fallback_style::estimate_fallback_style(&glyphs, &pages).map(Arc::new);
    Ok(BitmapFont {
        size,
        line_height,
        base,
        ascent,
        scale_width,
        scale_height,
        pages: pages.into(),
        glyphs: glyphs.into(),
        fallback_style,
    })
}

fn resolve_case_insensitive_path(path: &Path) -> PathBuf {
    // Legacy callers have no SkinPathContext. Use the same deterministic
    // component matching as other assets, preserving missing page names.
    // Keep the ordinary path format used by page lists and cache keys on
    // Windows. Archive entries have logical paths and cannot be canonicalized.
    let Ok(asset) = bmz_skin_assets::SkinAsset::resolve(path) else {
        return path.to_owned();
    };
    if asset.is_archived() {
        return asset.logical_path().to_owned();
    }
    bmz_skin_assets::canonicalize_skin_path(asset.logical_path())
        .unwrap_or_else(|_| path.to_owned())
}

fn parse_fields(line: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    for token in split_fnt_tokens(line).into_iter().skip(1) {
        let Some((key, value)) = token.split_once('=') else {
            continue;
        };
        fields.insert(key.to_string(), value.trim_matches('"').to_string());
    }
    fields
}

fn split_fnt_tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut in_quote = false;
    for ch in line.chars() {
        match ch {
            '"' => {
                in_quote = !in_quote;
                token.push(ch);
            }
            ' ' | '\t' if !in_quote => {
                if !token.is_empty() {
                    tokens.push(std::mem::take(&mut token));
                }
            }
            _ => token.push(ch),
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    tokens
}

fn parse_i32(fields: &HashMap<String, String>, key: &str) -> Result<i32> {
    let value = fields.get(key).ok_or_else(|| anyhow!("bitmap font missing {key}"))?;
    value.parse::<i32>().with_context(|| format!("invalid bitmap font {key}: {value}"))
}

fn parse_padding_y(fields: &HashMap<String, String>) -> Result<i32> {
    let Some(value) = fields.get("padding") else {
        return Ok(0);
    };
    let parts = value
        .split(',')
        .map(|part| part.parse::<i32>())
        .collect::<std::result::Result<Vec<_>, _>>()
        .with_context(|| format!("invalid bitmap font padding: {value}"))?;
    if parts.len() != 4 {
        bail!("invalid bitmap font padding: {value}");
    }
    Ok(parts[0] + parts[2])
}

fn bitmap_font_cap_height(glyphs: &HashMap<char, BitmapFontGlyph>, pad_y: i32) -> f32 {
    const CAP_CHARS: [char; 26] = [
        'M', 'N', 'B', 'D', 'C', 'E', 'F', 'K', 'A', 'G', 'H', 'I', 'J', 'L', 'O', 'P', 'Q', 'R',
        'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z',
    ];
    let cap_height = CAP_CHARS
        .iter()
        .find_map(|ch| glyphs.get(ch).filter(|glyph| glyph.width > 0 && glyph.height > 0))
        .map(|glyph| glyph.height as i32)
        .unwrap_or_else(|| {
            glyphs
                .values()
                .filter(|glyph| glyph.width > 0 && glyph.height > 0)
                .map(|glyph| glyph.height as i32)
                .max()
                .unwrap_or(1)
        });
    (cap_height - pad_y) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_case_font_and_lr2font_pages_resolve_nested_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("Pages")).unwrap();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))
            .save_with_format(root.join("Pages/Ink.PnG"), image::ImageFormat::Png)
            .unwrap();
        let context = bmz_skin_assets::SkinPathContext::for_directory(root).unwrap();
        for (name, text) in [
            (
                "Main.FnT",
                "info size=1\ncommon lineHeight=1 base=1 scaleW=1 scaleH=1\npage id=0 file=pages/ink.png\nchar id=65 x=0 y=0 width=1 height=1 xoffset=0 yoffset=0 xadvance=1 page=0\n",
            ),
            ("Main.LR2Font", "#S,1\n#T,0,pages/ink.png\n#R,65,0,0,0,1,1\n"),
        ] {
            std::fs::write(root.join(name), text).unwrap();
            let path = root.join(name.to_ascii_lowercase());
            let font = load_bitmap_font_with_context(&path, &context).unwrap();
            assert_eq!(font.pages[&0].image.width, 1);
            assert_eq!(load_bitmap_font(&path).unwrap().pages[&0].path, font.pages[&0].path);
            assert_eq!(bitmap_font_page_paths(&path).unwrap(), [font.pages[&0].path.clone()]);
            assert_eq!(
                bitmap_font_page_paths_with_context(&path, &context).unwrap(),
                [font.pages[&0].path.clone()]
            );
        }
    }

    #[test]
    fn lr2_missing_pages_are_optional_but_fnt_pages_are_required() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))
            .save(root.join("p0.tga"))
            .unwrap();
        let path = root.join("font.lr2font");
        let context = bmz_skin_assets::SkinPathContext::for_directory(root).unwrap();
        for missing_id in [1, 0] {
            std::fs::write(&path, format!("#S,1\n#T,0,p0.tga\n#T,{missing_id},missing.tga\n#R,65,0,0,0,1,1\n#R,66,1,0,0,1,1\n")).unwrap();
            let legacy = load_bitmap_font(&path).unwrap();
            let bounded = load_bitmap_font_with_context(&path, &context).unwrap();
            assert_eq!(bounded.pages.len(), 1);
            assert_eq!(bounded.pages[&0].image, legacy.pages[&0].image);
            assert_eq!(bounded.glyphs, legacy.glyphs);
            assert_eq!(
                bitmap_font_page_paths_with_context(&path, &context).unwrap(),
                vec![bmz_skin_assets::canonicalize_skin_path(&root.join("p0.tga")).unwrap()]
            );
        }
        // A page outside the root is still an error even if it is absent.
        std::fs::write(&path, "#S,1\n#T,0,p0.tga\n#T,1,../missing.tga\n#R,65,0,0,0,1,1\n").unwrap();
        assert!(load_bitmap_font_with_context(&path, &context).is_err());
        assert!(bitmap_font_page_paths_with_context(&path, &context).is_err());
        let path = root.join("font.fnt");
        std::fs::write(&path, "info size=1\ncommon lineHeight=1 base=1 scaleW=1 scaleH=1\npage id=0 file=missing.tga\n").unwrap();
        assert!(load_bitmap_font_with_context(&path, &context).is_err());
        assert!(bitmap_font_page_paths_with_context(&path, &context).is_err());
    }

    #[test]
    fn bitmap_font_invalid_style_samples_do_not_prevent_loading() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255; 4]))
            .save(root.join("page.png"))
            .unwrap();
        let path = root.join("font.fnt");
        std::fs::write(
            &path,
            "info face=review size=16\n\
             common lineHeight=20 base=15 scaleW=4 scaleH=4 pages=1\n\
             page id=0 file=page.png\n\
             char id=65 x=0 y=0 width=4 height=4 xoffset=0 yoffset=2147483647 xadvance=4 page=0\n",
        )
        .unwrap();
        let font = load_bitmap_font(&path).unwrap();
        assert_eq!(font.glyphs[&'A'].yoffset, i32::MAX);
        assert!(font.fallback_style.is_none());
    }

    #[test]
    fn bitmap_font_loads_pages_and_glyphs() {
        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        write_test_png(&root.join("font page.png"));
        std::fs::write(
            root.join("font.fnt"),
            r#"info face="test" size=16 padding=0,0,0,0
common lineHeight=20 base=15 scaleW=2 scaleH=2 pages=1 packed=0
page id=0 file="font page.png"
chars count=1
char id=65 x=0 y=0 width=1 height=1 xoffset=1 yoffset=2 xadvance=9 page=0 chnl=0
"#,
        )
        .unwrap();

        let font = load_bitmap_font(&root.join("font.fnt")).unwrap();

        assert_eq!(font.line_height, 20);
        assert_eq!(font.size, 16);
        assert_eq!(font.base, 15);
        assert_eq!(font.ascent, 14.0);
        assert_eq!(font.pages[&0].image.width, 2);
        assert_eq!(font.glyphs[&'A'].xadvance, 9);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bitmap_font_loads_cim_pages_and_shares_decoded_data() {
        use std::io::Write;

        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        let colors = [[12, 34, 56, 78], [90, 123, 200, 255]];
        for (id, color) in colors.iter().enumerate() {
            let file = std::fs::File::create(root.join(format!("page{id}.cim"))).unwrap();
            let mut encoder = flate2::write::ZlibEncoder::new(file, flate2::Compression::default());
            for value in [1_i32, 1, 4] {
                encoder.write_all(&value.to_be_bytes()).unwrap();
            }
            encoder.write_all(color).unwrap();
            encoder.finish().unwrap();
        }
        let path = root.join("font.fnt");
        std::fs::write(
            &path,
            r#"info face="test" size=16 padding=0,0,0,0
common lineHeight=20 base=15 scaleW=1 scaleH=1 pages=2 packed=0
page id=0 file="page0.cim"
page id=1 file="page1.cim"
char id=65 x=0 y=0 width=1 height=1 xoffset=1 yoffset=2 xadvance=9 page=0 chnl=0
char id=66 x=0 y=0 width=1 height=1 xoffset=3 yoffset=4 xadvance=11 page=1 chnl=0
"#,
        )
        .unwrap();
        let font = load_bitmap_font(&path).unwrap();
        assert_eq!(font.pages[&0].image.pixels, colors[0]);
        assert_eq!(font.pages[&1].image.pixels, colors[1]);
        assert_eq!(font.glyphs[&'B'].page, 1);
        assert_eq!(font.glyphs[&'B'].xadvance, 11);
        assert_eq!((font.size, font.base, font.ascent), (16, 15, 14.0));
        assert_eq!(
            bitmap_font_page_paths(&path).unwrap(),
            vec![root.join("page0.cim"), root.join("page1.cim")]
        );
        let cached = font.clone();
        assert!(Arc::ptr_eq(&font.pages, &cached.pages));
        assert!(Arc::ptr_eq(&font.glyphs, &cached.glyphs));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bitmap_font_page_paths_resolve_case_insensitively() {
        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        write_test_png(&root.join("Artist1.png"));
        std::fs::write(
            root.join("artist.fnt"),
            r#"info face="test" size=16 padding=0,0,0,0
common lineHeight=20 base=15 scaleW=2 scaleH=2 pages=1 packed=0
page id=0 file="artist1.png"
chars count=1
char id=65 x=0 y=0 width=1 height=1 xoffset=1 yoffset=2 xadvance=9 page=0 chnl=0
"#,
        )
        .unwrap();

        let font = load_bitmap_font(&root.join("artist.fnt")).unwrap();

        assert_eq!(font.pages[&0].path, root.join("Artist1.png"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bitmap_font_loads_tga_pages() {
        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        write_test_tga(&root.join("font_00.tga"));
        std::fs::write(
            root.join("font.fnt"),
            r#"info face="test" size=16 padding=0,0,0,0
common lineHeight=20 base=15 scaleW=2 scaleH=2 pages=1 packed=0
page id=0 file="font_00.tga"
chars count=1
char id=65 x=0 y=0 width=1 height=1 xoffset=1 yoffset=2 xadvance=9 page=0 chnl=0
"#,
        )
        .unwrap();

        let font = load_bitmap_font(&root.join("font.fnt")).unwrap();

        assert_eq!(font.pages[&0].image.width, 2);
        assert_eq!(font.pages[&0].image.height, 2);
        assert_eq!(font.glyphs[&'A'].xadvance, 9);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lr2_bitmap_font_loads_shift_jis_definition_and_character_map() {
        let root = temp_dir();
        std::fs::create_dir_all(&root).unwrap();
        let page_path = root.join("ページ.TGA");
        write_test_tga(&page_path);
        let definition = r#"// LR2 font
#S,4,
#M,2,
#T,0,ページ.tga
#R,65,0,0,0,1,2,
#R,256,0,0,0,1,2,
#R,288,0,0,0,1,2,
#R,8127,0,0,0,1,2,
"#;
        let (encoded, _, had_errors) = SHIFT_JIS.encode(definition);
        assert!(!had_errors);
        std::fs::write(root.join("font.lr2font"), encoded.as_ref()).unwrap();

        let font = load_bitmap_font(&root.join("font.lr2font")).unwrap();

        assert_eq!(font.size, 4);
        assert_eq!(font.line_height, 2);
        assert_eq!(font.base, 2);
        assert_eq!(font.ascent, 0.0);
        assert_eq!(font.scale_width, 2);
        assert_eq!(font.scale_height, 2);
        assert_eq!(font.pages[&0].path, page_path);
        assert_eq!(font.glyphs[&'A'].xadvance, 3);
        assert!(font.glyphs.contains_key(&'\u{3000}'));
        assert!(font.glyphs.contains_key(&'\u{301c}'));
        assert!(font.glyphs.contains_key(&'\u{ff5e}'));
        assert!(font.glyphs.contains_key(&'\u{6f3e}'));
        std::fs::remove_dir_all(root).unwrap();
    }

    fn temp_dir() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        loop {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir()
                .join(format!("bmz-bitmap-font-test-{}-{stamp}-{id}", std::process::id()));
            // Never share fixtures or cleanup with another test, even if the clock repeats.
            match std::fs::create_dir(&root) {
                Ok(()) => return root,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("failed to create test directory {}: {error}", root.display()),
            }
        }
    }

    fn write_test_png(path: &Path) {
        let buffer = image::RgbaImage::from_raw(
            2,
            2,
            vec![255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 128],
        )
        .expect("rgba buffer dimensions match pixels");
        buffer.save_with_format(path, image::ImageFormat::Png).unwrap();
    }

    fn write_test_tga(path: &Path) {
        let buffer = image::RgbaImage::from_raw(
            2,
            2,
            vec![255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 128],
        )
        .expect("rgba buffer dimensions match pixels");
        buffer.save_with_format(path, image::ImageFormat::Tga).unwrap();
    }
}
