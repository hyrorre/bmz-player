use super::*;

use std::collections::HashSet;

use crate::table_list::{
    TableListEntry, TableListFetch, TableListFilter, append_table_list_sources,
    compare_table_list_entries, table_url_is_configured,
};

/// Built-in list presets: a message key for the label and the list URL. They
/// only prefill the URL. Every list is fetched, parsed and shown the same way,
/// whatever host it comes from.
const TABLE_LIST_PRESETS: &[(&str, &str)] = &[
    (
        "settings-tables-list-preset-darksabun",
        "https://script.google.com/macros/s/AKfycbzaQbcI9UZDcDlSHHl2NHilhmePrNrwxRdOFkmIXsfnbfksKKmAB3V65WZ8jPWU-7E/exec?table=tablelist",
    ),
    ("settings-tables-list-preset-mirror", "https://brightmeows.com/bms/table/mirror/tables.json"),
];

/// The preset the dropdown shows, or the custom URL field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TableListSourceChoice {
    Preset(usize),
    Custom,
}

impl Default for TableListSourceChoice {
    fn default() -> Self {
        Self::Preset(0)
    }
}

/// What a spawned fetch reports back. The URL is the one that was requested,
/// so a result that arrives after the user switched sources can be dropped.
struct TableListLoad {
    url: String,
    result: Result<TableListFetch, String>,
}

#[derive(Default)]
pub(in crate::ui) struct TableListPickerState {
    choice: TableListSourceChoice,
    custom_url: String,
    busy: bool,
    receiver: Option<std::sync::mpsc::Receiver<TableListLoad>>,
    entries: Vec<TableListEntry>,
    skipped: usize,
    /// URL the current `entries` came from. Empty until a list is fetched.
    source: String,
    error: String,
    modal_open: bool,
    search: String,
    only_unadded: bool,
    /// Indices into `entries`, so every row keeps its own checkbox even when two
    /// rows share a URL.
    selected: HashSet<usize>,
}

impl TableListPickerState {
    fn reset_filters(&mut self) {
        self.search.clear();
        self.only_unadded = false;
        self.selected.clear();
    }

    /// Forgets the fetched list once the selected source no longer matches it,
    /// so an old list cannot pass for the source shown in the dropdown.
    fn drop_stale_list(&mut self) {
        if !self.source.is_empty() && self.source != self.selected_list_url().trim() {
            self.entries.clear();
            self.skipped = 0;
            self.source.clear();
            self.modal_open = false;
            self.reset_filters();
        }
    }

    fn poll(&mut self, text: Localizer, editable: bool) {
        let Some(receiver) = &self.receiver else {
            return;
        };
        let Ok(load) = receiver.try_recv() else {
            return;
        };
        self.receiver = None;
        self.busy = false;
        if load.url != self.selected_list_url().trim() {
            return;
        }
        match load.result {
            Ok(fetch) if fetch.entries.is_empty() => {
                self.skipped = 0;
                self.source.clear();
                self.error = tr!(text, "settings-tables-list-empty");
            }
            Ok(fetch) => {
                self.entries = fetch.entries;
                self.skipped = fetch.skipped;
                self.source = load.url;
                self.error.clear();
                self.reset_filters();
                // The modal is shown through the context and would stay
                // clickable in a read-only panel, so wait for an editable one.
                self.modal_open = editable;
            }
            Err(error) => {
                self.skipped = 0;
                self.error = error;
            }
        }
    }

    fn start_load(&mut self, url: String, text: Localizer) {
        let url = url.trim().to_string();
        if url.is_empty() {
            self.error = tr!(text, "settings-tables-list-url-required");
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        self.receiver = Some(receiver);
        self.busy = true;
        self.error.clear();
        self.skipped = 0;
        tokio::spawn(async move {
            let result = crate::table_list::fetch_table_list(&url)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(TableListLoad { url, result });
        });
    }

    fn selected_list_url(&self) -> String {
        match self.choice {
            TableListSourceChoice::Preset(index) => TABLE_LIST_PRESETS[index].1.to_string(),
            TableListSourceChoice::Custom => self.custom_url.clone(),
        }
    }
}

fn table_list_source_label(choice: TableListSourceChoice, text: Localizer) -> String {
    match choice {
        TableListSourceChoice::Preset(index) => text.text(TABLE_LIST_PRESETS[index].0),
        TableListSourceChoice::Custom => tr!(text, "settings-tables-list-custom"),
    }
}

struct PickerGroup {
    tag1: String,
    subgroups: Vec<PickerSubgroup>,
}

struct PickerSubgroup {
    tag2: String,
    indices: Vec<usize>,
}

impl PickerGroup {
    fn count(&self) -> usize {
        self.subgroups.iter().map(PickerSubgroup::count).sum()
    }

