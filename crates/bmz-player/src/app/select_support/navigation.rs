use super::*;

#[derive(Debug, Clone)]
pub(in crate::app) enum SelectChartTarget {
    Difficulty(u8),
    Sha256([u8; 32]),
}

/// Ignore table hints and uninstalled rows, even if their hash matches.
pub(in crate::app) fn registered_chart_index(
    items: &[SelectItem],
    sha256: [u8; 32],
) -> Option<usize> {
    items.iter().position(|item| {
        let SelectItem::Chart(row) = item else { return false };
        row.chart.as_ref().is_some_and(|chart| chart.sha256 == sha256)
    })
}

#[derive(Debug, Clone)]
pub(in crate::app) enum SelectListAction {
    Enter(String),
    EnterChart { path: String, target: SelectChartTarget },
    CycleOwnedKeys(bool),
    Refresh,
    RefreshDownloads,
    RefreshSelectedChartFolder(String),
    Exit,
}

impl SelectListAction {
    pub(in crate::app) fn is_navigation(&self) -> bool {
        matches!(
            self,
            Self::Enter(_) | Self::EnterChart { .. } | Self::CycleOwnedKeys(_) | Self::Exit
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
        titles.resize(self.folder_stack.len(), None);
        if let SelectListAction::Enter(path) | SelectListAction::EnterChart { path, .. } = action
            && let Some(title) = titles.last_mut()
        {
            let item = match action {
                SelectListAction::EnterChart { target: SelectChartTarget::Sha256(_), .. } => {
                    self.items.get(self.selected_index)
                }
                _ => self.selected_index_stack.last().and_then(|&index| parent_items.get(index)),
            };
            *title = item.and_then(|item| select_flow_navigation::entered_folder_title(item, path));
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
        SelectListAction::Enter(path) => {
            stack.push(path.clone());
            indices.push(index);
            index = 0;
            if parse_same_folder_path(path).is_none() {
                key = None;
            }
        }
        SelectListAction::EnterChart { path, target } => {
            // Repeated external selections reuse a single same-folder view.
            // Escape still returns to the original parent and cursor.
            if matches!(target, SelectChartTarget::Sha256(_))
                && let Some(current) = stack.last_mut()
                && parse_same_folder_path(current).is_some()
            {
                current.clone_from(path);
            } else if stack.last() != Some(path) {
                stack.push(path.clone());
                indices.push(index);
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
        SelectListAction::Refresh
        | SelectListAction::RefreshDownloads
        | SelectListAction::CycleOwnedKeys(_) => {}
    }
    let mut left_empty_folder = false;
    loop {
        let (items, mode_filter) = load(&stack)?;
        if let SelectListAction::EnterChart { path, target } = action {
            let Some(folder) = parse_same_folder_path(path) else { return Ok(None) };
            let position = match target {
                SelectChartTarget::Difficulty(difficulty) => {
                    sibling_chart_index(&items, folder, *difficulty)
                }
                SelectChartTarget::Sha256(hash) => registered_chart_index(&items, *hash),
            };
            let Some(position) = position else { return Ok(None) };
            index = position;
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
        assert_eq!(registered_chart_index(&items, [7; 32]), None);
        items.push(SelectItem::Chart(select_chart_row(7)));
        assert_eq!(registered_chart_index(&items, [7; 32]), Some(2));
    }

    #[test]
    fn registered_chart_jumps_keep_one_return_point_and_reject_missing_hashes() {
        let mut stack = vec!["parent".to_owned()];
        let mut indices = vec![2];
        let mut cursor = 3;
        for folder in ["one", "two", "two"] {
            let path = same_folder_path(folder);
            let action = SelectListAction::EnterChart {
                path: path.clone(),
                target: SelectChartTarget::Sha256([7; 32]),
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
