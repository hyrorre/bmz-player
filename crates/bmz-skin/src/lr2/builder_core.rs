use super::*;

impl<'a> CsvBuilder<'a> {
    pub(super) fn with_path_context(
        context: &crate::SkinPathContext,
        header: Header,
        files: &'a BTreeMap<String, String>,
    ) -> Self {
        Self::build(context.entry_file(), context, header, files)
    }

    // Command conversion unit tests also model entries that have not been written.
    #[cfg(test)]
    pub(super) fn new(path: &Path, header: Header, files: &'a BTreeMap<String, String>) -> Self {
        let directory = std::path::absolute(path).unwrap().parent().unwrap().to_path_buf();
        let context = crate::SkinPathContext::for_directory(&if directory.is_dir() {
            directory
        } else {
            std::env::current_dir().unwrap()
        })
        .unwrap();
        Self::build(path, &context, header, files)
    }

    fn build(
        path: &Path,
        context: &crate::SkinPathContext,
        header: Header,
        files: &'a BTreeMap<String, String>,
    ) -> Self {
        let skin_root = context
            .policy()
            .resolve(&infer_skin_root(path, context))
            .unwrap_or_else(|_| context.entry_dir().to_path_buf());
        let skin_file_dir = path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        let remap_single_play_2p_lanes = matches!(header.skin_type, 0 | 1 | 4)
            && header.selected_ops.get(&901).copied().unwrap_or(false);
        Self {
            path_context: context.clone(),
            result_charts: Vec::new(),
            result_flip: false,
            select: builder_select::SelectState::default(),
            skin_root,
            skin_file_dir,
            header,
            files,
            warnings: Vec::new(),
            sources: Vec::new(),
            source_paths: Vec::new(),
            deferred_continue_slots: BTreeSet::new(),
            transparent_color: [0, 255, 0],
            inherited_assets: Default::default(),
            fonts: Vec::new(),
            system_fonts: Vec::new(),
            lr2font_ids: Vec::new(),
            images: Vec::new(),
            imagesets: Vec::new(),
            lr2_imagesets: Vec::new(),
            values: Vec::new(),
            texts: Vec::new(),
            sliders: Vec::new(),
            graphs: Vec::new(),
            judge_graphs: Vec::new(),
            bpm_graphs: Vec::new(),
            timing_visualizers: Vec::new(),
            special_destination_sizes: HashMap::new(),
            mouse_rects: HashMap::new(),
            hidden_covers: Vec::new(),
            gauge: None,
            gauges: Vec::new(),
            note: NoteState::default(),
            judges: Vec::new(),
            bga: None,
            destinations: Vec::new(),
            current: None,
            current_kind: String::new(),
            current_by_kind: HashMap::new(),
            conditional_ops: Vec::new(),
            conditional_not_ops: Vec::new(),
            runtime_option_aliases: HashMap::new(),
            // Unspecified BGA stretch inherits the profile, as in beatoraja.
            stretch: -1,
            lr2_gauge_id: None,
            lr2_gauge_add_x: 0,
            lr2_gauge_add_y: 0,
            note_marker_inserted: false,
            next_id: 0,
            remap_single_play_2p_lanes,
            file_dependencies: BTreeSet::new(),
            loaded_file_dependencies: BTreeMap::new(),
            include_choices: HashMap::new(),
            custom_file_choices: HashMap::new(),
        }
    }

    pub(super) fn load_time_option_dependencies(&self) -> BTreeMap<i32, bool> {
        let mut dependencies = BTreeMap::new();
        // Play mode is also embedded in internal_enabled_options without an explicit #IF.
        for id in (99_000..=99_003).chain(160..=164) {
            if let Some(value) = self.header.selected_ops.get(&id) {
                dependencies.insert(id, *value);
            }
        }
        if matches!(self.header.skin_type, 0 | 1 | 4) {
            dependencies.insert(901, self.header.selected_ops.get(&901).copied().unwrap_or(false));
        }
        if self.header.selected_ops.contains_key(&981) {
            dependencies.insert(981, self.header.selected_ops.get(&981).copied().unwrap_or(false));
        }
        dependencies
    }

    pub(super) fn internal_enabled_options(&self) -> Vec<i32> {
        let property_options = self
            .header
            .options
            .iter()
            .flat_map(|option| (0..option.items.len()).map(move |index| option.base + index as i32))
            .collect::<BTreeSet<_>>();
        let mut options = self
            .header
            .selected_ops
            .iter()
            .filter_map(|(&op, &enabled)| {
                (enabled && !property_options.contains(&op)).then_some(op)
            })
            .collect::<Vec<_>>();
        options.sort_unstable();
        options
    }

    pub(super) fn record_loaded_file_dependency(&mut self, path: &Path) {
        let Ok(metadata) = fs::metadata(path) else {
            return;
        };
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.loaded_file_dependencies.insert(
            path,
            SkinLoadedFileDependency { modified: metadata.modified().ok(), len: metadata.len() },
        );
    }

