# Vantage — UI, Color & Contrast Design Review

Your layout architecture is already clean and feels like a native macOS developer tool. The "faded" look comes from **four root causes**:

1. **Flat surface layering** — The toolbar (`#FFFFFF`), sidebar (`~#F7F7F8`), and main diff canvas (`~#F5F5F6`) sit within ~2% luminance of each other, so the window reads as one washed-out sheet.
2. **Low-contrast borders & controls** — Hairline dividers, checkboxes, white-on-white pills, and the pale blue `Commit` button (`~1.96:1` contrast) lack visual edge definition.
3. **Sunken, borderless inputs** — The commit inputs use a flat gray fill with no border, making them look disabled instead of interactive.
4. **Sidebar text collisions** — File paths clip directly into `+X -Y` diff stats with no ellipsis truncation or right-side gutter.

> [!TIP]
> Because your app organizes UI styles in `crates/vantage/src/ui/tokens.rs`, updating the core palette tokens first will fix roughly 70% of the faded appearance in one pass.

---

## 1. Global Surface & Border System (Replace First)

Move from muddy neutral grays to a crisp **cool-slate elevation hierarchy** where the primary workspace (diff pane) is the brightest surface, the sidebar steps down gently to frame it, and the borders are unmistakably visible.

| Token | Role | Current Feel | Recommended Hex | Contrast / Notes |
| --- | --- | --- | --- | --- |
| `bg.canvas` | Main diff viewport | Pale gray (`~#F5F5F6`) | `#FFFFFF` | Pure crisp canvas for code diffs & empty state |
| `bg.sidebar` | Left file list panel | Almost identical gray | `#F1F5F9` | Clear tonal step vs. `#FFFFFF` main canvas |
| `bg.toolbar` | Top titlebar / header | Pure white, blends in | `#FFFFFF` | Anchored by a sharper bottom divider |
| `bg.composer` | Bottom-left commit footer | White, blends into list | `#F8FAFC` | Subtle lift separating form from scrolling list |
| `bg.input` | Text fields (default) | Flat gray, no border | `#FFFFFF` | Looks interactive & editable immediately |
| `bg.surface_subtle` | Empty drop zone / icon tile | Muddy pale gray | `#E2E8F0` / `#F1F5F9` | Use `#F8FAFC` for dashed box, `#E2E8F0` for icon tile |
| `bg.row_hover` | Hovered file row | Unclear | `#E2E8F0` (65% alpha) | Soft, unmistakable hover target |
| `bg.row_selected` | Selected file row | — | `#DBEAFE` | Pair with `2px` left bar `#2563EB` |
| `border.subtle` | Inner hairline / row dividers | Nearly invisible | `#E2E8F0` | Clean structural separation |
| `border.default` | Main pane dividers, buttons | Too faint | `#CBD5E1` | Crisp edge between sidebar, toolbar, and canvas |
| `border.control` | Unchecked checkboxes, inputs | Disappears completely | `#7A899E` (on `#F1F5F9`) | **3.25:1** — passes WCAG 1.4.11 (≥ 3:1 non-text) |
| `border.focus` | Focused input / button ring | Missing | `#2563EB` (`2px` outline) | Pair with soft `rgba(37, 99, 235, 0.18)` halo |

---

## 2. Typography & Text Color Hierarchy

| Token | Role | Recommended Hex | Ratio (on `#F1F5F9` / `#FFFFFF`) | Size / Weight |
| --- | --- | --- | --- | --- |
| `text.primary` | Headings, repo name, filenames | `#0F172A` | **16.3:1** / **17.85:1** | `13px`–`14px` Medium/Semibold (`500`–`600`) |
| `text.secondary` | Body copy, inactive tabs, branch | `#475569` | **6.92:1** / **7.58:1** | `12.5px`–`13px` Regular/Medium |
| `text.muted` | Relative dir paths, section headers | `#526071` | **5.86:1** (on `#F1F5F9`) | `11px`–`12px` Regular |
| `text.placeholder` | Input placeholders | `#64748B` | **4.76:1** (on `#FFFFFF`) | `13px` Regular (distinct from typed `#0F172A`) |
| `text.accent` | Interactive links (`Stage all`) | `#1D4ED8` | **6.12:1** (on `#F1F5F9`) | `11.5px` Semibold (`600`) |

---

## 3. Section-by-Section Review & Exact Changes