    fn unadded_count(
        &self,
        entries: &[TableListEntry],
        sources: &[DifficultyTableSource],
    ) -> usize {
        self.subgroups.iter().map(|subgroup| subgroup.unadded_count(entries, sources)).sum()
    }
}

impl PickerSubgroup {
    fn count(&self) -> usize {
        self.indices.len()
    }

    fn unadded_count(
        &self,
        entries: &[TableListEntry],
        sources: &[DifficultyTableSource],
    ) -> usize {
        self.indices
            .iter()
            .filter(|&&index| !table_url_is_configured(&entries[index].url, sources))
            .count()
    }
}

fn build_picker_groups(
    entries: &[TableListEntry],
    visible: &[usize],
    untagged: &str,
) -> Vec<PickerGroup> {
    let mut groups: Vec<PickerGroup> = Vec::new();
    for &index in visible {
        let entry = &entries[index];
        let tag1 = entry.tag1_or(untagged).to_owned();
        let tag2 = entry.tag2_or(untagged).to_owned();
        let group_index = match groups.iter().position(|group| group.tag1 == tag1) {
            Some(position) => position,
            None => {
                groups.push(PickerGroup { tag1, subgroups: Vec::new() });
                groups.len() - 1
            }
        };
        let group = &mut groups[group_index];
        let subgroup_index = match group.subgroups.iter().position(|subgroup| subgroup.tag2 == tag2)
        {
            Some(position) => position,
            None => {
                group.subgroups.push(PickerSubgroup { tag2, indices: Vec::new() });
                group.subgroups.len() - 1
            }
        };
        group.subgroups[subgroup_index].indices.push(index);
    }
    groups
}

fn render_picker_row(
    ui: &mut egui::Ui,
    index: usize,
    entry: &TableListEntry,
    sources: &[DifficultyTableSource],
    selected: &mut HashSet<usize>,
    text: Localizer,
) {
    ui.push_id(index, |ui| {
        ui.horizontal_wrapped(|ui| {
            let added = table_url_is_configured(&entry.url, sources);
            let mut checked = selected.contains(&index);
            if ui.add_enabled(!added, egui::Checkbox::new(&mut checked, "")).changed() {
                if checked {
                    selected.insert(index);
                } else {
                    selected.remove(&index);
                }
            }
            if !entry.symbol.is_empty() {
                ui.strong(entry.symbol.as_str());
            }
            ui.label(entry.name.as_str()).on_hover_text(entry.url.as_str());
            if added {
                ui.weak(tr!(text, "settings-tables-list-added"));
            }
            if entry.is_plain_http() {
                ui.colored_label(egui::Color32::YELLOW, tr!(text, "settings-tables-list-http"));
            }
            if !entry.comment.is_empty() {
                ui.weak(entry.comment.as_str());
            }
        });
    });
}

pub(in crate::ui) fn build_table_list_import(
    ui: &mut egui::Ui,
    config: &mut AppConfig,
    state: &mut TableListPickerState,
    text: Localizer,
    table_fetch_urls: &mut Vec<String>,
    save_clicked: &mut bool,
) {
    let editable = ui.is_enabled();
    if !editable {
        state.modal_open = false;
        state.selected.clear();
    }
    state.drop_stale_list();
    state.poll(text, editable);
    let mut load_url = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!(text, "settings-tables-list-source"));
        egui::ComboBox::from_id_salt("settings_table_list_source")
            .selected_text(table_list_source_label(state.choice, text))
            .show_ui(ui, |ui| {
                for (index, &(label, _)) in TABLE_LIST_PRESETS.iter().enumerate() {
                    ui.selectable_value(
                        &mut state.choice,
                        TableListSourceChoice::Preset(index),
                        text.text(label),
                    );
                }
                ui.selectable_value(
                    &mut state.choice,
                    TableListSourceChoice::Custom,
                    tr!(text, "settings-tables-list-custom"),
                );
            });
        if ui.add_enabled(!state.busy, egui::Button::new(tr!(text, "common-fetch"))).clicked() {
            load_url = Some(state.selected_list_url());
        }
        if !state.entries.is_empty()
            && !state.modal_open
            && ui.button(tr!(text, "settings-tables-list-open")).clicked()
        {
            state.modal_open = true;
            state.reset_filters();
        }
    });
    if state.choice == TableListSourceChoice::Custom {
        ui.horizontal_wrapped(|ui| {
            ui.label("URL");
            ui.add(
                egui::TextEdit::singleline(&mut state.custom_url)
                    .desired_width(360.0)
                    .hint_text("https://.../tables.json"),
            );
        });
    }
    if state.busy {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(tr!(text, "common-loading"));
        });
    }
    if !state.error.is_empty() {
        ui.colored_label(egui::Color32::RED, state.error.as_str());
    }
    if let Some(url) = load_url {
        state.start_load(url, text);
    }
    if editable {
        show_table_list_modal(ui.ctx(), config, state, text, table_fetch_urls, save_clicked);
    }
}

