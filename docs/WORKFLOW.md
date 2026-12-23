# Local Task Workflow

Vantage uses two protected long-lived branches and short-lived task branches.

- `main` is production. It receives reviewed PRs from `staging` (promotions), `hotfix/*` branches and release-please.
- `staging` is the integration branch. Normal task PRs target `staging`.
- Short-lived task branches use `<type>/<slug>` (for example `feat/add-repo-drawer`) and start from `origin/staging`.
- `hotfix/<slug>` branches start from `origin/main` and open PRs against `main`.
- `staging` is promoted to `main` ONLY through a PR created with `scripts/promote.sh` (merge commit).
- Automated releases use release-please, whose release PRs also target `main`; see [docs/RELEASING.md](RELEASING.md). Branch protection and required checks are described in [docs/BRANCH_PROTECTION.md](BRANCH_PROTECTION.md).

Never commit or push directly to `main` or `staging`. The local hooks and GitHub branch protection both enforce this.

## One-time setup

From the repository root:

```bash
scripts/install-hooks.sh
```

This sets `core.hooksPath` to `.githooks`, makes the hooks executable, and enables the checks described below. You also need the Rust toolchain, Git, and an authenticated GitHub CLI:

```bash
gh auth login
gh auth status
```

## End-to-end task lifecycle

### 1. Start a branch

```bash
scripts/task-start.sh feat add-repo-drawer
```

- Usage: `scripts/task-start.sh [--allow-dirty] <type> <slug>`
- Types: `feat`, `fix`, `chore`, `docs`, `refactor`, `perf`, `test`, `ci`, `build`, `hotfix`
- The PR title check also accepts `release/<slug>`, `dependabot/...`, `release-please--...`, the legacy `website` branch, and `main`/`staging` as head branches (used by back-merge and promotion PRs).
- The slug must be lowercase kebab-case (`^[a-z0-9]+(-[a-z0-9]+)*$`).
- Base: `origin/main` for `hotfix`, otherwise `origin/staging`.
- Refuses a dirty working tree unless `--allow-dirty` is passed, fetches with `--prune`, and refuses if the local or remote branch already exists.

For example:

```bash
scripts/task-start.sh hotfix crash-on-empty-repo
```

### 2. Make changes and commit

Use Conventional Commits (see below). The `pre-commit` hook checks formatting, and `commit-msg` validates the header.

```bash
git add -A
git commit -m "feat(ui): add repo drawer shortcut"
```

### 3. Run local checks

```bash
scripts/ci-local.sh
```

This runs the same core checks as CI:

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `cargo test --workspace --locked`

Useful flags:

- `--quick`: skip tests (runs formatting and clippy only)
- `--bundle`: after the checks, run `scripts/bundle-macos.sh`
- `--help`: show usage

The script stops at the first failing step, prints a failure summary and exits non-zero.

### 4. Finish the task

```bash
scripts/task-finish.sh --title "feat(ui): add repo drawer shortcut"
```

`scripts/task-finish.sh`:

1. Refuses to run on `main`/`staging`, with a dirty working tree, or without an authenticated `gh` CLI.
2. Uses `--title` if provided, otherwise derives the PR title from the latest commit subject; either way it must match the Conventional Commits header pattern.
3. Fetches `origin` and requires at least one commit ahead of the base (`origin/main` for `hotfix/*`, otherwise `origin/staging`).
4. Runs `scripts/ci-local.sh` and aborts if it fails.
5. Pushes the branch with `git push -u origin HEAD`.
6. Creates the PR against `main` for `hotfix/*`, otherwise `staging`; if a PR for the branch already exists, it is reused. Without `--body`, a default Summary/Test plan body is generated.
7. Enables squash auto-merge with branch deletion (`gh pr merge --auto --squash --delete-branch`) unless `--no-auto-merge` is passed.
8. Prints the PR URL, current state and auto-merge status.

Other flags:

```bash
scripts/task-finish.sh --title "fix(core): handle empty status" --body "Custom PR body"
scripts/task-finish.sh --no-auto-merge
scripts/task-finish.sh --help
```

### 5. Review and merge

