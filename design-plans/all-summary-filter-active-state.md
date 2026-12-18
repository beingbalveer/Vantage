# Plan: Mark the All summary filter active in the unfiltered state

- **Status:** Ready to implement
- **Audited commit:** `71049d1d28fee94411ad067460a6798f9b54176c`
- **Surface:** Dashboard inventory — the summary strip above the repository list, used by **All Repositories** and **Needs Attention**.
- **Finding:** The default unfiltered state marks no summary filter as active; the All item can never reach its selected appearance.
- **Owner:** `VantageApp::render_summary_strip` in `crates/vantage/src/views/repo_table.rs`
- **Dependencies:** None

## Problem

The summary strip presents four mutually exclusive filters: All, Uncommitted, Unpushed, and Clean. Its module comment states the contract:

> Each item is a filter, and the active one is marked so the list state is never ambiguous.
> — `crates/vantage/src/views/repo_table.rs:457-458`

The rendering code marks an item only when the stored filter is exactly that item:

```rust
let selected = active == Some(filter);
```

— `crates/vantage/src/views/repo_table.rs:510`

But selecting All stores `None`, not `Some(SummaryFilter::All)`:

```rust
pub fn toggle_summary_filter(&mut self, filter: SummaryFilter, cx: &mut Context<Self>) {
    self.summary_filter = match self.summary_filter {
        Some(current) if current == filter => None,
        _ if filter == SummaryFilter::All => None,
        _ => Some(filter),
    };
    cx.notify();
}
```

— `crates/vantage/src/app.rs:2879-2885`

The initial state is also `None` (`crates/vantage/src/app.rs:987`), and `clear_summary_filter` sets `None` (`crates/vantage/src/app.rs:2888-2892`). There is no code path that stores `Some(SummaryFilter::All)`, so the All item's selected branch is unreachable.

Only the `selected` flag paints the active background and the active count colour:

```rust
.when(selected, |d| d.bg(theme.nav_active_bg))
.when(!selected, |d| d.hover(move |s| s.bg(theme.nav_hover_bg)));
```

— `crates/vantage/src/views/repo_table.rs:527-528`

The result is four visually unselected filters on launch and after Clear, even though the list is in the All state.

## Required behaviour

- When `summary_filter` is `None`, the All item renders as the selected filter.
- When `summary_filter` is `Some(Uncommitted)`, `Some(Unpushed)`, or `Some(Clean)`, only that item renders as selected; All does not.
- Selecting All still clears the filter exactly as it does today. Filtering semantics, counts, labels, spacing, and hover behaviour must not change.
- The behaviour is identical in **All Repositories** and **Needs Attention**, and in both full and compact summary densities.

This is a presentation-only change: derive the selected flag from the existing filter state. Do not change the state model or the meaning of `None`.

## Implementation

All edits are in `crates/vantage/src/views/repo_table.rs`.

### 1. Add a small selection predicate

Place this helper above `render_summary_strip` or immediately above the `impl VantageApp` block that contains it:

```rust
/// The All item is the selected filter whenever no narrower filter is stored.
fn summary_item_selected(active: Option<SummaryFilter>, filter: SummaryFilter) -> bool {
    active == Some(filter) || (active.is_none() && filter == SummaryFilter::All)
}
```

`SummaryFilter` is already imported at the top of the file:
`use crate::app::{SummaryFilter, VantageApp, REPO_LIST_KEY_CONTEXT};`

### 2. Use the predicate when rendering each item

Replace line 510:

```rust
let selected = active == Some(filter);
```

with:

```rust
let selected = summary_item_selected(active, filter);
```

No other rendering changes are required. The existing `selected` branches already supply the active background (`theme.nav_active_bg`) and active count colour (`theme.text_app`).

### 3. Add a regression test

In the existing `#[cfg(test)] mod tests` at the bottom of `repo_table.rs`, add the missing import and one focused test:

```rust
use super::summary_item_selected;
use crate::app::{SummaryFilter, VantageApp};
```

(The existing line already imports `VantageApp`; merge the imports rather than duplicating them.)

```rust
#[test]
fn summary_item_selection_follows_the_filter_state() {
    assert!(
        summary_item_selected(None, SummaryFilter::All),
        "the unfiltered strip must show All as selected"
    );
    assert!(!summary_item_selected(
        None,
        SummaryFilter::Uncommitted
    ));
    assert!(!summary_item_selected(
        Some(SummaryFilter::Uncommitted),
        SummaryFilter::All
    ));
    assert!(summary_item_selected(
        Some(SummaryFilter::Uncommitted),
        SummaryFilter::Uncommitted
    ));
}
```

This test exercises the same predicate the renderer uses, so it protects the regression without needing GPUI style inspection.

## Verification

Run:

```sh
cargo test -p vantage summary_item_selection_follows_the_filter_state
```

Then perform a manual pass:

1. Launch the app with `cargo run -p vantage` (optionally `VANTAGE_STATE=dark,sidebar cargo run -p vantage`).
2. On launch, with no filter chosen, confirm the **All** item in the summary strip carries the active background and its count uses the primary text colour. The other three items must not look selected.
3. Click **Uncommitted**. Confirm only Uncommitted is highlighted, All is not, and the list narrows as before.
4. Click **All**. Confirm the filter clears, the full list returns, and All becomes highlighted again.
5. Click **Clear** while a filter is active. Confirm the filter clears and All becomes highlighted.
6. Repeat steps 2–5 with the inspector open at a width where the strip is compact (for example 1470 px with the inspector at its default fraction), and in the **Needs Attention** section.

## Out of scope

- Do not change `toggle_summary_filter`, `clear_summary_filter`, or `summary_filter`'s type or initial value.
- Do not change the summary labels, counts, density thresholds, colour dots, spacing, or hit targets.
- Do not change the All filter's meaning: it clears the summary filter; it does not clear the active group or section.
- Do not touch the other audit findings.

## Acceptance criteria

- `summary_item_selected(None, SummaryFilter::All)` is `true`.
- `summary_item_selected(None, SummaryFilter::Uncommitted | Unpushed | Clean)` is `false`.
- `summary_item_selected(Some(filter), filter)` is `true` for every variant.
- `summary_item_selected(Some(non_all), SummaryFilter::All)` is `false`.
- In the running app, the All item is visibly selected on launch, after Clear, and after clicking All; when another filter is active, only that filter is selected.
- No filtering, layout, copy, or persisted-state behaviour changes.

## Risks and rollback

The only risk is implying that the list has no group or section filter when All is highlighted. That is existing behaviour: All represents the summary category filter only, while the sidebar continues to show the active group and section. Do not compensate by changing the counts or removing the group/section filters.

The change is render-only and has no persisted state. Roll back by reverting the predicate use and removing the helper and test. The helper can also remain with the original expression restored if a partial rollback is preferred.
