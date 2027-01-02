use super::*;

use std::collections::{HashMap, HashSet};

use egui::widget_style::WidgetState;

use crate::difficulty_table::TableUrlSet;
use crate::table_list::{
    TableListEntry, TableListFetch, TableListFilter, append_table_list_sources,
    compare_table_list_entries,
};

/// One built-in list preset: a message key for the label and the list URL.
struct TableListPreset {
    label: &'static str,
    url: &'static str,
}

/// The presets only prefill the URL. Every list is fetched, parsed and shown
/// the same way, whatever host it comes from.
const TABLE_LIST_PRESETS: &[TableListPreset] = &[
    TableListPreset {
        label: "settings-tables-list-preset-darksabun",
        url: "https://script.google.com/macros/s/AKfycbzaQbcI9UZDcDlSHHl2NHilhmePrNrwxRdOFkmIXsfnbfksKKmAB3V65WZ8jPWU-7E/exec?table=tablelist",
    },
    TableListPreset {
        label: "settings-tables-list-preset-brightmeows-original",
        url: "https://brightmeows.com/bms/table/mirror/tables_ori.json",
    },
    TableListPreset {
        label: "settings-tables-list-preset-brightmeows-mirror",
        url: "https://brightmeows.com/bms/table/mirror/tables.json",
    },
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

/// Search, filters and selection for the list on screen. They belong to that
/// one list and go away with it.
#[derive(Debug, Default)]
struct ListView {
    search: String,
    only_unadded: bool,
    /// Indices into the list's entries, so every row keeps its own checkbox
    /// even when two rows share a URL.
    selected: HashSet<usize>,
}

impl ListView {
    fn reset(&mut self) {
        self.search.clear();
        self.only_unadded = false;
        self.selected.clear();
    }
}

/// What the picker holds for the selected source. A fetch replaces the whole
/// value, so entries can never outlive the source they came from, an error can
/// never sit next to a list, and a selection always refers to the list on
/// screen.
#[derive(Debug, Default)]
enum FetchedList {
    #[default]
    Nothing,
    Ready {
        /// URL the entries came from.
        source: String,
        entries: Vec<TableListEntry>,
        skipped: usize,
        view: ListView,
    },
    Failed {
        /// URL the error belongs to.
        source: String,
        message: String,
    },
}

struct InFlightList {
    url: String,
    receiver: std::sync::mpsc::Receiver<TableListLoad>,
}

#[derive(Default)]
pub(in crate::ui) struct TableListPickerState {
    choice: TableListSourceChoice,
    custom_url: String,
    /// The list being fetched and the source it belongs to; `busy` is derived from it.
    in_flight: Option<InFlightList>,
    list: FetchedList,
    modal_open: bool,
}

impl TableListPickerState {
    fn busy(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Forgets the fetched list or its error once the selected source no
    /// longer matches it, so an old list cannot pass for the source shown in
    /// the dropdown and an old error cannot show under a new source.
    fn drop_stale_list(&mut self) {
        let selected = self.selected_list_url();
        if self.in_flight.as_ref().is_some_and(|pending| pending.url != selected) {
            self.in_flight = None;
        }
        let stale = match &self.list {
            FetchedList::Ready { source, .. } | FetchedList::Failed { source, .. } => {
                source != &selected
            }
            FetchedList::Nothing => false,
        };
        if stale {
            self.list = FetchedList::Nothing;
            self.modal_open = false;
        }
    }

    fn poll(&mut self, text: Localizer, editable: bool) {
        let Some(pending) = &self.in_flight else {
            return;
        };
        let load = match pending.receiver.try_recv() {
            Ok(load) => load,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.in_flight = None;
                return;
            }
        };
        self.in_flight = None;
        // The user switched sources while the request was in flight.
        if load.url != self.selected_list_url() {
            return;
        }
        self.list = match load.result {
            Ok(fetch) if fetch.entries.is_empty() => FetchedList::Failed {
                source: load.url,
                message: tr!(text, "settings-tables-list-empty"),
            },
            Ok(TableListFetch { entries, skipped }) => {
                FetchedList::Ready { source: load.url, entries, skipped, view: ListView::default() }
            }
            Err(error) => FetchedList::Failed { source: load.url, message: error },
        };
        // The modal is shown through the context and would stay clickable in a
        // read-only panel, so wait for an editable one.
        self.modal_open = matches!(self.list, FetchedList::Ready { .. }) && editable;
    }

    fn start_load(&mut self, url: String, text: Localizer) {
        if url.is_empty() {
            self.list = FetchedList::Failed {
                source: url,
                message: tr!(text, "settings-tables-list-url-required"),
            };
            return;
        }
        // Whatever was shown belongs to an earlier fetch. The result of this
        // one replaces it whole, whether it is a list, an empty list or an
        // error, so no part of the old one can be reopened later.
        self.list = FetchedList::Nothing;
        self.modal_open = false;
        let (sender, receiver) = std::sync::mpsc::channel();
        self.in_flight = Some(InFlightList { url: url.clone(), receiver });
        tokio::spawn(async move {
            let result = crate::table_list::fetch_table_list(&url)
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(TableListLoad { url, result });
        });
    }

    /// The list URL for the current choice, trimmed.
    fn selected_list_url(&self) -> String {
        match self.choice {
            TableListSourceChoice::Preset(index) => TABLE_LIST_PRESETS[index].url.to_string(),
            TableListSourceChoice::Custom => self.custom_url.trim().to_string(),
        }
    }

    /// Shows the fetched list with fresh filters.
    fn open_list(&mut self) {
        if let FetchedList::Ready { view, .. } = &mut self.list {
            view.reset();
        }
        self.modal_open = true;
    }
}

fn table_list_source_label(choice: TableListSourceChoice, text: Localizer) -> String {
    match choice {
        TableListSourceChoice::Preset(index) => text.text(TABLE_LIST_PRESETS[index].label),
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

    fn unadded_count(&self, configured: &[bool]) -> usize {
        self.subgroups.iter().map(|subgroup| subgroup.unadded_count(configured)).sum()
    }
}

impl PickerSubgroup {
    fn count(&self) -> usize {
        self.indices.len()
    }

    fn unadded_count(&self, configured: &[bool]) -> usize {
        self.indices.iter().filter(|&&index| !configured[index]).count()
    }
}

fn build_picker_groups(
    entries: &[TableListEntry],
    visible: &[usize],
    untagged: &str,
) -> Vec<PickerGroup> {
    let mut groups: Vec<PickerGroup> = Vec::new();
    let mut group_indices: HashMap<String, usize> = HashMap::new();
    let mut subgroup_indices: Vec<HashMap<String, usize>> = Vec::new();
    for &index in visible {
        let entry = &entries[index];
        let tag1 = entry.tag1_or(untagged).to_owned();
        let tag2 = entry.tag2_or(untagged).to_owned();
        let group_index = match group_indices.get(&tag1) {
            Some(&position) => position,
            None => {
                let position = groups.len();
                group_indices.insert(tag1.clone(), position);
                subgroup_indices.push(HashMap::new());
                groups.push(PickerGroup { tag1, subgroups: Vec::new() });
                position
            }
        };
        let subgroup_index = match subgroup_indices[group_index].get(&tag2) {
            Some(&position) => position,
            None => {
                let position = groups[group_index].subgroups.len();
                subgroup_indices[group_index].insert(tag2.clone(), position);
                groups[group_index].subgroups.push(PickerSubgroup { tag2, indices: Vec::new() });
                position
            }
        };
        groups[group_index].subgroups[subgroup_index].indices.push(index);
    }
    groups
}

/// How many tables the Add button adds for a selection. Rows that share a URL
/// are one table, which is how `append_table_list_sources` adds them.
fn count_new_tables(
    selected: &HashSet<usize>,
    entries: &[TableListEntry],
    configured: &[bool],
) -> usize {
    let mut new_urls = TableUrlSet::default();
    for &index in selected {
        if !configured[index] {
            new_urls.insert(&entries[index].url);
        }
    }
    new_urls.len()
}

/// `configured` says whether the row's URL is a configured source already.
fn render_picker_row(
    ui: &mut egui::Ui,
    index: usize,
    entry: &TableListEntry,
    configured: bool,
    selected: &mut HashSet<usize>,
    text: Localizer,
) {
    ui.push_id(index, |ui| {
        ui.horizontal_wrapped(|ui| {
            let mut checked = selected.contains(&index);
            if ui.add_enabled(!configured, egui::Checkbox::new(&mut checked, "")).changed() {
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
            if configured {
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
        if let FetchedList::Ready { view, .. } = &mut state.list {
            view.selected.clear();
        }
    }
    state.poll(text, editable);
    let mut load_url = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(tr!(text, "settings-tables-list-source"));
        egui::ComboBox::from_id_salt("settings_table_list_source")
            .selected_text(table_list_source_label(state.choice, text))
            .show_ui(ui, |ui| {
                for (index, preset) in TABLE_LIST_PRESETS.iter().enumerate() {
                    ui.selectable_value(
                        &mut state.choice,
                        TableListSourceChoice::Preset(index),
                        text.text(preset.label),
                    );
                }
                ui.selectable_value(
                    &mut state.choice,
                    TableListSourceChoice::Custom,
                    tr!(text, "settings-tables-list-custom"),
                );
            });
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
    state.drop_stale_list();
    let has_list = matches!(state.list, FetchedList::Ready { .. });
    // The action is the next step after choosing a source, so it sits on its
    // own line below the inputs, with one sentence saying what it does.
    ui.label(egui::RichText::new(tr!(text, "settings-tables-list-load-help")).weak().small());
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(!state.busy(), egui::Button::new(tr!(text, "settings-tables-list-load")))
            .clicked()
        {
            load_url = Some(state.selected_list_url());
        }
        if has_list
            && !state.modal_open
            && ui.button(tr!(text, "settings-tables-list-open")).clicked()
        {
            state.open_list();
        }
    });
    if state.busy() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(tr!(text, "common-loading"));
        });
    }
    if let FetchedList::Failed { message, .. } = &state.list {
        ui.colored_label(egui::Color32::RED, message.as_str());
    }
    if let Some(url) = load_url {
        state.start_load(url, text);
    }
    if editable {
        show_table_list_modal(ui.ctx(), config, state, text, table_fetch_urls, save_clicked);
    }
}

/// Preferred width of the list picker.
const PICKER_WIDTH: f32 = 780.0;
/// Space left between the picker and the edge of the window.
const PICKER_WINDOW_SLACK: f32 = 8.0;

/// The height the separator and the button row under the list take, so the
/// list can leave room for them in a short window.
fn bottom_controls_height(ui: &egui::Ui) -> f32 {
    let spacing = &ui.spacing();
    let separator = ui.style().separator_style(WidgetState::default()).spacing;
    let button = ui.text_style_height(&egui::TextStyle::Button).max(spacing.interact_size.y)
        + 2.0 * spacing.button_padding.y;
    2.0 * spacing.item_spacing.y + separator + button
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
    let FetchedList::Ready { source, entries, skipped, view } = &mut state.list else {
        return;
    };
    let ListView { search, only_unadded, selected } = view;
    let mut add_selected = false;
    let mut close_requested = false;
    // Counts, filters and rows all need to know which rows are configured.
    // Resolving that once per pass keeps a long list next to many configured
    // sources from parsing every pair of URLs on every use.
    let configured_urls =
        TableUrlSet::new(config.tables.sources.iter().map(|source| source.url.as_str()));
    let configured: Vec<bool> =
        entries.iter().map(|entry| configured_urls.contains(&entry.url)).collect();
    // The modal is centered but not sized by egui, so on a small or a highly
    // scaled window its buttons would fall outside the viewport. Fit it to
    // the window and give the list the height the rest leaves.
    let window = ctx.content_rect();
    let response = egui::Modal::new(egui::Id::new("settings_table_list_picker")).show(ctx, |ui| {
        let frame = egui::Frame::popup(ui.style());
        ui.set_width(
            (window.width() - frame.inner_margin.sum().x - PICKER_WINDOW_SLACK)
                .clamp(320.0, PICKER_WIDTH),
        );
        ui.set_max_height(
            (window.height()
                - frame.inner_margin.sum().y
                - 2.0 * frame.stroke.width
                - PICKER_WINDOW_SLACK)
                .max(120.0),
        );
        ui.heading(tr!(text, "settings-tables-list-title"));
        ui.add_space(4.0);
        if *skipped > 0 {
            ui.colored_label(
                egui::Color32::YELLOW,
                tr!(text, "settings-tables-list-skipped", "count" => *skipped),
            );
        }
        ui.add(egui::Label::new(egui::RichText::new(source.as_str()).weak().small()).wrap());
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
            .filter(|(index, entry)| {
                filter.matches(entry) && (!*only_unadded || !configured[*index])
            })
            .map(|(index, _)| index)
            .collect();
        visible
            .sort_by(|&left, &right| compare_table_list_entries(&entries[left], &entries[right]));
        // Collapsed groups are selected too, so the button says how many
        // tables it covers instead of implying only the visible rows.
        let selectable: Vec<usize> =
            visible.iter().copied().filter(|&index| !configured[index]).collect();
        let new_tables = count_new_tables(selected, entries, &configured);
        ui.horizontal(|ui| {
            if ui
                .button(tr!(text, "settings-tables-list-select-all", "count" => selectable.len()))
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
        let list_height =
            (ui.available_height() - bottom_controls_height(ui) - ui.spacing().item_spacing.y)
                .clamp(0.0, SETTINGS_TABLES_LIST_MAX_HEIGHT);
        egui::ScrollArea::vertical().max_height(list_height).auto_shrink([false, true]).show(
            ui,
            |ui| {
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
                        "unadded" => group.unadded_count(&configured)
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
                                "unadded" => subgroup.unadded_count(&configured)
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
                                        configured[index],
                                        selected,
                                        text,
                                    );
                                }
                            });
                        }
                    });
                }
            },
        );
        ui.separator();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    new_tables > 0,
                    egui::Button::new(tr!(
                        text,
                        "settings-tables-list-add-selected",
                        "count" => new_tables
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
    });
    let closing = add_selected || close_requested || response.should_close();
    if add_selected {
        let mut indices: Vec<usize> = selected.iter().copied().collect();
        indices.sort_unstable();
        let added = append_table_list_sources(
            indices.iter().filter_map(|&index| entries.get(index)),
            &mut config.tables.sources,
        );
        if !added.is_empty() {
            table_fetch_urls.extend(added);
            *save_clicked = true;
        }
    }
    if closing {
        state.modal_open = false;
        if let FetchedList::Ready { view, .. } = &mut state.list {
            view.reset();
        }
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

    fn ready_list(source: &str, entries: Vec<TableListEntry>, view: ListView) -> FetchedList {
        FetchedList::Ready { source: source.to_owned(), entries, skipped: 0, view }
    }

    /// The list on screen. Panics when there is none.
    fn ready(state: &TableListPickerState) -> (&[TableListEntry], &ListView) {
        let FetchedList::Ready { entries, view, .. } = &state.list else {
            panic!("no list on screen: {:?}", state.list);
        };
        (entries, view)
    }

    /// The error on screen. Panics when there is none.
    fn failure(state: &TableListPickerState) -> &str {
        let FetchedList::Failed { message, .. } = &state.list else {
            panic!("no error on screen: {:?}", state.list);
        };
        message
    }

    /// A picker that asked for the custom `LIST_URL` and is waiting for it.
    fn picker_waiting_for_load() -> (TableListPickerState, std::sync::mpsc::Sender<TableListLoad>) {
        let mut state = TableListPickerState {
            choice: TableListSourceChoice::Custom,
            custom_url: LIST_URL.to_owned(),
            ..Default::default()
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        state.in_flight = Some(InFlightList { url: LIST_URL.to_owned(), receiver });
        (state, sender)
    }

    /// Answers each request with the next body in `bodies`, then stops.
    async fn serve_lists(bodies: Vec<&'static str>) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            for body in bodies {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).await;
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        (format!("http://{address}/tables.json"), task)
    }

    /// Runs `poll` until the fetch in flight has reported back.
    async fn settle(state: &mut TableListPickerState, text: Localizer) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while state.busy() {
            assert!(tokio::time::Instant::now() < deadline, "the fetch did not report back");
            state.poll(text, true);
            tokio::task::yield_now().await;
        }
    }

    #[test]
    fn default_source_choice_is_the_first_preset() {
        assert_eq!(TableListPickerState::default().choice, TableListSourceChoice::Preset(0));
    }

    #[test]
    fn table_list_presets_have_distinct_parseable_urls_and_labels() {
        let text = Localizer::new(AppLocale::En);
        let mut urls = HashSet::new();
        for preset in TABLE_LIST_PRESETS {
            assert!(reqwest::Url::parse(preset.url).is_ok(), "{}", preset.url);
            assert!(urls.insert(preset.url), "{} is listed twice", preset.url);
            let name = text.text(preset.label);
            assert!(
                !name.is_empty() && name != preset.label,
                "{} has no catalog entry",
                preset.label
            );
        }
    }

    #[test]
    fn poll_opens_modal_with_fresh_filters_after_success() {
        let text = Localizer::new(AppLocale::En);
        let (mut state, sender) = picker_waiting_for_load();
        sender.send(load(LIST_URL, Ok(one_entry()))).unwrap();

        state.poll(text, true);

        assert!(!state.busy());
        assert!(state.modal_open);
        let (entries, view) = ready(&state);
        assert_eq!(entries.len(), 1);
        assert!(view.search.is_empty());
        assert!(!view.only_unadded);
        assert!(view.selected.is_empty());
        let FetchedList::Ready { source, skipped, .. } = &state.list else {
            unreachable!();
        };
        assert_eq!(source, LIST_URL);
        assert_eq!(*skipped, 0);
    }

    #[test]
    fn poll_keeps_the_skipped_row_count_for_the_modal() {
        let text = Localizer::new(AppLocale::En);
        let (mut state, sender) = picker_waiting_for_load();
        let mut fetch = one_entry();
        fetch.skipped = 3;
        sender.send(load(LIST_URL, Ok(fetch))).unwrap();

        state.poll(text, true);

        assert!(state.modal_open);
        let FetchedList::Ready { skipped, .. } = &state.list else {
            unreachable!();
        };
        assert_eq!(*skipped, 3);
    }

    #[test]
    fn poll_reports_empty_list_without_opening_modal() {
        let text = Localizer::new(AppLocale::En);
        let (mut state, sender) = picker_waiting_for_load();
        sender.send(load(LIST_URL, Ok(TableListFetch::default()))).unwrap();

        state.poll(text, true);

        assert!(!state.busy());
        assert!(!state.modal_open);
        assert!(!failure(&state).is_empty());
    }

    #[test]
    fn poll_drops_a_result_for_a_source_that_is_no_longer_selected() {
        let text = Localizer::new(AppLocale::En);
        let (mut state, sender) = picker_waiting_for_load();
        sender.send(load(LIST_URL, Ok(one_entry()))).unwrap();
        // The user switched sources while the request was in flight.
        state.custom_url = "https://example.com/other.json".to_owned();

        state.poll(text, true);

        assert!(!state.busy());
        assert!(!state.modal_open);
        assert!(matches!(state.list, FetchedList::Nothing));
    }

    #[test]
    fn switching_the_source_while_loading_drops_the_request() {
        let (mut state, _sender) = picker_waiting_for_load();
        assert!(state.busy());

        // Surrounding whitespace does not make it another source.
        state.custom_url = format!("  {LIST_URL}  ");
        state.drop_stale_list();
        assert!(state.busy());

        state.custom_url = "https://example.com/other.json".to_owned();
        state.drop_stale_list();
        assert!(!state.busy());
        assert!(matches!(state.list, FetchedList::Nothing));
    }

    #[test]
    fn poll_treats_a_disconnected_fetch_as_finished() {
        let text = Localizer::new(AppLocale::En);
        let (mut state, sender) = picker_waiting_for_load();
        drop(sender);

        state.poll(text, true);

        assert!(!state.busy());
    }

    #[test]
    fn switching_the_source_drops_the_fetched_list() {
        let mut state = TableListPickerState {
            choice: TableListSourceChoice::Custom,
            custom_url: LIST_URL.to_owned(),
            list: ready_list(
                LIST_URL,
                vec![test_entry("Alpha", "https://example.com/a/")],
                ListView { search: "Al".to_owned(), ..Default::default() },
            ),
            modal_open: true,
            ..Default::default()
        };

        state.drop_stale_list();
        assert_eq!(ready(&state).0.len(), 1);
        assert!(state.modal_open);

        // Surrounding whitespace does not make it another source.
        state.custom_url = format!("  {LIST_URL}  ");
        state.drop_stale_list();
        assert!(matches!(state.list, FetchedList::Ready { .. }));

        state.custom_url = "https://example.com/other.json".to_owned();
        state.drop_stale_list();

        assert!(matches!(state.list, FetchedList::Nothing));
        assert!(!state.modal_open);
    }

    #[test]
    fn poll_defers_the_modal_while_settings_are_read_only() {
        let text = Localizer::new(AppLocale::En);
        let (mut state, sender) = picker_waiting_for_load();
        sender.send(load(LIST_URL, Ok(one_entry()))).unwrap();

        state.poll(text, false);

        assert!(!state.modal_open);
        // The list itself is kept for "Open fetched list" once editing is back.
        let (entries, _) = ready(&state);
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn opening_the_list_again_starts_from_fresh_filters() {
        let mut state = TableListPickerState {
            list: ready_list(
                LIST_URL,
                vec![test_entry("Alpha", "https://example.com/a/")],
                ListView {
                    search: "Al".to_owned(),
                    only_unadded: true,
                    selected: HashSet::from([0]),
                },
            ),
            ..Default::default()
        };

        state.open_list();

        assert!(state.modal_open);
        let (_, view) = ready(&state);
        assert!(view.search.is_empty());
        assert!(!view.only_unadded);
        assert!(view.selected.is_empty());
    }

    #[tokio::test]
    async fn starting_a_fetch_drops_the_previous_list_selection_and_modal() {
        let text = Localizer::new(AppLocale::En);
        // Nothing listens on port 9, so the fetch fails; its result is not read.
        let url = "http://127.0.0.1:9/tables.json";
        let mut state = TableListPickerState {
            choice: TableListSourceChoice::Custom,
            custom_url: url.to_owned(),
            list: ready_list(
                LIST_URL,
                vec![test_entry("Alpha", "https://example.com/a/")],
                ListView {
                    search: "Al".to_owned(),
                    only_unadded: true,
                    selected: HashSet::from([0]),
                },
            ),
            modal_open: true,
            ..Default::default()
        };

        state.start_load(state.selected_list_url(), text);

        assert!(state.busy());
        assert!(matches!(state.list, FetchedList::Nothing));
        assert!(!state.modal_open);
    }

    #[tokio::test]
    async fn an_empty_refresh_leaves_no_list_to_reopen_under_another_source() {
        let text = Localizer::new(AppLocale::En);
        let (url, server) = serve_lists(vec![
            r#"[{"name":"Alpha","symbol":"a","url":"https://example.com/a/"}]"#,
            "[]",
        ])
        .await;
        let mut state = TableListPickerState {
            choice: TableListSourceChoice::Custom,
            custom_url: url.clone(),
            ..Default::default()
        };

        state.start_load(url.clone(), text);
        settle(&mut state, text).await;
        assert!(state.modal_open);
        assert_eq!(ready(&state).0.len(), 1);

        // Close the modal, refresh the same source and get an empty list.
        state.modal_open = false;
        state.start_load(url.clone(), text);
        settle(&mut state, text).await;
        assert!(!state.modal_open);
        assert!(!failure(&state).is_empty());

        // Switching the source must not bring the old rows back.
        state.custom_url = "https://example.com/other.json".to_owned();
        state.drop_stale_list();
        assert!(matches!(state.list, FetchedList::Nothing));
        assert!(!state.modal_open);

        // A frame with nothing to reopen keeps the modal closed.
        let ctx = egui::Context::default();
        let mut config = AppConfig::default();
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
        assert!(!state.modal_open);
        server.await.unwrap();
    }

    #[test]
    fn switching_the_source_clears_the_previous_sources_error() {
        let mut state = TableListPickerState {
            choice: TableListSourceChoice::Custom,
            custom_url: "https://example.com/a.json".to_owned(),
            list: FetchedList::Failed {
                source: "https://example.com/a.json".to_owned(),
                message: "The table list is empty".to_owned(),
            },
            ..Default::default()
        };

        // The same source keeps its error.
        state.drop_stale_list();
        assert!(matches!(state.list, FetchedList::Failed { .. }));

        // Another source shows nothing until its own result arrives.
        state.custom_url = "https://example.com/b.json".to_owned();
        state.drop_stale_list();
        assert!(matches!(state.list, FetchedList::Nothing));
    }

    #[test]
    fn typing_a_url_clears_the_url_required_error() {
        let mut state = TableListPickerState {
            choice: TableListSourceChoice::Custom,
            list: FetchedList::Failed { source: String::new(), message: "URL required".to_owned() },
            ..Default::default()
        };

        state.custom_url = "https://example.com/a.json".to_owned();
        state.drop_stale_list();

        assert!(matches!(state.list, FetchedList::Nothing));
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
        let visible: Vec<usize> = (0..entries.len()).collect();

        let groups = build_picker_groups(&entries, &visible, "Untagged");

        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].tag1, "SP");
        assert_eq!(groups[0].count(), 2);
        // Beta is configured, Alpha is not.
        assert_eq!(groups[0].unadded_count(&[false, true, false]), 1);
        assert_eq!(groups[0].subgroups[0].tag2, "General");
        assert_eq!(groups[0].subgroups[1].tag2, "Untagged");
        assert_eq!(groups[1].tag1, "DP");
    }

    #[test]
    fn the_add_button_counts_tables_not_rows() {
        let entries = vec![
            test_entry("SP", "https://example.com/same/"),
            test_entry("DP", "https://example.com/same/"),
            test_entry("Configured", "https://example.com/c/"),
            test_entry("Other", "https://example.com/other/"),
        ];
        let configured = [false, false, true, false];

        // SP and DP share a URL, Configured is configured already.
        let all = HashSet::from([0, 1, 2, 3]);
        assert_eq!(count_new_tables(&all, &entries, &configured), 2);

        let one = HashSet::from([0]);
        assert_eq!(count_new_tables(&one, &entries, &configured), 1);

        let configured_only = HashSet::from([2]);
        assert_eq!(count_new_tables(&configured_only, &entries, &configured), 0);
    }

    #[test]
    fn the_picker_fits_the_window_at_high_ui_scale() {
        // A 1280×720 window at 100%, 175% and 200% scale, in points.
        for (width, height) in [(1280.0, 720.0), (731.0, 411.0), (640.0, 360.0)] {
            let ctx = egui::Context::default();
            let text = Localizer::new(AppLocale::En);
            let mut config = AppConfig::default();
            let entries: Vec<TableListEntry> = (0..80)
                .map(|index| {
                    test_entry(&format!("Table {index}"), &format!("https://example.com/{index}/"))
                })
                .collect();
            let mut state = TableListPickerState {
                choice: TableListSourceChoice::Custom,
                custom_url: LIST_URL.to_owned(),
                modal_open: true,
                // A search opens every group, so the list is as long as it gets.
                list: ready_list(
                    LIST_URL,
                    entries,
                    ListView { search: "Table".to_owned(), ..Default::default() },
                ),
                ..Default::default()
            };
            let mut table_fetch_urls = Vec::new();
            let mut save_clicked = false;

            // The first pass sizes the modal, the second one places it.
            for _ in 0..2 {
                let _ = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, height),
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
            }

            let modal = ctx
                .memory(|memory| memory.area_rect(egui::Id::new("settings_table_list_picker")))
                .unwrap();
            assert!(
                modal.min.x >= 0.0
                    && modal.min.y >= 0.0
                    && modal.max.x <= width
                    && modal.max.y <= height,
                "{width}×{height}: {modal:?}"
            );
            if height < 600.0 {
                // A short window: the list gives way and the modal fills the height.
                assert!(
                    modal.height() >= height - 2.0 * PICKER_WINDOW_SLACK,
                    "{width}×{height}: {modal:?}"
                );
            }
        }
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
            choice: TableListSourceChoice::Custom,
            custom_url: LIST_URL.to_owned(),
            modal_open: true,
            list: ready_list(
                LIST_URL,
                vec![
                    test_entry("Alpha", "https://example.com/a/"),
                    test_entry("Beta", "https://example.com/b/"),
                ],
                ListView { search: "Alpha".to_owned(), ..Default::default() },
            ),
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
        assert_eq!(ready(&state).0.len(), 2);
        assert!(table_fetch_urls.is_empty());
        assert!(!save_clicked);
    }
}
