//! Pure helpers for the Changes-tab diff viewer controls.
//!
//! Search, match stepping, scroll positioning and the file-list filter are
//! kept here as functions over plain data so they can be unit tested without a
//! GPUI window.

use std::ops::Range;

use crate::model::{ChangedFile, PreviewKind, PreviewLine};

/// Height of a hunk-header row in the diff body, matching the view.
pub const HUNK_ROW_HEIGHT: f32 = 32.0;

/// One search hit: a line index plus a byte range inside that line's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffMatch {
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

impl DiffMatch {
    pub fn range(self) -> Range<usize> {
        self.start..self.end
    }
}

/// Every non-overlapping occurrence of `query` in the preview lines.
///
/// Matching is ASCII case-insensitive. Non-ASCII text is compared exactly
/// (no Unicode case folding), and byte offsets stay valid because ASCII
/// lowercasing preserves the length of the string. Hunk headers are skipped:
/// they are metadata, not file content the user is searching through. An empty
/// query finds nothing.
#[cfg(test)]
pub fn find_diff_matches(lines: &[PreviewLine], query: &str) -> Vec<DiffMatch> {
    let query = query.to_ascii_lowercase();
    if query.is_empty() {
        return Vec::new();
    }

    let mut matches = Vec::new();
    for (line, preview) in lines.iter().enumerate() {
        if preview.kind == PreviewKind::Hunk {
            continue;
        }
        let haystack = preview.text.to_ascii_lowercase();
        let mut from = 0;
        while let Some(offset) = haystack[from..].find(&query) {
            let start = from + offset;
            let end = start + query.len();
            matches.push(DiffMatch { line, start, end });
            from = end;
        }
    }
    matches
}

/// Search matches over the tab-expanded text the diff canvas paints.
///
/// Tabs expand to spaces before rendering, so searching the raw preview would
/// report offsets that no longer line up with the painted glyphs.
pub fn find_diff_matches_expanded(
    lines: &[PreviewLine],
    query: &str,
    tab_width: u32,
) -> Vec<DiffMatch> {
    let query = query.to_ascii_lowercase();
    if query.is_empty() {
        return Vec::new();
    }

    let mut matches = Vec::new();
    for (line, preview) in lines.iter().enumerate() {
        if preview.kind == PreviewKind::Hunk {
            continue;
        }
        let expanded = crate::views::diff_view::expand_tabs(&preview.text, tab_width);
        let haystack = expanded.to_ascii_lowercase();
        let mut from = 0;
        while let Some(offset) = haystack[from..].find(&query) {
            let start = from + offset;
            let end = start + query.len();
            matches.push(DiffMatch { line, start, end });
            from = end;
        }
    }
    matches
}

/// The match a next/previous step lands on, wrapping at both ends.
///
/// With no current match, forward starts at the first and backward at the
/// last, so the first press after typing jumps straight into the list.
pub fn next_match_index(current: Option<usize>, count: usize, forward: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match (current.filter(|index| *index < count), forward) {
        (Some(index), true) => Some((index + 1) % count),
        (Some(index), false) => Some((index + count - 1) % count),
        (None, true) => Some(0),
        (None, false) => Some(count - 1),
    }
}

/// Height of one diff row.
pub fn diff_row_height(kind: PreviewKind, row_height: f32) -> f32 {
    match kind {
        PreviewKind::Hunk => HUNK_ROW_HEIGHT,
        _ => row_height,
    }
}