### A. Top Titlebar / Toolbar
**Current issues**
- Pure white pills sit on a pure white toolbar with barely-there borders, so `All Repos`, `Vantage / staging`, inactive tabs, and `Fetch` float loosely without grounding.
- The active `Changes 22` tab is pure black, creating a stark contrast cliff against the washed-out UI around it.
- Four separate pill tabs with gaps fragment the center navigation.

**Exact changes**
- **Height & padding**: `52px` height, `0 14px` horizontal padding, bottom border `1px solid #CBD5E1` (or `#E2E8F0` + subtle shadow `0 1px 0 rgba(15, 23, 42, 0.04)`).
- **`All Repos [Esc]` button**:
  - Background `#FFFFFF`, border `1px solid #CBD5E1`, radius `8px` (switch from full pill for tighter macOS consistency), height `30px`, padding `0 10px`, text `12.5px` `#0F172A` (`500`).
  - `Esc` keycap: background `#F1F5F9`, border `1px solid #CBD5E1`, radius `4px`, padding `1px 5px`, font `10.5px` monospace `#475569` (**6.92:1**).
- **`Vantage / staging ⌄` selector**:
  - Background `#FFFFFF`, border `1px solid #CBD5E1`, radius `8px`, height `30px`, padding `0 10px`.
  - `Vantage`: `#0F172A` (`600`), `/` separator: `#94A3B8`, `staging`: `#334155` (`500`), branch icon & chevron: `#475569` (size `14px`).
- **Center Tabs (`Changes`, `Commits`, `Branches`, `PRs`)**:
  - Wrap all four in a **single segmented control container**: background `#F1F5F9`, border `1px solid #E2E8F0`, radius `9px`, padding `3px`, gap `2px`.
  - **Active tab**: background `#1E293B` (rich slate-navy instead of harsh `#000000`), radius `6px`, height `26px`, text `#FFFFFF` (**14.63:1**), padding `0 10px`.
    - Active count badge: background `#334155`, text `#F1F5F9` (**9.45:1**), radius `999px`, padding `1px 6px`, `11px` tabular-nums.
  - **Inactive tabs**: transparent background (hover `#E2E8F0`), text `#475569` (**6.92:1**), count text `#64748B`, `12.5px` Medium (`500`).
- **Right Toolbar Cluster (`Fetch | ↓ 0 | ↑ 0`)**:
  - Single grouped pill/button: background `#FFFFFF`, border `1px solid #CBD5E1`, radius `8px`, height `30px`, internal dividers `1px solid #E2E8F0`.
  - `Fetch`: `#0F172A` (`500`), `↓ 0` / `↑ 0`: `#475569` tabular-nums (switch to `#1D4ED8` / `#059669` when > 0!).
- **Utility icon buttons (`>_`, external, `•••`)**:
  - `30px × 30px` hit target, radius `7px`, icon color `#475569`, hover background `#F1F5F9` + icon `#0F172A`.

---

### B. Left Sidebar (Staged & Unstaged File List)
**Current issues**
- **Layout bug (highest priority)**: Paths collide mid-character into `+X -Y` diff stats (`avatar.rs crates/vantage/src/u+10 -9`, `icon.rs crates/vantage/src/ui,+19 -10`, `tokens.rs crates/vantage/src/u+32 -0`).
- **Invisible checkboxes**: White squares on pale gray with nearly nonexistent borders.
- **Washed-out `M` badges**: Soft cream background + light amber text lacks punch.
- **Abrupt bottom clip**: The last row (`settings...`) is sliced off cleanly behind the commit footer with no visual boundary.
- **Redundant path prefix**: Showing `crates/vantage/src/ui/` inline on every row crowds out the filename.

**Exact changes**
- **Sidebar width**: Increase from `~270px` to **`300px`–`320px`** (resizable `260px`–`440px`), background `#F1F5F9`, right border `1px solid #CBD5E1`.
- **Section headers (`STAGED`, `UNSTAGED`)**:
  - Padding `12px 12px 6px`, text `11px` uppercase semibold (`600`), letter-spacing `0.06em`, color `#475569`.
  - Count pill next to label: background `#E2E8F0`, text `#334155`, radius `999px`, padding `1px 6px`, `10.5px` tabular-nums.
  - `Stage all` / `Unstage all` button: sentence case, `11.5px` semibold (`600`), color `#1D4ED8` (**6.12:1**), hover background `#DBEAFE`, radius `5px`, padding `2px 6px`.
