use super::*;

#[derive(Debug, Clone)]
pub(in crate::app) enum SelectListAction {
    Enter(String),
    EnterDifficulty {
        path: String,
        difficulty: u8,
    },
    CycleOwnedKeys(bool),
    Refresh,
    RefreshDownloads,
    RefreshSelectedChartFolder(String),
    Exit,
    /// Opens `path` with the chart under the cursor, whatever the key and difficulty filters are.
    ShowChart {
        path: String,
        sha256: [u8; 32],
    },
    /// Goes back to a place left earlier.
    Restore(Box<super::arena_flow::select::CursorPlace>),
}

impl SelectListAction {
    pub(in crate::app) fn is_navigation(&self) -> bool {
        matches!(
            self,
            Self::Enter(_)
                | Self::EnterDifficulty { .. }
                | Self::CycleOwnedKeys(_)
                | Self::Exit
                | Self::ShowChart { .. }
                | Self::Restore(_)
        )
    }
}

pub(in crate::app) struct PreparedSelectList {
    pub folder_stack: Vec<String>,
    pub selected_index_stack: Vec<usize>,
    pub selected_index: usize,
    pub selected_key: Option<SelectItemKey>,
    pub items: Vec<SelectItem>,
    pub mode_filter: SelectModeFilter,
    pub left_empty_folder: bool,
}

impl PreparedSelectList {
    pub(in crate::app) fn update_folder_titles(
        &self,
        action: &SelectListAction,
        parent_items: &[SelectItem],
        titles: &mut Vec<Option<String>>,
    ) {
        if let SelectListAction::Restore(place) = action {
            titles.clone_from(&place.titles);
        }
        titles.resize(self.folder_stack.len(), None);
        if let SelectListAction::Enter(path) | SelectListAction::EnterDifficulty { path, .. } =
            action
            && let Some(title) = titles.last_mut()
        {
            *title = self
                .selected_index_stack
                .last()
                .and_then(|&index| parent_items.get(index))
                .and_then(|item| select_flow_navigation::entered_folder_title(item, path));
        }
    }
}

/// Prepare navigation without changing the visible list or its history. An empty
/// destination rejects entry; refresh/exit instead walk up to the nearest usable
/// parent. Each candidate is loaded once, and errors leave the current view intact.
pub(in crate::app) fn prepare_select_list(
    action: &SelectListAction,
    folder_stack: &[String],
    selected_index_stack: &[usize],
    selected_index: usize,
    selected_key: Option<SelectItemKey>,
    mut load: impl FnMut(&[String]) -> Result<(Vec<SelectItem>, SelectModeFilter)>,
) -> Result<Option<PreparedSelectList>> {
    let mut stack = folder_stack.to_vec();
    let mut indices = selected_index_stack.to_vec();
    let mut index = selected_index;
    let mut key = selected_key;
    match action {
        SelectListAction::Enter(path) | SelectListAction::EnterDifficulty { path, .. } => {
            if !matches!(action, SelectListAction::EnterDifficulty { .. })
                || stack.last() != Some(path)
            {
                stack.push(path.clone());
                indices.push(index);
            }
            index = 0;
            if parse_same_folder_path(path).is_none() {
                key = None;
            }
        }
        SelectListAction::Exit => {
            let Some(path) = stack.pop() else {
                return Ok(None);
            };
            index = indices.pop().unwrap_or(0);
            key = Some(SelectItemKey::Folder(path));
        }
        SelectListAction::RefreshSelectedChartFolder(folder_path) => {
            key = Some(SelectItemKey::ChartFolder(folder_path.clone()));
        }
        SelectListAction::ShowChart { path, sha256 } => {
            if stack.last() != Some(path) {
                stack.push(path.clone());
                indices.push(index);
            }
            index = 0;
            key = Some(SelectItemKey::ChartSha256(*sha256));
        }
        SelectListAction::Restore(place) => {
            stack.clone_from(&place.folder_stack);
            indices.clone_from(&place.selected_index_stack);
            index = place.selected_index;
            key.clone_from(&place.selected_key);
        }
        SelectListAction::Refresh
        | SelectListAction::RefreshDownloads
        | SelectListAction::CycleOwnedKeys(_) => {}
    }
    let mut left_empty_folder = false;
    loop {
        let (items, mode_filter) = load(&stack)?;
        if let SelectListAction::EnterDifficulty { path, difficulty } = action {
            let Some(folder) = parse_same_folder_path(path) else { return Ok(None) };
            let Some(target) = sibling_chart_index(&items, folder, *difficulty) else {
                return Ok(None);
            };
            index = target;
            key = Some(select_item_key(&items[index]));
        }
        if !items.is_empty()
            || stack.is_empty()
            || matches!(action, SelectListAction::RefreshDownloads)
        {
            return Ok(Some(PreparedSelectList {
                folder_stack: stack,
                selected_index_stack: indices,
                selected_index: restored_select_index(&items, key.as_ref(), index),
                selected_key: key,
                items,
                mode_filter,
                left_empty_folder,
            }));
        }
        if matches!(action, SelectListAction::Enter(_)) {
            return Ok(None);
        }
        key = stack.pop().map(SelectItemKey::Folder);
        index = indices.pop().unwrap_or(0);
        left_empty_folder = true;
    }
}
