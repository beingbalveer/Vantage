# Desktop parity backlog (non-GitHub)

Gaps versus GitHub Desktop that do **not** require GitHub access, tracked from the
feature comparison. GitHub-dependent parity (PRs, issues, checks, accounts,
publishing, Copilot, rulesets, ...) is out of scope here.

Status: `integration/desktop-parity` contains the first merged wave.

## Done (merged into integration/desktop-parity)

- [x] Tags UI - list/create annotated & lightweight, push one/all, delete with origin check
- [x] Diff viewer controls - hide whitespace, context 3/10/whole file, in-diff search, file filter
- [x] Merge conflict resolution - operation banner, conflict dialog, ours/theirs, continue/abort
- [x] History commit actions - checkout commit (detached banner), branch from commit, undo unpushed commit

## Pending

- [ ] Worktree management (create, switch, rename, delete, dirty prompts)
- [ ] Partial line staging and line-level discard
- [ ] Multi-commit range selection with combined diff
- [ ] Cherry-pick commits (single/multiple)
- [ ] Reorder and squash commits
- [ ] Commit extras: co-author UI, Signed-off-by, empty commits, author popover, auto-push
- [ ] Guided rebase of the current branch (with conflict handling and force push)
- [ ] Squash-and-merge branch
- [ ] Branch switch with uncommitted changes (leave / bring / stash)
- [ ] Force push and diverged-remote prompts
- [ ] Submodule updates and submodule diff screen
- [ ] Git LFS support (init prompt, progress)
- [ ] Git hooks: colored output, shell environment settings, bypass prompt
- [ ] Repository aliases, grouping and recent-first ordering
- [ ] Drag multiple folders to add repositories
- [ ] CLI launcher and double-click-to-open-file-in-editor
- [ ] Settings: prompt/accessibility toggles, zoom, date formatting
- [ ] Change primary remote URL in repository settings
- [ ] Recover discarded changes (trash / backup browser)
- [ ] Auto-update check
