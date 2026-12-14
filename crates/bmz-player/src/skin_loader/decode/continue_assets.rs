use crate::skin_loader::*;

/// Resolves the assets an LR2 Play skin would hand to a following Result through
/// `#IMAGE,CONTINUE` / `#LR2FONT,CONTINUE`, without decoding images or fonts.
///
/// BMZ uses this to stand in for the Play skin when the attempt was played with
/// another skin (a Lua / JSON skin or an LR2 skin of another theme). The skin's
/// default options are used; `runtime_state` carries load-time options such as
/// the best clear (100..105).
pub fn resolve_lr2_continue_assets(
    skin_path: &Path,
    runtime_state: &LuaLoadRuntimeState,
    document_cache: Option<SharedSkinDocumentCache>,
) -> Result<bmz_skin::Lr2ContinueAssets> {
    let context = SkinPathContext::for_entry(skin_path)?;
    resolve_lr2_continue_assets_with_context(&context, runtime_state, document_cache)
}

pub fn resolve_lr2_continue_assets_with_context(
    context: &SkinPathContext,
    runtime_state: &LuaLoadRuntimeState,
    document_cache: Option<SharedSkinDocumentCache>,
) -> Result<bmz_skin::Lr2ContinueAssets> {
    let skin_path = context.entry_file();
    let empty = BTreeMap::new();
    let LoadedSkinDocumentForDecode { document, files, dependencies, .. } =
        load_skin_document_with_path_context(
            skin_path,
            SkinKind::Play,
            &empty,
            &empty,
            runtime_state,
            document_cache.clone(),
            Some(context),
        )?;
    if !document.lr2 {
        return Ok(Default::default());
    }
    let skin_root = skin_path.parent().unwrap_or_else(|| Path::new("."));
    let absolute =
        |path: PathBuf| std::path::absolute(&path).unwrap_or(path).to_string_lossy().into_owned();
    let mut sources: BTreeMap<_, _> = document
        .source
        .iter()
        .filter_map(|source| {
            let mut source = source.clone();
            if !source.path.starts_with("bmz://") {
                let path = resolve_json_skin_source_path_with_context(
                    skin_root,
                    Some(context),
                    &source.path,
                    &document,
                    &files,
                )?;
                source.path = absolute(path);
            }
            Some((source.id.clone(), source))
        })
        .collect();
    // A same-theme Decide provider has no attempt snapshot. Course-only slots
    // can survive through Play into Result. Resolve that layout separately so
    // it cannot shift or replace any of the ordinary layout's images.
    if document.skin_type == 6
        && dependencies.option_values.contains_key(&290)
        && !runtime_state.option_values.contains_key(&290)
    {
        let mut course = runtime_state.clone();
        course.option_values.insert(290, true);
        if !(100..=105).any(|id| course.option_values.contains_key(&id)) {
            course.option_values.insert(100, true);
        }
        match resolve_lr2_continue_assets_with_context(context, &course, document_cache) {
            Ok(extra) => {
                for (id, image) in extra.sources {
                    if Path::new(&image.path).is_file()
                        && sources.get(&id).is_none_or(|old| old.path == "bmz://lr2/empty")
                    {
                        sources.insert(id, image);
                    }
                }
            }
            Err(error) => {
                tracing::warn!(?skin_path, %error, "failed to resolve LR2 course Decide images")
            }
        }
    }
    let fonts = document
        .font
        .iter()
        .filter(|font| !font.id.is_empty() && !font.path.is_empty())
        .filter_map(|font| {
            let path = resolve_json_skin_asset_path_with_context(
                skin_root,
                Some(context),
                &font.path,
                &document,
                &files,
            )
            .filter(|path| is_supported_font_path(path))?;
            let mut font = font.clone();
            font.path = absolute(path);
            Some((font.id.clone(), font))
        })
        .collect();
    Ok(bmz_skin::Lr2ContinueAssets {
        sources,
        fonts,
        system_fonts: document.lr2_system_fonts.clone(),
    })
}
