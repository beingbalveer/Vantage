//! Pure layout helpers for the diff viewer: split pairing and tab expansion.
//!
//! Kept apart from the GPUI rendering so the pairing rules and tab stops can
//! be tested without a window, and so the search code can share the exact
//! text the canvas paints.

use crate::model::{PreviewKind, PreviewLine};
use crate::views::diff_search::HUNK_ROW_HEIGHT;

/// One row of the side-by-side diff.
///
/// Indices point back into the original unified preview lines, which keeps
/// search matches and line numbers tied to the same source of truth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitRow {
    Hunk(usize),
    /// A context line appears on both sides with the same index.
    Context(usize),
    /// A changed line pair. Either side is `None` when a change has no
    /// counterpart (an addition with no deletion, or vice versa).
    Change {
        left: Option<usize>,
        right: Option<usize>,
    },
}

impl SplitRow {
    /// Whether this row displays the given unified line index.
    pub fn contains_line(self, line: usize) -> bool {
        match self {
            SplitRow::Hunk(index) | SplitRow::Context(index) => index == line,
            SplitRow::Change { left, right } => left == Some(line) || right == Some(line),
        }
    }

    /// Height of this row, mirroring the canvas: hunk headers are taller.
    pub fn height(self, row_height: f32) -> f32 {
        match self {
            SplitRow::Hunk(_) => HUNK_ROW_HEIGHT,
            _ => row_height,
        }
    }
}

/// Pair removed and added lines inside each change block for side-by-side
/// rendering. Context lines and hunk headers stay full-width rows.
///
/// A run of consecutive removals and additions is split into two ordered
/// lists and zipped by position, so a two-removal/two-addition edit pairs
/// line-for-line while a pure addition leaves the left cell empty.
pub fn split_rows(lines: &[PreviewLine]) -> Vec<SplitRow> {
    let mut rows = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        match lines[index].kind {
            PreviewKind::Hunk => {
                rows.push(SplitRow::Hunk(index));
                index += 1;
            }
            PreviewKind::Context => {
                rows.push(SplitRow::Context(index));
                index += 1;
            }
            PreviewKind::Added | PreviewKind::Removed => {
                let mut removed = Vec::new();
                let mut added = Vec::new();
                while index < lines.len() {
                    match lines[index].kind {
                        PreviewKind::Removed => removed.push(index),
                        PreviewKind::Added => added.push(index),
                        _ => break,
                    }
                    index += 1;
                }
                let count = removed.len().max(added.len());
                for offset in 0..count {
                    rows.push(SplitRow::Change {
                        left: removed.get(offset).copied(),
                        right: added.get(offset).copied(),
                    });
                }
            }
        }
    }
    rows
}

/// Expand tabs to spaces at fixed column stops, counting ordinary chars as one
/// column. Rendering and search both use this so match offsets line up with
/// the painted text.
pub fn expand_tabs(text: &str, tab_width: u32) -> String {
    let width = tab_width.max(1) as usize;
    if !text.contains('\t') {
        return text.to_string();
    }
    let mut expanded = String::with_capacity(text.len());
    let mut column = 0usize;
    for ch in text.chars() {
        if ch == '\t' {
            let spaces = width - (column % width);
            for _ in 0..spaces {
                expanded.push(' ');
            }
            column += spaces;
        } else {
            expanded.push(ch);
            column += 1;
        }
    }
    expanded
}