fn show_table_list_modal(
    ctx: &egui::Context,
    config: &mut AppConfig,
    state: &mut TableListPickerState,
    text: Localizer,
    table_fetch_urls: &mut Vec<String>,
    save_clicked: &mut bool,
) {
    if !state.modal_open {
        return;
    }
    let mut add_selected = false;
    let mut close_requested = false;
    let skipped = state.skipped;
    let source = state.source.clone();
    let response = {
        let TableListPickerState { entries, search, only_unadded, selected, .. } = &mut *state;
        let sources = &mut config.tables.sources;
        egui::Modal::new(egui::Id::new("settings_table_list_picker")).show(ctx, |ui| {
            ui.set_width(780.0);
            ui.heading(tr!(text, "settings-tables-list-title"));
            ui.add_space(4.0);
            if skipped > 0 {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    tr!(text, "settings-tables-list-skipped", "count" => skipped),
                );
            }
            if !source.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(&source).weak().small()).wrap());
            }
            ui.horizontal(|ui| {
                ui.label(tr!(text, "settings-tables-list-search"));
                ui.add(egui::TextEdit::singleline(search).desired_width(280.0));
                ui.checkbox(only_unadded, tr!(text, "settings-tables-list-only-unadded"));
            });
            let filter = TableListFilter {
                tag1: None,
                tag2: None,
                search: (!search.trim().is_empty()).then(|| search.trim().to_string()),
            };
            let mut visible: Vec<usize> = entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| {
                    filter.matches(entry)
                        && (!*only_unadded || !table_url_is_configured(&entry.url, sources))
                })
                .map(|(index, _)| index)
                .collect();
            visible.sort_by(|&left, &right| {
                compare_table_list_entries(&entries[left], &entries[right])
            });
            // Collapsed groups are selected too, so the button says how many
            // tables it covers instead of implying only the visible rows.
            let selectable: Vec<usize> = visible
                .iter()
                .copied()
                .filter(|&index| !table_url_is_configured(&entries[index].url, sources))
                .collect();
            ui.horizontal(|ui| {
                if ui
                    .button(
                        tr!(text, "settings-tables-list-select-all", "count" => selectable.len()),
                    )
                    .clicked()
                {
                    selected.extend(selectable);
                }
                if ui.button(tr!(text, "settings-tables-list-clear-selection")).clicked() {
                    selected.clear();
                }
                ui.label(tr!(
                    text,
                    "settings-tables-list-selected-count",
                    "count" => selected.len()
                ));
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(SETTINGS_TABLES_LIST_MAX_HEIGHT)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if visible.is_empty() {
                        ui.label(tr!(text, "settings-tables-list-no-results"));
                        return;
                    }
                    let untagged = tr!(text, "settings-tables-list-untagged");
                    let groups = build_picker_groups(entries, &visible, &untagged);
                    let force_open = !search.trim().is_empty();
                    for group in &groups {
                        let header_text = tr!(
                            text,
                            "settings-tables-list-group-count",
                            "name" => group.tag1.as_str(),
                            "count" => group.count(),
                            "unadded" => group.unadded_count(entries, sources)
                        );
                        let header = egui::CollapsingHeader::new(header_text)
                            .id_salt(("settings_table_list_tag1", group.tag1.as_str()));
                        let header = if force_open {
                            header.open(Some(true))
                        } else {
                            header.default_open(false)
                        };
                        header.show(ui, |ui| {
                            for subgroup in &group.subgroups {
                                let header_text = tr!(
                                    text,
                                    "settings-tables-list-group-count",
                                    "name" => subgroup.tag2.as_str(),
                                    "count" => subgroup.count(),
                                    "unadded" => subgroup.unadded_count(entries, sources)
                                );
                                let subheader = egui::CollapsingHeader::new(header_text).id_salt((
                                    "settings_table_list_tag2",
                                    group.tag1.as_str(),
                                    subgroup.tag2.as_str(),
                                ));
                                let subheader = if force_open {
                                    subheader.open(Some(true))
                                } else {
                                    subheader.default_open(false)
                                };
                                subheader.show(ui, |ui| {
                                    for &index in &subgroup.indices {
                                        render_picker_row(
                                            ui,
                                            index,
                                            &entries[index],
                                            sources,
                                            selected,
                                            text,
                                        );
                                    }
                                });
                            }
                        });
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !selected.is_empty(),
                        egui::Button::new(tr!(
                            text,
                            "settings-tables-list-add-selected",
                            "count" => selected.len()
                        )),
                    )
                    .clicked()
                {
                    add_selected = true;
                }
                if ui.button(tr!(text, "common-close")).clicked() {
                    close_requested = true;
                }
            });
        })
    };
    if add_selected {
        let mut indices: Vec<usize> = state.selected.iter().copied().collect();
        indices.sort_unstable();
        let added = append_table_list_sources(
            indices.iter().filter_map(|&index| state.entries.get(index)),
            &mut config.tables.sources,
        );
        if !added.is_empty() {
            table_fetch_urls.extend(added);
            *save_clicked = true;
        }
        state.modal_open = false;
        state.selected.clear();
    } else if close_requested || response.should_close() {
        state.modal_open = false;
        state.reset_filters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_entry(name: &str, url: &str) -> TableListEntry {
        TableListEntry {
            name: name.to_owned(),
            symbol: "s".to_owned(),
            url: url.to_owned(),
            comment: String::new(),
            tag1: Some("SP".to_owned()),
            tag2: Some("General".to_owned()),
            tag_order: Some(1),
        }
    }

    const LIST_URL: &str = "https://example.com/tables.json";

    fn one_entry() -> TableListFetch {
        TableListFetch {
            entries: vec![test_entry("Alpha", "https://example.com/a/")],
            ..Default::default()
        }
    }

    fn load(url: &str, result: Result<TableListFetch, String>) -> TableListLoad {
        TableListLoad { url: url.to_owned(), result }
    }

    /// A picker that asked for the custom `LIST_URL` and is waiting for it.
    fn picker_waiting_for_load() -> (TableListPickerState, std::sync::mpsc::Sender<TableListLoad>) {
        let mut state = TableListPickerState {
            choice: TableListSourceChoice::Custom,
            custom_url: LIST_URL.to_owned(),
            busy: true,
            ..Default::default()
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        state.receiver = Some(receiver);
        (state, sender)
    }

    #[test]
    fn default_source_choice_is_the_first_preset() {
        assert_eq!(TableListPickerState::default().choice, TableListSourceChoice::Preset(0));
    }

    #[test]
    fn table_list_presets_have_distinct_parseable_urls_and_labels() {
        let text = Localizer::new(AppLocale::En);
        let mut urls = HashSet::new();
        for &(label, url) in TABLE_LIST_PRESETS {
            assert!(reqwest::Url::parse(url).is_ok(), "{url}");
            assert!(urls.insert(url), "{url} is listed twice");
            let name = text.text(label);
            assert!(!name.is_empty() && name != label, "{label} has no catalog entry");
        }
    }

    #[test]
    fn poll_opens_modal_and_resets_filters_after_success() {
        let text = Localizer::new(AppLocale::En);
        let mut state = TableListPickerState {
            choice: TableListSourceChoice::Custom,
            custom_url: LIST_URL.to_owned(),
            busy: true,
            search: "old".to_owned(),
            only_unadded: true,
            selected: HashSet::from([7]),
            ..Default::default()
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        sender.send(load(LIST_URL, Ok(one_entry()))).unwrap();
        state.receiver = Some(receiver);

        state.poll(text, true);

        assert!(!state.busy);
        assert!(state.modal_open);
        assert_eq!(state.entries.len(), 1);
        assert!(state.search.is_empty());
        assert!(!state.only_unadded);
        assert!(state.selected.is_empty());
        assert!(state.error.is_empty());
        assert_eq!(state.skipped, 0);
        assert_eq!(state.source, LIST_URL);
    }

    #[test]
    fn poll_keeps_the_skipped_row_count_for_the_modal() {
        let text = Localizer::new(AppLocale::En);
        let (mut state, sender) = picker_waiting_for_load();
        state.skipped = 7;
        let mut fetch = one_entry();
        fetch.skipped = 3;
        sender.send(load(LIST_URL, Ok(fetch))).unwrap();

        state.poll(text, true);

        assert!(state.modal_open);
        assert_eq!(state.skipped, 3);
    }

    #[test]
    fn poll_reports_empty_list_without_opening_modal() {
        let text = Localizer::new(AppLocale::En);
        let (mut state, sender) = picker_waiting_for_load();
        state.skipped = 2;
        sender.send(load(LIST_URL, Ok(TableListFetch::default()))).unwrap();

        state.poll(text, true);

        assert!(!state.busy);
        assert!(!state.modal_open);
        assert!(!state.error.is_empty());
        assert_eq!(state.skipped, 0);
        assert!(state.source.is_empty());
    }

    #[test]
    fn poll_drops_a_result_for_a_source_that_is_no_longer_selected() {
        let text = Localizer::new(AppLocale::En);
        let (mut state, sender) = picker_waiting_for_load();
        sender.send(load(LIST_URL, Ok(one_entry()))).unwrap();
        // The user switched sources while the request was in flight.
        state.custom_url = "https://example.com/other.json".to_owned();

        state.poll(text, true);

        assert!(!state.busy);
        assert!(!state.modal_open);
        assert!(state.entries.is_empty());
        assert!(state.source.is_empty());
        assert!(state.error.is_empty());
    }

    #[test]
    fn switching_the_source_drops_the_fetched_list() {
        let mut state = TableListPickerState {
            choice: TableListSourceChoice::Custom,
            custom_url: LIST_URL.to_owned(),
            entries: vec![test_entry("Alpha", "https://example.com/a/")],
            source: LIST_URL.to_owned(),
            modal_open: true,
            search: "Al".to_owned(),
            ..Default::default()
        };

        state.drop_stale_list();
        assert_eq!(state.entries.len(), 1);
        assert!(state.modal_open);

        state.custom_url = "https://example.com/other.json".to_owned();
        state.drop_stale_list();

        assert!(state.entries.is_empty());
        assert!(state.source.is_empty());
        assert!(!state.modal_open);
        assert!(state.search.is_empty());
    }

    #[test]
    fn poll_defers_the_modal_while_settings_are_read_only() {
        let text = Localizer::new(AppLocale::En);
        let (mut state, sender) = picker_waiting_for_load();
        sender.send(load(LIST_URL, Ok(one_entry()))).unwrap();

        state.poll(text, false);

        assert!(!state.modal_open);
        // The list itself is kept for "Open fetched list" once editing is back.
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.source, LIST_URL);
    }

    #[test]
    fn picker_groups_entries_by_tag1_and_tag2_with_unadded_counts() {
        let entries = vec![
            test_entry("Alpha", "https://example.com/a/"),
            TableListEntry {
                name: "Beta".to_owned(),
                symbol: "b".to_owned(),
                url: "https://example.com/b/".to_owned(),
                comment: String::new(),
                tag1: Some("SP".to_owned()),
                tag2: None,
                tag_order: Some(1),
            },
            TableListEntry {
                name: "Gamma".to_owned(),
                symbol: "g".to_owned(),
                url: "https://example.com/g/".to_owned(),
                comment: String::new(),
                tag1: Some("DP".to_owned()),
                tag2: Some("General".to_owned()),
                tag_order: Some(2),
            },
        ];
        let sources = vec![DifficultyTableSource {
            url: "https://example.com/b/".to_owned(),
            enabled: false,
        }];
        let visible: Vec<usize> = (0..entries.len()).collect();

        let groups = build_picker_groups(&entries, &visible, "Untagged");

        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].tag1, "SP");
        assert_eq!(groups[0].count(), 2);
        assert_eq!(groups[0].unadded_count(&entries, &sources), 1);
        assert_eq!(groups[0].subgroups[0].tag2, "General");
        assert_eq!(groups[0].subgroups[1].tag2, "Untagged");
        assert_eq!(groups[1].tag1, "DP");
    }

    #[test]
    fn modal_smoke_render_keeps_entries_and_config_unchanged() {
        let ctx = egui::Context::default();
        let text = Localizer::new(AppLocale::En);
        let mut config = AppConfig::default();
        config.tables.sources = vec![DifficultyTableSource {
            url: "https://example.com/a/".to_owned(),
            enabled: false,
        }];
        let mut state = TableListPickerState {
            modal_open: true,
            search: "Alpha".to_owned(),
            entries: vec![
                test_entry("Alpha", "https://example.com/a/"),
                test_entry("Beta", "https://example.com/b/"),
            ],
            ..Default::default()
        };
        let mut table_fetch_urls = Vec::new();
        let mut save_clicked = false;

        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(960.0, 540.0),
                )),
                ..Default::default()
            },
            |ui| {
                build_table_list_import(
                    ui,
                    &mut config,
                    &mut state,
                    text,
                    &mut table_fetch_urls,
                    &mut save_clicked,
                );
            },
        );

        assert!(state.modal_open);
        assert_eq!(state.entries.len(), 2);
        assert!(table_fetch_urls.is_empty());
        assert!(!save_clicked);
    }
}
