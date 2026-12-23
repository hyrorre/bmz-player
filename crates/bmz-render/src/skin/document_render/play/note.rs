macro_rules! skin_document_render_play_note_methods {
    () => {
        fn note_image_render_item(
            &self,
            lane: Lane,
            key_mode: LayoutKeyMode,
            rect: Rect,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<SkinRenderItem> {
            let note = self.note.as_ref()?;
            let image_id = note.note.get(skin_note_index(self, lane, key_mode))?;
            self.note_part_render_item(image_id, rect, 0, sources)
        }

        fn note_processed_render_item(
            &self,
            lane: Lane,
            key_mode: LayoutKeyMode,
            rect: Rect,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<SkinRenderItem> {
            let note = self.note.as_ref()?;
            let index = skin_note_index(self, lane, key_mode);
            let image_id = note.processed.get(index)?;
            self.note_part_render_item(image_id, rect, 0, sources)
        }

        fn long_cap_image_id<'a>(
            &self,
            note: &'a SkinNoteSetDef,
            index: usize,
            mode: LongNoteMode,
            end: bool,
            active: bool,
        ) -> Option<&'a String> {
            let slot = |start: &'a [String], tail: &'a [String]| {
                (if end { tail } else { start }).get(index)
            };
            let cap = |start, tail| slot(start, tail).filter(|id| !id.is_empty());
            // Ordinary LN and HCN slots distinguish a hidden cap (empty)
            // from a missing slot. Optional overrides skip empty strings.
            let ln = || slot(&note.lnstart, &note.lnend);
            let image = match mode {
                LongNoteMode::Ln => active
                    .then(|| cap(&note.lnstart_active, &note.lnend_active))
                    .flatten()
                    .or_else(ln),
                LongNoteMode::Cn => active
                    .then(|| cap(&note.cnstart_active, &note.cnend_active))
                    .flatten()
                    .or_else(|| cap(&note.cnstart, &note.cnend))
                    .or_else(ln),
                LongNoteMode::Hcn => active
                    .then(|| cap(&note.hcnstart_active, &note.hcnend_active))
                    .flatten()
                    .or_else(|| slot(&note.hcnstart, &note.hcnend))
                    .or_else(ln),
                LongNoteMode::Hln => cap(&note.hlnstart, &note.hlnend)
                    .or_else(|| cap(&note.hcnstart, &note.hcnend))
                    .or_else(ln),
            };
            image.or_else(|| note.note.get(index))
        }

        /// LN START（ヘッドキャップ）画像を描画する。
        /// HCN モードでは `hcnstart`（beatoraja: `longImage[5]`）を優先し、
        /// `lnstart` → `note` の順にフォールバックする。
        fn note_ln_start_render_item(
            &self,
            lane: Lane,
            key_mode: LayoutKeyMode,
            rect: Rect,
            mode: LongNoteMode,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<SkinRenderItem> {
            let note = self.note.as_ref()?;
            let index = skin_note_index(self, lane, key_mode);
            let image_id = self.long_cap_image_id(note, index, mode, false, false)?;
            self.note_part_render_item(image_id, rect, 0, sources)
        }

        /// LN END（テールキャップ）画像を描画する。
        /// HCN モードでは `hcnend`（beatoraja: `longImage[4]`）を優先し、
        /// `lnend` → `note` の順にフォールバックする。
        fn note_ln_end_render_item(
            &self,
            lane: Lane,
            key_mode: LayoutKeyMode,
            rect: Rect,
            mode: LongNoteMode,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<SkinRenderItem> {
            let note = self.note.as_ref()?;
            let index = skin_note_index(self, lane, key_mode);
            let image_id = self.long_cap_image_id(note, index, mode, true, false)?;
            self.note_part_render_item(image_id, rect, 0, sources)
        }

        /// LN/CN 用の胴体画像 id を選択する。
        /// 新形式 (`lnbodyActive` 定義あり): 押下中=`lnbodyActive`, 非押下=`lnbody`。
        /// 旧形式: 押下中=`lnbody` (longImage\[2\]), 非押下=`lnactive` (longImage\[3\])。
        fn ln_body_image_id<'a>(
            &self,
            note: &'a SkinNoteSetDef,
            index: usize,
            pressing: bool,
        ) -> Option<&'a String> {
            if !note.lnbody_active.is_empty() {
                if pressing {
                    note.lnbody_active.get(index).or_else(|| note.lnbody.get(index))
                } else {
                    note.lnbody.get(index).or_else(|| note.lnbody_active.get(index))
                }
            } else if pressing {
                note.lnbody.get(index).or_else(|| note.lnactive.get(index))
            } else {
                note.lnactive.get(index).or_else(|| note.lnbody.get(index))
            }
        }

        /// HCN 用の胴体画像 id を選択する。beatoraja `JsonPlaySkinObjectLoader` の
        /// longImage 割り当てに準拠:
        /// 新形式 (`hcnbodyActive` 定義あり): \[6\]=`hcnbodyActive` \[7\]=`hcnbody`
        /// \[8\]=`hcnbodyReactive` \[9\]=`hcnbodyMiss`。
        /// 旧形式: \[6\]=`hcnbody` \[7\]=`hcnactive` \[8\]=`hcndamage` \[9\]=`hcnreactive`。
        fn hcn_body_image_id<'a>(
            &self,
            note: &'a SkinNoteSetDef,
            index: usize,
            state: LongBodyState,
        ) -> Option<&'a String> {
            let new_format = !note.hcnbody_active.is_empty();
            let primary = match state {
                LongBodyState::Processing => {
                    if new_format {
                        note.hcnbody_active.get(index)
                    } else {
                        note.hcnbody.get(index)
                    }
                }
                LongBodyState::Inactive => {
                    if new_format {
                        note.hcnbody.get(index)
                    } else {
                        note.hcnactive.get(index)
                    }
                }
                LongBodyState::HcnActive => {
                    if new_format {
                        note.hcnbody_reactive.get(index)
                    } else {
                        note.hcndamage.get(index)
                    }
                }
                LongBodyState::HcnDamage => {
                    if new_format {
                        note.hcnbody_miss.get(index)
                    } else {
                        note.hcnreactive.get(index)
                    }
                }
            };
            // 状態別画像が無い場合は HCN の基本 2 状態 → LN 胴体の順にフォールバック。
            primary
                .or_else(|| {
                    if new_format {
                        if state.is_processing() {
                            note.hcnbody_active.get(index).or_else(|| note.hcnbody.get(index))
                        } else {
                            note.hcnbody.get(index)
                        }
                    } else if state.is_processing() {
                        note.hcnbody.get(index).or_else(|| note.hcnactive.get(index))
                    } else {
                        note.hcnactive.get(index).or_else(|| note.hcnbody.get(index))
                    }
                })
                .or_else(|| self.ln_body_image_id(note, index, state.is_processing()))
        }

        /// モードと押下状態から胴体の画像を選ぶ。
        fn long_body_image_id<'a>(
            &self,
            note: &'a SkinNoteSetDef,
            index: usize,
            mode: LongNoteMode,
            state: LongBodyState,
        ) -> Option<&'a String> {
            if mode == LongNoteMode::Cn {
                let active = state.is_processing().then(|| note.cnbody_active.get(index)).flatten();
                if let Some(id) = active
                    .filter(|id| !id.is_empty())
                    .or_else(|| note.cnbody.get(index).filter(|id| !id.is_empty()))
                {
                    return Some(id);
                }
            }
            if mode == LongNoteMode::Hln {
                match state {
                    LongBodyState::Processing => note.hlnbody_active.get(index),
                    LongBodyState::Inactive => note.hlnbody.get(index),
                    LongBodyState::HcnActive => note.hlnbody_reactive.get(index),
                    LongBodyState::HcnDamage => note.hlnbody_miss.get(index),
                }
                .filter(|id| !id.is_empty())
                .or_else(|| self.hcn_body_image_id(note, index, state))
                .filter(|id| !id.is_empty())
                .or_else(|| self.ln_body_image_id(note, index, state.is_processing()))
            } else if mode == LongNoteMode::Hcn {
                self.hcn_body_image_id(note, index, state)
            } else {
                self.ln_body_image_id(note, index, state.is_processing())
            }
            .or_else(|| note.note.get(index))
        }

        /// beatoraja `drawLongNote` の longImage 選択を再現する。
        /// 該当画像が無ければ LN 胴体 → `note` の順にフォールバックする。
        fn note_long_body_render_item(
            &self,
            lane: Lane,
            key_mode: LayoutKeyMode,
            rect: Rect,
            mode: LongNoteMode,
            state: LongBodyState,
            draw_state: &SkinDrawState,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<SkinRenderItem> {
            let note = self.note.as_ref()?;
            let index = skin_note_index(self, lane, key_mode);
            let image_id = self.long_body_image_id(note, index, mode, state)?;
            let image = self.image.iter().find(|image| image.id == *image_id)?;
            // LR2 `SRC_LN_BODY` uses the lane HOLD timer for the processing image,
            // while the inactive copy has no timer and must remain on frame zero.
            let elapsed_ms = skin_timer_elapsed_ms(image.timer, draw_state).unwrap_or(0);
            self.note_part_render_item(image_id, rect, elapsed_ms, sources)
        }

        /// Mine ノート画像（`note.mine`）を描画する。スキンが `mine` を定義していない、
        /// または該当レーンの index が空なら `None` を返し、呼び出し側でフォールバックを
        /// 使う想定。
        fn note_mine_render_item(
            &self,
            lane: Lane,
            key_mode: LayoutKeyMode,
            rect: Rect,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<SkinRenderItem> {
            let note = self.note.as_ref()?;
            let image_id = note.mine.get(skin_note_index(self, lane, key_mode))?;
            self.note_part_render_item(image_id, rect, 0, sources)
        }

        fn note_height_for_lane(&self, lane: Lane, key_mode: LayoutKeyMode) -> Option<f32> {
            let note = self.note.as_ref()?;
            let index = skin_note_index(self, lane, key_mode);
            if let Some(size) = note.size.get(index).copied().filter(|size| *size > 0) {
                return Some(size as f32 / self.h.max(1) as f32);
            }
            let image_id = note.note.get(index)?;
            let image = self.image.iter().find(|image| image.id == *image_id)?;
            let divy = image.divy.max(1);
            Some((image.h.max(1) as f32 / divy as f32) / self.h.max(1) as f32)
        }

        fn note_part_render_item(
            &self,
            image_id: &str,
            rect: Rect,
            elapsed_ms: i32,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<SkinRenderItem> {
            self.note_part_sprite(image_id, elapsed_ms, sources)
                .map(|sprite| sprite.render_item(rect))
        }

        fn note_part_sprite(
            &self,
            image_id: &str,
            elapsed_ms: i32,
            sources: &HashMap<String, SkinDocumentTexture>,
        ) -> Option<NoteSprite> {
            let image = self.image.iter().find(|image| image.id == image_id)?;
            let source = resolve_document_source(sources, &image.src)?;
            Some(NoteSprite {
                frame: ResolvedSkinFrame::default(),
                texture: source.texture,
                uv: skin_image_texture_region(image, source.source_size, elapsed_ms)?,
                source_size: source.source_size,
            })
        }
    };
}

pub(in crate::skin::document_render) use skin_document_render_play_note_methods;