/// Scroll offset that brings a unified line index into view in split mode.
///
/// The split layout folds deletion/addition pairs into one row, so a match's
/// y position is the sum of the split rows above the row that owns it.
pub fn split_scroll_offset(
    lines: &[PreviewLine],
    match_line: usize,
    row_height: f32,
    viewport_height: f32,
) -> f32 {
    if lines.is_empty() {
        return 0.0;
    }
    let rows = split_rows(lines);
    let target = rows
        .iter()
        .position(|row| row.contains_line(match_line))
        .unwrap_or_else(|| rows.len().saturating_sub(1));
    let y: f32 = rows[..target]
        .iter()
        .map(|row| row.height(row_height))
        .sum();
    let content: f32 = rows.iter().map(|row| row.height(row_height)).sum();
    let max_offset = (content - viewport_height).max(0.0);
    (y - viewport_height * 0.25).clamp(0.0, max_offset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::diff_search::DiffMatch;

    fn line(kind: PreviewKind, text: &str) -> PreviewLine {
        PreviewLine {
            kind,
            old_line: None,
            new_line: None,
            text: text.to_string(),
        }
    }

    #[test]
    fn split_pairs_removed_and_added_lines_by_position() {
        let lines = vec![
            line(PreviewKind::Hunk, "@@ -1,4 +1,4 @@"),
            line(PreviewKind::Context, "keep"),
            line(PreviewKind::Removed, "old one"),
            line(PreviewKind::Removed, "old two"),
            line(PreviewKind::Added, "new one"),
            line(PreviewKind::Added, "new two"),
            line(PreviewKind::Context, "tail"),
        ];
        let rows = split_rows(&lines);
        assert_eq!(
            rows,
            vec![
                SplitRow::Hunk(0),
                SplitRow::Context(1),
                SplitRow::Change {
                    left: Some(2),
                    right: Some(4)
                },
                SplitRow::Change {
                    left: Some(3),
                    right: Some(5)
                },
                SplitRow::Context(6),
            ]
        );
    }

    #[test]
    fn split_leaves_missing_counterparts_empty() {
        let lines = vec![
            line(PreviewKind::Removed, "gone"),
            line(PreviewKind::Added, "new a"),
            line(PreviewKind::Added, "new b"),
            line(PreviewKind::Removed, "gone b"),
            line(PreviewKind::Added, "new c"),
        ];
        let rows = split_rows(&lines);
        assert_eq!(
            rows,
            vec![
                SplitRow::Change {
                    left: Some(0),
                    right: Some(1)
                },
                SplitRow::Change {
                    left: Some(3),
                    right: Some(2)
                },
                SplitRow::Change {
                    left: None,
                    right: Some(4)
                },
            ]
        );
    }

    #[test]
    fn split_keeps_only_additions_on_the_right_and_only_removals_on_the_left() {
        let added = split_rows(&[
            line(PreviewKind::Added, "fresh 1"),
            line(PreviewKind::Added, "fresh 2"),
        ]);
        assert_eq!(
            added,
            vec![
                SplitRow::Change {
                    left: None,
                    right: Some(0)
                },
                SplitRow::Change {
                    left: None,
                    right: Some(1)
                },
            ]
        );
        let removed = split_rows(&[
            line(PreviewKind::Removed, "drop 1"),
            line(PreviewKind::Removed, "drop 2"),
        ]);
        assert_eq!(
            removed,
            vec![
                SplitRow::Change {
                    left: Some(0),
                    right: None
                },
                SplitRow::Change {
                    left: Some(1),
                    right: None
                },
            ]
        );
    }

    #[test]
    fn split_scroll_offset_follows_the_folded_rows() {
        let lines = vec![
            line(PreviewKind::Hunk, "@@ -1,3 +1,3 @@"),
            line(PreviewKind::Removed, "old"),
            line(PreviewKind::Added, "new"),
            line(PreviewKind::Context, "context"),
        ];
        // Split rows: hunk 32, one change 22, one context 22 => content 76.
        // Matching the context line starts at y=54. Viewport 40 has max 36.
        assert_eq!(split_scroll_offset(&lines, 3, 22.0, 40.0), 36.0);
        // The folded added line shares the change row at y=32, offset 22.
        assert_eq!(split_scroll_offset(&lines, 2, 22.0, 40.0), 22.0);
        // The removed line on the same row resolves to the same position.
        assert_eq!(split_scroll_offset(&lines, 1, 22.0, 40.0), 22.0);
    }

    #[test]
    fn tabs_expand_to_the_next_column_stop() {
        assert_eq!(expand_tabs("a\tb", 4), "a   b");
        assert_eq!(expand_tabs("\tx", 4), "    x");
        assert_eq!(expand_tabs("\tx", 2), "  x");
        assert_eq!(expand_tabs("1234\tx", 4), "1234    x");
        assert_eq!(expand_tabs("a\tb\tc", 8), "a       b       c");
        assert_eq!(expand_tabs("no tabs", 4), "no tabs");
        assert_eq!(expand_tabs("a\tb", 0), "a b", "zero width clamps to one");
        // Wider chars count as one column, matching the monospace grid.
        assert_eq!(expand_tabs("ê\tb", 4), "ê   b");
    }

    #[test]
    fn display_matches_use_expanded_tab_offsets() {
        let lines = vec![
            line(PreviewKind::Context, "a\tneedle"),
            line(PreviewKind::Hunk, "@@ -1 +1 @@ needle"),
        ];
        let matches = crate::views::diff_search::find_diff_matches_expanded(&lines, "needle", 4);
        assert_eq!(
            matches,
            vec![DiffMatch {
                line: 0,
                start: 4,
                end: 10
            }]
        );
    }
}
