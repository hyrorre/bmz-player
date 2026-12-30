use super::*;

pub(super) fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Filesystem path key persisted in library.db.
///
/// Windows accepts both `\` and `/` as separators and `canonicalize()` can add
/// an extended-length prefix. Select navigation stores ordinary `/` paths, so
/// a partial rescan can otherwise rediscover a file under a different key.
pub(super) fn path_key(path: &Path) -> String {
    to_folder_key(&path_to_string(path))
}

// Keep directory aliases registered by a scan. Only a link immediately
// followed by ".." must be resolved to know which parent it refers to.
fn without_parent_components(path: &Path) -> Option<PathBuf> {
    use std::path::Component;

    if !path.components().any(|part| part == Component::ParentDir) {
        return None;
    }
    let mut resolved = PathBuf::new();
    for part in std::path::absolute(path).ok()?.components() {
        if part == Component::ParentDir {
            if resolved.symlink_metadata().ok()?.is_symlink() {
                resolved = resolved.canonicalize().ok()?;
            }
            resolved.pop();
        } else {
            resolved.push(part);
        }
    }
    Some(resolved)
}

pub(super) fn chart_file_path_candidates(path: &Path, follow_links: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |value: String| {
        if !value.is_empty() && !out.contains(&value) {
            out.push(value);
        }
    };
    push(path_key(path));
    use crate::chart_source::ChartLocator;
    if let Ok(locator) = ChartLocator::parse(path) {
        let with_entry = |container| match &locator {
            ChartLocator::File(_) => container,
            ChartLocator::Archive { entry, .. } => {
                ChartLocator::Archive { container, entry: entry.clone() }.to_path_buf()
            }
        };
        let path = locator.container_path();
        if let Ok(absolute) = std::path::absolute(path) {
            push(path_key(&with_entry(absolute)));
        }
        if let Some(alias) = without_parent_components(path) {
            push(path_key(&with_entry(alias)));
        }
        if !follow_links {
            return out;
        }
        // The final file may itself be a link with a different chart extension.
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
            && let Ok(parent) = parent.canonicalize()
        {
            push(path_key(&with_entry(parent.join(name))));
        }
        if let Ok(canonical) = locator.canonicalize() {
            push(path_key(&canonical.to_path_buf()));
        }
    }
    out
}

/// `charts.folder_path` はスラッシュ `/` を正準とする。
/// Windows のバックスラッシュ区切りをスラッシュに変換し、extended-length
/// path prefix を取り除く。
pub(super) fn to_folder_key(path: &str) -> String {
    normalize_library_path(path)
}

/// Escapes SQL LIKE wildcards so user input is matched literally.
/// Pair with `LIKE ? ESCAPE '\\'`.
pub(super) fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(super) fn folder_path(path: &Path) -> String {
    path.parent().map(path_key).unwrap_or_default()
}

pub(super) fn warning_details(warning: &ImportWarning) -> (String, String) {
    match warning {
        ImportWarning::EncodingFallback => {
            ("EncodingFallback".into(), "decoded chart as Shift_JIS".to_string())
        }
        ImportWarning::CjkEncodingFallback(encoding) => {
            ("EncodingFallback".into(), format!("decoded chart as {}", encoding.name()))
        }
        ImportWarning::TextReplacementOccurred => {
            ("TextReplacementOccurred".into(), "text decoder replaced invalid bytes".to_string())
        }
        ImportWarning::ParserDiagnostic { code, message } => {
            // bms-rs から細分化済みの code をそのまま `chart_import_warnings.code` に保存する。
            (code.clone(), message.clone())
        }
        ImportWarning::UnsupportedCommand { command } => {
            ("UnsupportedCommand".into(), format!("unsupported command: {command}"))
        }
        ImportWarning::UnsupportedChannel { channel } => {
            ("UnsupportedChannel".into(), format!("unsupported channel: {channel}"))
        }
        ImportWarning::UnsupportedPmsPlayerSide { side } => {
            ("UnsupportedPmsPlayerSide".into(), format!("unsupported PMS player side: {side}"))
        }
        ImportWarning::MissingWavDefinition { key } => {
            ("MissingWavDefinition".into(), format!("missing WAV definition: {key}"))
        }
        ImportWarning::MissingSoundFile { path } => {
            ("MissingSoundFile".into(), format!("missing sound file: {}", path_to_string(path)))
        }
        ImportWarning::MissingBmpDefinition { key } => {
            ("MissingBmpDefinition".into(), format!("missing BMP definition: {key}"))
        }
        ImportWarning::MissingBmpFile { path } => {
            ("MissingBmpFile".into(), format!("missing BMP file: {}", path_to_string(path)))
        }
        ImportWarning::MissingBpmDefinition { key } => {
            ("MissingBpmDefinition".into(), format!("missing BPM definition: {key}"))
        }
        ImportWarning::MissingStopDefinition { key } => {
            ("MissingStopDefinition".into(), format!("missing STOP definition: {key}"))
        }
        ImportWarning::LnobjWithoutStart { lane } => {
            ("LnobjWithoutStart".into(), format!("LNOBJ without start on lane {lane:?}"))
        }
        ImportWarning::UnterminatedLongNote { lane } => {
            ("UnterminatedLongNote".into(), format!("unterminated long note on lane {lane:?}"))
        }
    }
}
