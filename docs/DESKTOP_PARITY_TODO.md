# Desktop parity backlog (non-GitHub)

Gaps versus GitHub Desktop that do **not** require GitHub access, tracked from the
feature comparison. GitHub-dependent parity (PRs, issues, checks, accounts,
publishing, Copilot, rulesets, ...) is out of scope here.

Status: complete for `integration/desktop-parity`.

## Done

- [x] Tags UI - list/create annotated & lightweight, push one/all, delete with origin check
- [x] Diff viewer controls - hide whitespace, context 3/10/whole file, in-diff search, file filter
- [x] Merge conflict resolution - operation banner, conflict dialog, ours/theirs, continue/abort
- [x] History commit actions - checkout commit (detached banner), branch from commit, undo unpushed commit
- [x] Worktree management - create, switch, delete, dirty-aware removal, prune (no rename)
- [x] Partial line staging and line-level discard from selected diff lines
- [x] Multi-commit range selection with combined diff and file filter
- [x] Cherry-pick commits (single/multiple)
- [x] Reorder and squash commits (context-menu squash up to here, move up/down)
- [x] Commit extras - co-author UI, Signed-off-by, empty commits, author editor, auto-push
- [x] Guided rebase of the current branch with conflict banner and force-with-lease push
- [x] Squash-and-merge branch
- [x] Branch switch with uncommitted changes - leave / bring / stash-and-continue
- [x] Force push and diverged-remote prompts
- [x] Submodule updates and submodule diff screen
- [x] Git LFS support (init prompt, progress, credential manager override)
- [x] Git hooks - colored/ANSI-stripped output, shell environment overlay, bypass prompt, stash prompts
- [x] Repository aliases and recent-first ordering (label/group filters remain; owner grouping skipped)
- [x] Drag multiple folders to add repositories (plus folder picker multi-select)
- [x] CLI launcher (`vantage [PATH ...]`) and double-click-to-open-file-in-editor
- [x] Settings - prompt/accessibility toggles, pane sizing, zoom, relative/absolute dates
- [x] Change primary remote URL in repository settings
- [x] Recover discarded changes - backup refs and trash browser with safe restore
- [x] Auto-update check against GitHub Releases with signed in-app install on macOS
- [x] Split diff view, line-local syntax highlighting and tab width

## Known limitations / skipped

- In-app update install is macOS-only and requires a signed `latest.json`
  release asset plus a non-translocated `.app`; other builds fall back to the
  release page.
- No drag-and-drop or checkbox multi-select for commit reorder; use context-menu
  "Squash commits up to here" and "Move commit up/down". Reordering refuses
  ranges containing merges.
- Syntax highlighting is line-local token based, not full parser/AST highlighting.
- Squash-merge paused state is session-only (not persisted across restarts).
- No worktree rename.
- No number-format setting.
- No recent-contributor picker for co-authors.
- Shell-env loading is synchronous (up to 3s) once per app start.
- Trash restore of history backups requires a clean working tree.
- LFS credential manager override applies to all remotes when enabled.
- Grouped-by-owner repository grouping is GitHub-specific and out of scope.