/// Positive scroll offset that brings `match_line` into view.
///
/// The diff body has fixed row heights, so the line's y position is the sum of
/// the rows above it. The match is placed a quarter of a viewport from the top
/// and clamped to the scrollable range (the caller negates it for GPUI's
/// bottom-left scroll offset).
pub fn diff_scroll_offset(
    lines: &[PreviewLine],
    match_line: usize,
    row_height: f32,
    viewport_height: f32,
) -> f32 {
    if lines.is_empty() {
        return 0.0;
    }
    let index = match_line.min(lines.len() - 1);
    let y: f32 = lines[..index]
        .iter()
        .map(|line| diff_row_height(line.kind, row_height))
        .sum();
    let content: f32 = lines
        .iter()
        .map(|line| diff_row_height(line.kind, row_height))
        .sum();
    let max_offset = (content - viewport_height).max(0.0);
    (y - viewport_height * 0.25).clamp(0.0, max_offset)
}

/// Whether a file survives the Changes-tab filter.
///
/// Case-insensitive substring match on the path, and on the pre-rename path so
/// a renamed file is findable by either name. An empty filter keeps everything.
pub fn file_matches_filter(file: &ChangedFile, filter: &str) -> bool {
    let filter = filter.trim().to_ascii_lowercase();
    if filter.is_empty() {
        return true;
    }
    if file.path.to_ascii_lowercase().contains(&filter) {
        return true;
    }
    file.orig_path
        .as_ref()
        .is_some_and(|orig| orig.to_ascii_lowercase().contains(&filter))
}

/// How one stretch of a line should be painted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Highlight {
    Plain,
    Match,
    /// The match Enter/next currently points at.
    ActiveMatch,
}

