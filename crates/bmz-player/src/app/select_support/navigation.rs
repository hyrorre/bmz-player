use super::*;

/// A room proposes a hash. A file check additionally identifies the exact
/// registered copy whose contents matched, even if other copies are stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ChartJumpTarget {
    Hash([u8; 32]),
    Verified { chart_id: i64, sha256: [u8; 32] },
}

impl ChartJumpTarget {
    pub(in crate::app) fn matches(self, row: &SelectChartRow) -> bool {
        let Some(chart) = &row.chart else { return false };
        match self {
            Self::Hash(hash) => chart.sha256 == hash,
            Self::Verified { chart_id, sha256 } => {
                chart.chart_id == chart_id && chart.sha256 == sha256
            }
        }
    }

    pub(in crate::app) fn index(self, items: &[SelectItem]) -> Option<usize> {
        items.iter().position(|item| matches!(item, SelectItem::Chart(row) if self.matches(row)))
    }
}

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
        target: ChartJumpTarget,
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
        let Some(title) = titles.last_mut() else { return };
        let (path, item) = match action {
            SelectListAction::Enter(path) | SelectListAction::EnterDifficulty { path, .. } => {
                (path, self.selected_index_stack.last().and_then(|&i| parent_items.get(i)))
            }
            SelectListAction::ShowChart { path, .. } => (path, self.items.get(self.selected_index)),
            _ => return,
        };
        *title = item.and_then(|item| select_flow_navigation::entered_folder_title(item, path));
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
        SelectListAction::ShowChart { path, .. } => {
            // A player-controlled jump (including an arena proposal) must not
            // turn a later decision into a tool event. Keep the root cursor.
            if external_folders::in_tool_folder(&stack) {
                index = indices.first().copied().unwrap_or(0);
                stack.clear();
                indices.clear();
            }
            // Repeated requests share one same-folder view. Escape goes back
            // to the original parent and cursor, not to every previous request.
            if let Some(current) = stack.last_mut().filter(|p| parse_same_folder_path(p).is_some())
            {
                current.clone_from(path);
            } else {
                stack.push(path.clone());
                indices.push(index);
            }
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
        } else if let SelectListAction::ShowChart { target, .. } = action {
            // A rescan may have removed the requested chart while the list was loading.
            // Do not install an unrelated row or an unowned table entry in its place.
            let Some(target) = target.index(&items) else {
                return Ok(None);
            };
            index = target;
            key = Some(select_item_key(&items[index]));
        }
        if !items.is_empty()
            || stack.is_empty()
            || (matches!(action, SelectListAction::RefreshDownloads)
                && !external_folders::in_tool_folder(&stack))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::select_chart_row;

    #[test]
    fn registered_chart_jump_ignores_uninstalled_table_hints() {
        let mut hint = select_chart_row(1);
        hint.entry_sha256 = Some([7; 32]);
        hint.chart = None;
        let mut items = vec![SelectItem::Chart(hint), SelectItem::Chart(select_chart_row(2))];
        let hash = ChartJumpTarget::Hash([7; 32]);
        assert_eq!(hash.index(&items), None);
        items.push(SelectItem::Chart(select_chart_row(7)));
        assert_eq!(hash.index(&items), Some(2));
        let verified = ChartJumpTarget::Verified { chart_id: 8, sha256: [7; 32] };
        // Row 7 still carries the old hash after the file was replaced.
        assert_eq!(verified.index(&items), None);
        let mut other = select_chart_row(8);
        other.chart.as_mut().unwrap().sha256 = [7; 32];
        items.push(SelectItem::Chart(other));
        assert_eq!(verified.index(&items), Some(3));
    }

    #[test]
    fn registered_chart_jumps_keep_one_return_point_and_reject_missing_hashes() {
        let mut stack = vec!["parent".to_owned()];
        let mut indices = vec![2];
        let mut cursor = 3;
        for folder in ["one", "two", "two"] {
            let path = same_folder_path(folder);
            let action = SelectListAction::ShowChart {
                path: path.clone(),
                target: ChartJumpTarget::Verified { chart_id: 7, sha256: [7; 32] },
            };
            let load = |_: &[String]| {
                Ok((vec![SelectItem::Chart(select_chart_row(1))], SelectModeFilter::All))
            };
            assert!(
                prepare_select_list(&action, &stack, &indices, cursor, None, load)
                    .unwrap()
                    .is_none()
            );
            let list = prepare_select_list(&action, &stack, &indices, cursor, None, |_| {
                let items = vec![SelectItem::Chart(select_chart_row(7))];
                Ok((items, SelectModeFilter::All))
            })
            .unwrap()
            .unwrap();
            stack = list.folder_stack;
            indices = list.selected_index_stack;
            cursor = list.selected_index;
            assert_eq!(stack, ["parent".to_owned(), path]);
            assert_eq!(indices, [2, 3]);
        }
        let list =
            prepare_select_list(&SelectListAction::Exit, &stack, &indices, cursor, None, |_| {
                let items = (0..5).map(|i| SelectItem::Chart(select_chart_row(i))).collect();
                Ok((items, SelectModeFilter::All))
            })
            .unwrap()
            .unwrap();
        assert_eq!(list.folder_stack, ["parent"]);
        assert_eq!(list.selected_index_stack, [2]);
        assert_eq!(list.selected_index, 3);
    }
}