- **Staged empty state box (`Nothing staged yet`)**:
  - Margin `0 12px 12px`, padding `14px 12px`, radius `8px`.
  - Background `#F8FAFC`, border **`1px dashed #CBD5E1`**, text `#64748B` (`12.5px` Medium), centered or cleanly left-aligned.
- **File row structure & spacing**:
  - Row height **`32px`** (up from `~28px`), horizontal padding `12px`, gap `8px`, radius `6px` with `4px` outer horizontal margin for crisp hover/selected pills.
  - Use strict flex/grid columns so paths **never** touch stats:
    1. Checkbox (`14px × 14px`, fixed)
    2. Status badge (`18px × 18px`, fixed)
    3. Filename + directory (`flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;`)
    4. **Minimum `10px` gap**
    5. Diff stats (`flex-shrink: 0; text-align: right; font-variant-numeric: tabular-nums;`)
- **Checkboxes**:
  - `14px × 14px`, radius `4px`, background `#FFFFFF`, border **`1.5px solid #7A899E`** (**3.25:1** contrast on `#F1F5F9`!).
  - Checked: background `#2563EB`, border `#2563EB`, crisp white checkmark.
- **Status Badges (`M`, `A`, `D`, `R`)**:
  - `18px × 18px`, radius `4px`, font `10.5px` bold (`700`), `1px` tinted border:
    - **`M` (Modified)**: bg `#FEF3C7`, border `#F59E0B` (45% alpha), text `#92400E` (**6.37:1**)
    - **`A` (Added)**: bg `#DCFCE7`, border `#22C55E` (45% alpha), text `#166534` (**6.49:1**)
    - **`D` (Deleted)**: bg `#FEE2E2`, border `#EF4444` (45% alpha), text `#991B1B` (**6.80:1**)
- **Filename & Path readability**:
  - Filename (`app.rs`): `#0F172A`, `12.5px` Medium (`500`).
  - Directory path: truncate or display only the **tail folder** (e.g. `src/ui/` instead of `crates/vantage/src/ui/`), or group files under collapsible folder headers. Color `#526071` (**5.86:1**), `11.5px` monospace or regular.
- **Diff stats (`+713` / `-365`)**:
  - Monospace `11.5px` Medium (`500`), `tabular-nums`, `6px` gap between `+` and `-` columns.
  - Additions: `#15803D` (**4.58:1** on `#F1F5F9`)
  - Deletions: `#B91C1C` (**5.91:1** on `#F1F5F9`)
  - Zero values (`-0`): dim slightly to `#94A3B8` so non-zero changes stand out.

---

### C. Commit Composer Footer (Bottom Left)
**Current issues**
- Flat gray borderless inputs look dead/disabled rather than clickable text fields.
- The pale blue `Commit` button (`#FFFFFF` on `#9BBCE3`) has only **1.96:1 contrast** — the single biggest contributor to the "faded" look.
- `⌘↩ to commit` sits as plain muted text.

**Exact changes**
- **Container**: background `#F8FAFC`, top border `1px solid #CBD5E1`, padding `12px`, vertical gap `8px`.
- **`Commit summary` & `Optional description` inputs**:
  - Background **`#FFFFFF`**, border **`1px solid #CBD5E1`**, radius **`7px`**, padding `8px 10px` (summary height `34px`, description min-height `58px`).
  - Placeholder `#64748B` (**4.76:1**), typed text `#0F172A`.
  - Hover border `#94A3B8`; Focus border `#2563EB` + `0 0 0 3px rgba(37, 99, 235, 0.14)` ring.
- **Keyboard shortcut hint**:
  - Render `⌘` and `↩` inside subtle keycaps: bg `#FFFFFF`, border `1px solid #CBD5E1`, radius `4px`, padding `1px 4px`, `10.5px` `#475569`, followed by `to commit` in `11.5px` `#64748B`.
- **`Commit` button**:
  - Height `32px`, padding `0 16px`, radius `7px`, font `12.5px` Semibold (`600`).
  - **Disabled state** (no staged files or empty summary): background **`#E2E8F0`**, border `1px solid #CBD5E1`, text **`#64748B`** (**3.86:1** — clearly disabled, zero muddy blue wash).
  - **Enabled state**: background **`#2563EB`**, text **`#FFFFFF`** (**5.17:1**), hover `#1D4ED8` (**6.70:1**), subtle shadow `0 1px 2px rgba(37, 99, 235, 0.28)`.