/// Split `text` into contiguous runs covering all of it, marking the search
/// hits. Out-of-range or overlapping matches are ignored rather than panicking
/// on a stale index.
pub fn highlight_runs(
    text: &str,
    matches: &[DiffMatch],
    active: Option<DiffMatch>,
) -> Vec<(Range<usize>, Highlight)> {
    let mut runs = Vec::new();
    let mut cursor = 0;
    for found in matches {
        if found.start < cursor
            || found.end > text.len()
            || found.start >= found.end
            || !text.is_char_boundary(found.start)
            || !text.is_char_boundary(found.end)
        {
            continue;
        }
        if cursor < found.start {
            runs.push((cursor..found.start, Highlight::Plain));
        }
        let kind = if Some(*found) == active {
            Highlight::ActiveMatch
        } else {
            Highlight::Match
        };
        runs.push((found.range(), kind));
        cursor = found.end;
    }
    if cursor < text.len() {
        runs.push((cursor..text.len(), Highlight::Plain));
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> PreviewLine {
        PreviewLine {
            kind: PreviewKind::Context,
            old_line: None,
            new_line: None,
            text: text.to_string(),
        }
    }

    fn hunk() -> PreviewLine {
        PreviewLine {
            kind: PreviewKind::Hunk,
            old_line: None,
            new_line: None,
            text: "@@ -1,2 +1,2 @@".to_string(),
        }
    }

    #[test]
    fn matches_are_case_insensitive_and_keep_every_occurrence() {
        let lines = vec![line("let Foo = foo;"), line("bar"), line("FOO again")];
        let matches = find_diff_matches(&lines, "foo");
        assert_eq!(
            matches,
            vec![
                DiffMatch {
                    line: 0,
                    start: 4,
                    end: 7
                },
                DiffMatch {
                    line: 0,
                    start: 10,
                    end: 13
                },
                DiffMatch {
                    line: 2,
                    start: 0,
                    end: 3
                },
            ]
        );
    }

    #[test]
    fn hunk_headers_and_empty_queries_find_nothing() {
        let lines = vec![hunk(), line("context")];
        assert!(find_diff_matches(&lines, "@@").is_empty());
        assert!(find_diff_matches(&lines, "").is_empty());
        assert!(find_diff_matches(&lines, "missing").is_empty());
    }

    #[test]
    fn unicode_text_matches_exactly_because_folding_is_ascii_only() {
        let lines = vec![line("École école")];
        let matches = find_diff_matches(&lines, "école");
        assert_eq!(matches.len(), 1, "É is not folded to é: {matches:?}");
        assert_eq!(matches[0].start, "École ".len());
    }

    #[test]
    fn next_and_previous_wrap_around_the_list() {
        assert_eq!(next_match_index(None, 0, true), None);
        assert_eq!(next_match_index(None, 3, true), Some(0));
        assert_eq!(next_match_index(None, 3, false), Some(2));
        assert_eq!(next_match_index(Some(2), 3, true), Some(0));
        assert_eq!(next_match_index(Some(0), 3, false), Some(2));
        assert_eq!(next_match_index(Some(1), 3, true), Some(2));
        assert_eq!(
            next_match_index(Some(9), 3, true),
            Some(0),
            "a stale index restarts at the first match"
        );
    }

    fn numbered(count: usize) -> Vec<PreviewLine> {
        (0..count)
            .map(|index| line(&format!("line {index}")))
            .collect()
    }

    #[test]
    fn scroll_offset_places_the_match_and_clamps_to_the_content() {
        let lines = numbered(10);
        assert_eq!(diff_scroll_offset(&lines, 0, 20.0, 100.0), 0.0);
        // Line 9 starts at 180; the content is 200 tall, so the largest
        // possible offset is 100.
        assert_eq!(diff_scroll_offset(&lines, 9, 20.0, 100.0), 100.0);
        // Line 5 starts at 100; a quarter viewport of headroom lands at 75.
        assert_eq!(diff_scroll_offset(&lines, 5, 20.0, 100.0), 75.0);
        assert_eq!(diff_scroll_offset(&[], 3, 20.0, 100.0), 0.0);
    }

    #[test]
    fn hunk_rows_take_their_own_height() {
        let lines = vec![hunk(), line("a"), line("b")];
        assert_eq!(diff_row_height(PreviewKind::Hunk, 22.0), HUNK_ROW_HEIGHT);
        assert_eq!(diff_row_height(PreviewKind::Added, 22.0), 22.0);
        // The hunk row is 32 tall, then two 22 rows: content 76, viewport 40.
        assert_eq!(diff_scroll_offset(&lines, 2, 22.0, 40.0), 36.0);
    }

    #[test]
    fn the_file_filter_matches_paths_origins_and_ignores_case() {
        let mut file = ChangedFile {
            path: "src/Views/Workbench.rs".to_string(),
            status: crate::model::FileChangeStatus::Modified,
            additions: 1,
            deletions: 0,
            staged: false,
            orig_path: None,
            diff_preview: Vec::new(),
            preview_truncated: false,
            lfs: false,
            submodule: false,
        };
        assert!(file_matches_filter(&file, ""));
        assert!(file_matches_filter(&file, "  "));
        assert!(file_matches_filter(&file, "views"));
        assert!(file_matches_filter(&file, "WORKBENCH"));
        assert!(!file_matches_filter(&file, "inspector"));

        file.orig_path = Some("src/old/Input.rs".to_string());
        assert!(file_matches_filter(&file, "input"));
        assert!(file_matches_filter(&file, "old/"));
    }

    #[test]
    fn highlight_runs_cover_the_line_and_mark_the_active_match() {
        let text = "abc abc";
        let matches = vec![
            DiffMatch {
                line: 0,
                start: 0,
                end: 3,
            },
            DiffMatch {
                line: 0,
                start: 4,
                end: 7,
            },
        ];
        assert_eq!(
            highlight_runs(text, &matches, Some(matches[1])),
            vec![
                (0..3, Highlight::Match),
                (3..4, Highlight::Plain),
                (4..7, Highlight::ActiveMatch),
            ]
        );
        assert_eq!(
            highlight_runs("no hits", &[], None),
            vec![(0..7, Highlight::Plain)]
        );
        // Stale ranges outside the text are skipped, not sliced.
        assert_eq!(
            highlight_runs(
                "short",
                &[DiffMatch {
                    line: 0,
                    start: 2,
                    end: 99
                }],
                None
            ),
            vec![(0..5, Highlight::Plain)]
        );
    }
}
