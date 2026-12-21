//! Line selection for partial staging, unstaging and discarding.
//!
//! The diff panel renders a unified patch with hunk headers and context. A
//! selection is stored as positions in that rendered list, keyed to the file
//! and the side of the index it was drawn from, so a stale selection can never
//! be applied to another file or to the staged/unstaged twin of the same one.
//!
//! Only added and removed lines are selectable: context lines exist on both
//! sides and hunk headers are not lines at all. [`patch_request`] turns the
//! positions back into the [`SelectedLine`] values core re-verifies against a
//! fresh `git diff` before it applies anything.

use std::collections::BTreeSet;

use vantage_core::git::patch::SelectedLine;
use vantage_core::state::LineKind;

use crate::model::{PreviewKind, PreviewLine};

/// Lines selected in one file's diff preview.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineSelection {
    /// Repository the selection belongs to.
    pub repo_id: String,
    /// Repository-relative path the selection belongs to.
    pub path: String,
    /// Whether it was drawn from the staged (HEAD→index) preview.
    pub staged: bool,
    /// Indices into that preview's line list.
    pub lines: BTreeSet<usize>,
    /// Last clicked line, the fixed end of a shift-click range.
    pub anchor: Option<usize>,
}

impl LineSelection {
    pub fn new(repo_id: &str, path: &str, staged: bool) -> Self {
        Self {
            repo_id: repo_id.to_string(),
            path: path.to_string(),
            staged,
            ..Default::default()
        }
    }

    /// Whether this selection belongs to the preview for `path` on that side
    /// of that repository.
    pub fn matches(&self, repo_id: &str, path: &str, staged: bool) -> bool {
        self.repo_id == repo_id && self.path == path && self.staged == staged
    }

    pub fn contains(&self, index: usize) -> bool {
        self.lines.contains(&index)
    }

    /// Number of selected lines.
    pub fn count(&self) -> usize {
        self.lines.len()
    }

    /// Apply a click on one rendered line.
    ///
    /// A plain click selects just that line (and clears it when it already was
    /// the only one), shift extends from the anchor, and the platform modifier
    /// toggles the line without dropping the rest.
    pub fn click(&mut self, lines: &[PreviewLine], index: usize, extend: bool, toggle: bool) {
        if !lines.get(index).is_some_and(is_selectable) {
            return;
        }

        if extend {
            let anchor = self.anchor.unwrap_or(index);
            let (start, end) = if anchor <= index {
                (anchor, index)
            } else {
                (index, anchor)
            };
            self.lines = (start..=end)
                .filter(|index| lines.get(*index).is_some_and(is_selectable))
                .collect();
            self.anchor = Some(anchor);
            return;
        }

        if toggle {
            if !self.lines.remove(&index) {
                self.lines.insert(index);
            }
            self.anchor = Some(index);
            return;
        }

        if self.lines.len() == 1 && self.lines.contains(&index) {
            self.lines.clear();
            self.anchor = None;
        } else {
            self.lines.clear();
            self.lines.insert(index);
            self.anchor = Some(index);
        }
    }

    /// Select every changed line of a hunk, or clear them when all are already
    /// selected.
    pub fn toggle_hunk(&mut self, lines: &[PreviewLine], hunk_index: usize) {
        let Some((start, end)) = hunk_bounds(lines, hunk_index) else {
            return;
        };
        let selectable: Vec<usize> = (start..end)
            .filter(|index| is_selectable(&lines[*index]))
            .collect();
        if selectable.is_empty() {
            return;
        }
        let all = selectable.iter().all(|index| self.lines.contains(index));
        for index in selectable {
            if all {
                self.lines.remove(&index);
            } else {
                self.lines.insert(index);
            }
        }
        self.anchor = Some(start);
    }
}

/// The selection for this repository, file and side, starting a fresh one when
/// the stored selection belongs to another preview.
pub fn selection_entry<'a>(
    selection: &'a mut Option<LineSelection>,
    repo_id: &str,
    path: &str,
    staged: bool,
) -> &'a mut LineSelection {
    let stale = selection
        .as_ref()
        .is_none_or(|current| !current.matches(repo_id, path, staged));
    if stale {
        *selection = Some(LineSelection::new(repo_id, path, staged));
    }
    selection.as_mut().expect("selection was just set")
}

/// The stored selection, only when it still describes this preview.
pub fn active_selection<'a>(
    selection: &'a Option<LineSelection>,
    repo_id: &str,
    path: &str,
    staged: bool,
) -> Option<&'a LineSelection> {
    selection
        .as_ref()
        .filter(|current| current.matches(repo_id, path, staged))
}