    pub(super) fn execute(&mut self, line: &CsvLine) -> Result<()> {
        self.activate_current_kind(line);
        if self.execute_result_command(line) {
            return Ok(());
        }
        if self.execute_select_command(line) {
            return Ok(());
        }
        match line.command.as_str() {
            "IMAGE" => self.add_source(field(line, 1)),
            "FONT" => self.add_system_font(line),
            "LR2FONT" => self.add_lr2_font(field(line, 1)),
            "SRC_IMAGE" | "SRC_BUTTON" | "SRC_ONMOUSE" => self.add_image(line),
            "IMAGESET" => self.add_imageset_source(line),
            "SRC_IMAGESET" => self.add_imageset(line),
            "DST_IMAGE" | "DST_BUTTON" | "DST_ONMOUSE" => self.add_destination(line),
            "SRC_NUMBER" => self.add_number(line),
            "DST_NUMBER" => self.add_destination(line),
            "SRC_TEXT" => self.add_text(line),
            "DST_TEXT" => self.add_destination(line),
            "SRC_SLIDER" => self.add_slider(line, false),
            "SRC_SLIDER_REFNUMBER" => self.add_slider(line, true),
            "DST_SLIDER" => self.add_destination(line),
            "SRC_BARGRAPH" => self.add_graph(line, false),
            "SRC_BARGRAPH_REFNUMBER" => self.add_graph(line, true),
            "DST_BARGRAPH" => self.add_destination(line),
            "SRC_NOTECHART_1P" => self.add_note_chart(line),
            "DST_NOTECHART_1P" => self.add_destination(line),
            "SRC_NOTECHART" if self.header.skin_type == 5 => self.add_note_chart(line),
            "DST_NOTECHART" if self.header.skin_type == 5 => self.add_destination(line),
            "SRC_BPMCHART" => self.add_bpm_chart(line),
            "DST_BPMCHART" => self.add_destination(line),
            "SRC_TIMING_1P" => self.add_timing_visualizer(line),
            "DST_TIMING_1P" => self.add_destination(line),
            "SRC_GROOVEGAUGE" | "SRC_GROOVEGAUGE_EX" => self.add_gauge(line),
            "DST_GROOVEGAUGE" => self.add_destination(line),
            "SRC_LINE" => self.add_line_source(line),
            "DST_LINE" => {
                self.add_line_destination(line);
                if let Some(current) = &mut self.current {
                    current.has_destination = true;
                }
            }
            "SRC_JUDGELINE" => self.add_image(line),
            "DST_JUDGELINE" => self.add_destination_with_default_offsets(line, &[LR2_OFFSET_LIFT]),
            "SRC_BGA" => self.add_bga(),
            "DST_BGA" => self.add_destination(line),
            "SRC_NOTE" | "SRC_AUTO_NOTE" => self.add_note_source(line, NoteSlot::Note),
            "SRC_LN_START" | "SRC_AUTO_LN_START" => self.add_note_source(line, NoteSlot::LnStart),
            "SRC_LN_END" | "SRC_AUTO_LN_END" => self.add_note_source(line, NoteSlot::LnEnd),
            "SRC_LN_BODY" | "SRC_AUTO_LN_BODY" => {
                // beatoraja registers the inactive LN body without animation, then
                // keeps the animated variant for the currently-held LN body.
                self.add_note_source_with_animation(line, NoteSlot::LnBody, false);
                self.add_note_source(line, NoteSlot::LnBodyActive);
            }
            "SRC_LN_BODY_INACTIVE" => self.add_note_source(line, NoteSlot::LnBody),
            "SRC_LN_BODY_ACTIVE" => self.add_note_source(line, NoteSlot::LnBodyActive),
            "SRC_HCN_START" => self.add_note_source(line, NoteSlot::HcnStart),
            "SRC_HCN_END" => self.add_note_source(line, NoteSlot::HcnEnd),
            "SRC_HCN_BODY" => {
                self.add_note_source(line, NoteSlot::HcnBody);
                self.add_note_source(line, NoteSlot::HcnActive);
            }
            "SRC_HCN_BODY_INACTIVE" => self.add_note_source(line, NoteSlot::HcnBody),
            "SRC_HCN_BODY_ACTIVE" => self.add_note_source(line, NoteSlot::HcnActive),
            "SRC_HCN_DAMAGE" => self.add_note_source(line, NoteSlot::HcnDamage),
            "SRC_HCN_REACTIVE" => self.add_note_source(line, NoteSlot::HcnReactive),
            "SRC_HLN_START" => self.add_note_source(line, NoteSlot::HlnStart),
            "SRC_HLN_END" => self.add_note_source(line, NoteSlot::HlnEnd),
            "SRC_HLN_BODY" => {
                self.add_note_source_with_animation(line, NoteSlot::HlnBody, false);
                self.add_note_source(line, NoteSlot::HlnActive);
            }
            "SRC_HLN_BODY_INACTIVE" => self.add_note_source(line, NoteSlot::HlnBody),
            "SRC_HLN_BODY_ACTIVE" => self.add_note_source(line, NoteSlot::HlnActive),
            "SRC_HLN_BODY_REACTIVE" | "SRC_HLN_REACTIVE" => {
                self.add_note_source(line, NoteSlot::HlnReactive)
            }
            "SRC_HLN_BODY_DAMAGE" | "SRC_HLN_DAMAGE" => {
                self.add_note_source(line, NoteSlot::HlnDamage)
            }
            "SRC_MINE" | "SRC_AUTO_MINE" => self.add_note_source(line, NoteSlot::Mine),
            "SRC_POTION" | "SRC_AUTO_POTION" => self.add_note_source(line, NoteSlot::Potion),
            "DST_NOTE" => self.add_note_destination(line),
            "HORIZONTAL" => self.note.horizontal = true,
            "LANETOP" => {
                let value = field(line, 1).trim();
                if !self.conditional_ops.is_empty() || !self.conditional_not_ops.is_empty() {
                    self.warn("#LANETOP is ignored inside a runtime #IF".to_string());
                } else {
                    self.note.lane_top = value.parse::<u32>().ok();
                    if self.note.lane_top.is_none() {
                        self.warn(format!(
                            "#LANETOP requires a nonnegative Y coordinate: {value:?}"
                        ));
                    }
                }
            }
            "DST_NOTE2" => self.note.dst2 = Some(parse_i32(line.fields.get(1))),
            "DST_NOTE_EXPANSION_RATE" => {
                self.note.expansion_rate =
                    Some([parse_i32(line.fields.get(1)), parse_i32(line.fields.get(2))]);
            }
            "SRC_NOWJUDGE_1P" => self.add_judge_image(line, 0),
            "DST_NOWJUDGE_1P" => self.add_judge_image_destination(line, 0),
            "SRC_NOWJUDGE_2P" => self.add_judge_image(line, 1),
            "DST_NOWJUDGE_2P" => self.add_judge_image_destination(line, 1),
            "SRC_NOWJUDGE_3P" => self.add_judge_image(line, 2),
            "DST_NOWJUDGE_3P" => self.add_judge_image_destination(line, 2),
            "SRC_NOWCOMBO_1P" => self.add_judge_number(line, 0),
            "DST_NOWCOMBO_1P" => self.add_judge_number_destination(line, 0),
            "SRC_NOWCOMBO_2P" => self.add_judge_number(line, 1),
            "DST_NOWCOMBO_2P" => self.add_judge_number_destination(line, 1),
            "SRC_NOWCOMBO_3P" => self.add_judge_number(line, 2),
            "DST_NOWCOMBO_3P" => self.add_judge_number_destination(line, 2),
            "SRC_HIDDEN" => self.add_hidden_cover(line),
            "DST_HIDDEN" => self.add_destination(line),
            "SRC_LIFT" => self.add_lift_cover(line),
            "DST_LIFT" => self.add_destination(line),
            "STARTINPUT" | "SCENETIME" | "JUDGETIMER" => {}
            "STRETCH" => self.stretch = parse_i32(line.fields.get(1)),
            "FADEOUT" | "CLOSE" | "LOADSTART" | "LOADEND" | "PLAYSTART" | "FINISHMARGIN" => {}
            "TRANSCOLOR" | "TRANSCLOLR" | "TRANSCLOLOR" => {
                self.transparent_color = std::array::from_fn(|index| {
                    parse_i32(line.fields.get(index + 1)).clamp(0, 255) as u8
                });
            }
            "SCRATCHSIDE" | "ENDOFHEADER" => {}
            other if other.starts_with("DST_") || other.starts_with("SRC_") => {
                self.warn(format!("unsupported lr2 csv command: #{other}"));
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn apply_play_header_command(&mut self, line: &CsvLine) {
        match line.command.as_str() {
            "FADEOUT" => self.header.fadeout = parse_i32(line.fields.get(1)),
            "STARTINPUT" => {
                self.header.input = parse_i32(line.fields.get(1));
                self.header.rank_wait = parse_i32(line.fields.get(2));
                self.header.update_wait = parse_i32(line.fields.get(3));
            }
            "SCENETIME" => self.header.scene = parse_i32(line.fields.get(1)),
            "CLOSE" => self.header.close = parse_i32(line.fields.get(1)),
            "LOADSTART" => self.header.loadstart = parse_i32(line.fields.get(1)),
            "LOADEND" => self.header.loadend = parse_i32(line.fields.get(1)),
            "PLAYSTART" => self.header.playstart = parse_i32(line.fields.get(1)),
            "JUDGETIMER" => self.header.judgetimer = parse_i32(line.fields.get(1)),
            "FINISHMARGIN" => self.header.finishmargin = parse_i32(line.fields.get(1)),
            _ => {}
        }
    }
}