---

### D. Main Diff Viewport (Empty State)
**Current issues**
- `#F5F5F6` canvas blends directly into the sidebar `#F7F7F8`.
- The icon box and `View history` button look flat and low-definition.

**Exact changes**
- **Canvas background**: Switch to pure **`#FFFFFF`** — this single change immediately adds depth and makes the app feel crisp and airy instead of gray and hazy.
- **Icon tile**: `52px × 52px`, radius `12px`, background `#F1F5F9`, border `1px solid #E2E8F0`, icon color `#475569` (`22px`).
- **Heading (`Select a file to view diff`)**: `16px` Semibold (`600`), color `#0F172A`, margin-top `14px`.
- **Subtitle (`Its patch appears here, line by line.`)**: `13px` Regular, color `#475569` (**7.58:1**), margin-top `4px`.
- **`View history` button**:
  - Height `32px`, padding `0 14px`, radius `7px`, margin-top `16px`.
  - Background `#FFFFFF`, border **`1px solid #CBD5E1`**, text `#0F172A` (`12.5px` Medium `500`), subtle shadow `0 1px 2px rgba(15, 23, 42, 0.05)`.
  - Hover: background `#F8FAFC`, border `#94A3B8`.

---

## 4. Quick-Reference Token Values (for `tokens.rs`)

```rust
// Surfaces
pub const BG_CANVAS: &str        = "#FFFFFF"; // main diff pane
pub const BG_SIDEBAR: &str       = "#F1F5F9"; // left file list
pub const BG_COMPOSER: &str      = "#F8FAFC"; // bottom-left commit panel
pub const BG_TOOLBAR: &str       = "#FFFFFF"; // top header
pub const BG_INPUT: &str         = "#FFFFFF"; // editable inputs
pub const BG_SURFACE_SUBTLE: &str = "#E2E8F0"; // count pills, disabled btns, hover
pub const BG_ROW_SELECTED: &str  = "#DBEAFE"; // active file row

// Borders
pub const BORDER_SUBTLE: &str    = "#E2E8F0"; // internal dividers
pub const BORDER_DEFAULT: &str   = "#CBD5E1"; // pane dividers, cards, buttons, inputs
pub const BORDER_CONTROL: &str   = "#7A899E"; // checkboxes (>= 3:1 on #F1F5F9)
pub const BORDER_FOCUS: &str     = "#2563EB"; // focus ring

// Text
pub const TEXT_PRIMARY: &str     = "#0F172A";
pub const TEXT_SECONDARY: &str   = "#475569";
pub const TEXT_MUTED: &str       = "#526071";
pub const TEXT_PLACEHOLDER: &str = "#64748B";

// Brand & Semantic
pub const ACCENT_PRIMARY: &str   = "#2563EB";
pub const ACCENT_HOVER: &str     = "#1D4ED8";
pub const TAB_ACTIVE_BG: &str    = "#1E293B";
pub const TAB_ACTIVE_BADGE: &str = "#334155";

pub const DIFF_ADD_FG: &str      = "#15803D";
pub const DIFF_ADD_BG: &str      = "#DCFCE7";
pub const DIFF_DEL_FG: &str      = "#B91C1C";
pub const DIFF_DEL_BG: &str      = "#FEE2E2";
pub const STATUS_MOD_FG: &str    = "#92400E";
pub const STATUS_MOD_BG: &str    = "#FEF3C7";
```

---

## 5. Priority Order of Fixes

1. **Swap surface & border tokens** (`#FFFFFF` canvas, `#F1F5F9` sidebar, `#CBD5E1` borders) — eliminates the washed-out feel immediately.
2. **Fix sidebar path truncation & width** (`300px–320px`, `min-width: 0`, ellipsis, `10px` gap before `+X -Y`).
3. **Fix invisible checkboxes** (`1.5px solid #7A899E` border on `#FFFFFF` fill).
4. **Fix commit composer** (bordered `#FFFFFF` inputs + `#E2E8F0` disabled / `#2563EB` enabled `Commit` button).
5. **Group top nav tabs into a single segmented control** with `#1E293B` active state instead of harsh `#000000`.
6. **Upgrade badges & typography** (crisper `M` pill, `tabular-nums` on diff stats, `32px` row height, subtle keycaps).