/// A changed line can be staged; context lines and hunk headers cannot.
pub fn is_selectable(line: &PreviewLine) -> bool {
    matches!(line.kind, PreviewKind::Added | PreviewKind::Removed)
}

/// Body range of the hunk whose header is at `hunk_index`, excluding the
/// header itself and stopping before the next one.
fn hunk_bounds(lines: &[PreviewLine], hunk_index: usize) -> Option<(usize, usize)> {
    if lines.get(hunk_index)?.kind != PreviewKind::Hunk {
        return None;
    }
    let end = lines[hunk_index + 1..]
        .iter()
        .position(|line| line.kind == PreviewKind::Hunk)
        .map(|offset| hunk_index + 1 + offset)
        .unwrap_or(lines.len());
    Some((hunk_index + 1, end))
}

/// Build the patch request core verifies: the selected added/removed lines with
/// their numbers and rendered text.
///
/// Indices that no longer exist in the preview (a refresh landed between the
/// click and the action) and non-change lines are dropped. An empty result is
/// what the caller reports as "select at least one line".
pub fn patch_request(lines: &[PreviewLine], selection: &LineSelection) -> Vec<SelectedLine> {
    selection
        .lines
        .iter()
        .filter_map(|index| lines.get(*index))
        .filter(|line| is_selectable(line))
        .map(|line| SelectedLine {
            kind: match line.kind {
                PreviewKind::Added => LineKind::Add,
                PreviewKind::Removed => LineKind::Del,
                _ => unreachable!("filtered to added/removed"),
            },
            old_no: line.old_line,
            new_no: line.new_line,
            text: line.text.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: PreviewKind, old: Option<u32>, new: Option<u32>, text: &str) -> PreviewLine {
        PreviewLine {
            kind,
            old_line: old,
            new_line: new,
            text: text.to_string(),
        }
    }

    /// Two hunks with context so ranges have something to skip:
    /// 0 hunk, 1 context, 2 removed, 3 added, 4 context, 5 hunk, 6 added,
    /// 7 removed.
    fn preview() -> Vec<PreviewLine> {
        vec![
            line(PreviewKind::Hunk, None, None, "@@ -1,3 +1,3 @@"),
            line(PreviewKind::Context, Some(1), Some(1), "keep"),
            line(PreviewKind::Removed, Some(2), None, "old"),
            line(PreviewKind::Added, None, Some(2), "new"),
            line(PreviewKind::Context, Some(3), Some(3), "keep"),
            line(PreviewKind::Hunk, None, None, "@@ -10,2 +10,2 @@"),
            line(PreviewKind::Added, None, Some(10), "more"),
            line(PreviewKind::Removed, Some(11), None, "gone"),
        ]
    }

    #[test]
    fn patch_request_carries_only_changed_lines_with_their_numbers() {
        let mut selection = LineSelection::new("repo-1", "f.txt", false);
        selection.lines = [1, 2, 3, 6].into_iter().collect();

        let request = patch_request(&preview(), &selection);

        assert_eq!(request.len(), 3, "context is not a patch line");
        assert_eq!(request[0].kind, LineKind::Del);
        assert_eq!(request[0].old_no, Some(2));
        assert_eq!(request[0].new_no, None);
        assert_eq!(request[0].text, "old");
        assert_eq!(request[1].kind, LineKind::Add);
        assert_eq!(request[1].old_no, None);
        assert_eq!(request[1].new_no, Some(2));
        assert_eq!(request[2].text, "more");
    }

    #[test]
    fn patch_request_ignores_lines_that_no_longer_exist() {
        let mut selection = LineSelection::new("repo-1", "f.txt", false);
        selection.lines = [2, 99].into_iter().collect();

        let request = patch_request(&preview(), &selection);

        assert_eq!(request.len(), 1, "the stale index is dropped");
        assert_eq!(request[0].text, "old");
    }

    #[test]
    fn a_plain_click_selects_one_line_and_a_second_click_clears_it() {
        let lines = preview();
        let mut selection = LineSelection::new("repo-1", "f.txt", false);

        selection.click(&lines, 2, false, false);
        assert_eq!(selection.lines, [2].into_iter().collect());
        assert_eq!(selection.anchor, Some(2));

        selection.click(&lines, 2, false, false);
        assert!(
            selection.lines.is_empty(),
            "clicking the only selection clears it"
        );
        assert_eq!(selection.anchor, None);

        selection.click(&lines, 3, false, false);
        selection.click(&lines, 6, false, false);
        assert_eq!(
            selection.lines,
            [6].into_iter().collect(),
            "a plain click replaces the previous selection"
        );
    }

    #[test]
    fn a_click_on_context_or_a_hunk_is_ignored() {
        let lines = preview();
        let mut selection = LineSelection::new("repo-1", "f.txt", false);

        selection.click(&lines, 1, false, false);
        selection.click(&lines, 0, false, false);

        assert!(selection.lines.is_empty());
        assert_eq!(selection.anchor, None);
    }

    #[test]
    fn shift_click_selects_the_range_between_changed_lines() {
        let lines = preview();
        let mut selection = LineSelection::new("repo-1", "f.txt", false);

        selection.click(&lines, 2, false, false);
        selection.click(&lines, 6, true, false);

        assert_eq!(
            selection.lines,
            [2, 3, 6].into_iter().collect(),
            "context and the hunk header between them are skipped"
        );
        assert_eq!(selection.anchor, Some(2), "the anchor stays put");

        // Extending backwards from the same anchor mirrors the range.
        selection.click(&lines, 7, true, false);
        assert_eq!(selection.lines, [2, 3, 6, 7].into_iter().collect());
    }

    #[test]
    fn shift_click_without_an_anchor_starts_from_the_clicked_line() {
        let lines = preview();
        let mut selection = LineSelection::new("repo-1", "f.txt", false);

        selection.click(&lines, 3, true, false);

        assert_eq!(selection.lines, [3].into_iter().collect());
        assert_eq!(selection.anchor, Some(3));
    }

    #[test]
    fn the_platform_modifier_toggles_without_dropping_the_rest() {
        let lines = preview();
        let mut selection = LineSelection::new("repo-1", "f.txt", false);

        selection.click(&lines, 2, false, false);
        selection.click(&lines, 6, false, true);
        assert_eq!(selection.lines, [2, 6].into_iter().collect());

        selection.click(&lines, 2, false, true);
        assert_eq!(selection.lines, [6].into_iter().collect());
        assert_eq!(selection.anchor, Some(2));
    }

    #[test]
    fn clicking_a_hunk_header_toggles_all_of_its_changed_lines() {
        let lines = preview();
        let mut selection = LineSelection::new("repo-1", "f.txt", false);

        selection.toggle_hunk(&lines, 0);
        assert_eq!(selection.lines, [2, 3].into_iter().collect());

        selection.toggle_hunk(&lines, 0);
        assert!(
            selection.lines.is_empty(),
            "the second click clears the hunk"
        );

        selection.toggle_hunk(&lines, 5);
        assert_eq!(selection.lines, [6, 7].into_iter().collect());
    }

    #[test]
    fn a_hunk_toggle_keeps_lines_selected_in_other_hunks() {
        let lines = preview();
        let mut selection = LineSelection::new("repo-1", "f.txt", false);

        selection.toggle_hunk(&lines, 0);
        selection.toggle_hunk(&lines, 5);

        assert_eq!(selection.lines, [2, 3, 6, 7].into_iter().collect());
    }

    #[test]
    fn toggling_a_hunk_header_that_is_not_one_is_ignored() {
        let lines = preview();
        let mut selection = LineSelection::new("repo-1", "f.txt", false);

        selection.toggle_hunk(&lines, 2);

        assert!(selection.lines.is_empty());
    }

    #[test]
    fn a_selection_is_only_valid_for_the_repo_file_and_side_it_was_drawn_from() {
        let mut stored = Some(LineSelection::new("repo-1", "a.txt", false));

        assert!(active_selection(&stored, "repo-1", "a.txt", false).is_some());
        assert!(
            active_selection(&stored, "repo-1", "a.txt", true).is_none(),
            "the staged preview is a different set of lines"
        );
        assert!(active_selection(&stored, "repo-1", "b.txt", false).is_none());
        assert!(
            active_selection(&stored, "repo-2", "a.txt", false).is_none(),
            "another repository can have a file with the same relative path"
        );

        let entry = selection_entry(&mut stored, "repo-2", "b.txt", true);
        entry.click(&preview(), 2, false, false);
        let stored = stored.expect("a selection exists");
        assert!(
            stored.matches("repo-2", "b.txt", true),
            "a stale key is replaced"
        );
        assert_eq!(stored.lines, [2].into_iter().collect());
    }
}