Wait for required CI checks and review. Task PRs auto-merge with a squash commit when checks pass. The remote branch is deleted after merge.

### 6. Promote `staging` to `main`

When `staging` is ready for production:

```bash
scripts/promote.sh
```

`scripts/promote.sh` fetches `origin`, fails if `origin/main..origin/staging` has no commits, and creates or reuses a PR from `staging` to `main` titled `chore(release): promote staging to main`. The body lists the included commits. By default it enables merge-commit auto-merge (`gh pr merge --auto --merge`); pass `--no-auto-merge` to leave auto-merge disabled. Use `--help` for usage.

## Hotfix back-merge

A hotfix lands on `main` directly, so `main` can temporarily contain commits that `staging` does not. After the hotfix PR merges, bring it back into `staging` with a PR or cherry-pick:

- Open a PR from `main` to `staging` via GitHub (or `gh pr create --base staging --head main --title "chore: back-merge main into staging"`), or
- Cherry-pick the hotfix commit(s) onto a new branch started from `staging` with `scripts/task-start.sh` and finish it as a normal task PR.

Do not force-push or rewrite `staging`, and do not push directly to either protected branch. Do not use `scripts/promote.sh` for a back-merge; that script promotes `staging` to `main`.

## Commit conventions

Commit headers must match:

```text
^(feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert)(\([a-zA-Z0-9._/-]+\))?!?: .+
```

- Allowed types: `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `revert`.
- Optional scope: letters, digits, `.`, `_`, `/`, `-` inside parentheses.
- Optional `!` before the colon marks a breaking change.
- A colon, a space, and a non-empty summary are required.

Examples:

```text
feat(ui): add repo drawer shortcut
fix(core): handle empty git status
docs: update contributing guide
refactor(theme)!: remove legacy color tokens
chore(release): promote staging to main
```

The `commit-msg` hook also allows headers starting with `Merge `, `Revert "`, `fixup! ` and `squash! ` for Git-generated messages.

## Hooks and bypasses

`scripts/install-hooks.sh` installs:

| Hook | Enforcement | Emergency bypass |
|---|---|---|
| `.githooks/pre-commit` | Refuses commits on `main` or `staging` (including merge commits in progress; use a PR instead) and runs `cargo fmt --all -- --check`, suggesting `cargo fmt --all` on failure. | `ALLOW_PROTECTED_COMMIT=1` for the branch guard only; formatting is still checked. |
| `.githooks/commit-msg` | Validates the Conventional Commits header; prints allowed types and examples on failure. | None (automated `Merge`, `Revert "`, `fixup!`, `squash!` headers are always allowed). |
| `.githooks/pre-push` | Refuses direct pushes to `main` or `staging` on any remote. With `RUN_CI_ON_PUSH=1`, runs `scripts/ci-local.sh` and aborts the push if it fails. | `ALLOW_PROTECTED_PUSH=1` for the branch guard. |

Emergency examples:

```bash
ALLOW_PROTECTED_COMMIT=1 git commit -m "chore: emergency maintenance"
ALLOW_PROTECTED_PUSH=1 git push origin staging
RUN_CI_ON_PUSH=1 git push
```

Bypasses are for exceptional recovery situations only; normal work must go through task branches and PRs. Local hooks are not a substitute for branch protection settings described in [docs/BRANCH_PROTECTION.md](BRANCH_PROTECTION.md).

## What CI enforces

- Pull requests to `main` and `staging` run formatting, strict clippy and locked workspace tests on macOS and Linux (`ubuntu-latest` and `macos-15-intel`). A separate macOS-only job builds the universal app and runs `scripts/bundle-macos.sh` to package the DMG and cask.
- Protected branches reject direct pushes and require pull requests with required checks; see [docs/BRANCH_PROTECTION.md](BRANCH_PROTECTION.md) for the exact rules.
- Task PRs use squash merges; `staging` to `main` promotion PRs use merge commits so branch history is preserved.
- Releases are automated through release-please from Conventional Commits on `main`; tagged releases are built and published by `.github/workflows/release.yml`. See [docs/RELEASING.md](RELEASING.md) for the release flow and manual fallback.
