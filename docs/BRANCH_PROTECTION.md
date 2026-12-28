# Branch Protection & Repository Settings

Vantage uses a ruleset-based branch protection setup applied by
`scripts/setup-repo.sh`. The script is idempotent: it updates existing rulesets
by name (`protect-main`, `protect-staging`), force-updates labels, and PATCHes
repository settings.

## What `scripts/setup-repo.sh` configures

### Repository settings

- Auto-merge enabled (`allow_auto_merge: true`), required for release-please release PRs.
- Squash merges enabled (`allow_squash_merge: true`), using PR title / PR body.
- Merge commits enabled (`allow_merge_commit: true`).
- Rebase merges disabled (`allow_rebase_merge: false`).
- Delete head branch on merge (`delete_branch_on_merge: true`).
- Allow update branch (`allow_update_branch: true`).

### GitHub Actions workflow permissions

`PUT /repos/{owner}/{repo}/actions/permissions/workflow` sets
`can_approve_pull_request_reviews: true` and preserves the current
`default_workflow_permissions` (falling back to `read`). This lets Actions
create/approve PRs when needed (for example a `GITHUB_TOKEN` fallback).

### Rulesets

Two active branch rulesets are created or updated:

| Ruleset | Target | Enforcement |
| --- | --- | --- |
| `protect-main` | `refs/heads/main` | `active` |
| `protect-staging` | `refs/heads/staging` | `active` |

Both enforce:

- `deletion` — block branch deletion.
- `non_fast_forward` — block force pushes.
- `pull_request` — changes must go through a PR:
  - 0 required approvals (solo-maintainer friendly),
  - stale reviews dismissed on push,
  - code owner review off,
  - last push approval off,
  - all review threads must be resolved,
  - allowed merge methods: `merge` and `squash`.
- `required_status_checks` — checks must pass, branch need not be up to date:
  - `Check & Test (ubuntu-latest)`
  - `Check & Test (macos-15-intel)`
  - `Package app (macos-15)`
  - `pr-title`

Required check contexts must match the actual GitHub check run names (job
display names plus matrix suffixes), not workflow job IDs. The first three
come from the CI workflow's test and packaging jobs; `pr-title` comes from the
PR Checks title workflow. If a job name or matrix changes, update the script
and re-apply.

### Bypass actors

Both rulesets grant `always` bypass to:

| Actor | ID | Type | Rationale |
| --- | --- | --- | --- |
| Repository admin role | `5` | `RepositoryRole` | Emergency direct pushes / lockout recovery, and the `RELEASE_PLEASE_TOKEN` PAT used by `release.yml` for the cask commit. |

GitHub rejects the built-in GitHub Actions integration (`15368`) as a ruleset
bypass actor on user-owned repositories (`Actor GitHub Actions integration must
be part of the ruleset source or owner organization`). The `release.yml` cask
sync therefore uses `RELEASE_PLEASE_TOKEN` when configured; its push is
attributed to the admin-owned PAT and bypasses the ruleset through the admin
role. Without the PAT, the workflow falls back to `GITHUB_TOKEN`, which cannot
bypass protected `main`; the cask step is `continue-on-error` and logs a
warning so the release still publishes and the cask can be updated in a
follow-up PR.

Bypass actors bypass all rules in the ruleset, including the PR requirement.
Normal release-please PRs still merge through auto-merge without bypassing.
Feature branches (`release-please--branches--main`, dependabot branches, etc.)
can always be created and pushed; the rules only restrict updates to `main` and
`staging` themselves.

### Labels

Created or updated with `gh label create --force`:

`feat`, `fix`, `docs`, `chore`, `ci`, `release`, `app`, `engine`,
`dependencies`, `autorelease: pending`, `autorelease: tagged`.

The `autorelease:*` labels are managed by release-please.

## Running the script

Prerequisites: authenticated `gh` CLI (`gh auth status`) with admin permission
on the repository, plus `jq` (or `python3` as fallback).

```bash
# Inspect commands and JSON payloads without applying changes
scripts/setup-repo.sh --dry-run

# Apply settings, rulesets, and labels
scripts/setup-repo.sh
```

The script prints the resulting repository settings, workflow permissions,
ruleset details, and label count during verification. Re-running it updates the
existing rulesets in place (PUT) and force-updates labels; it never deletes
rulesets.

## Verifying manually

```bash
REPO="$(gh repo view --json nameWithOwner -q .nameWithOwner)"

# Repository settings
gh api "repos/$REPO" --jq '{allow_auto_merge, allow_squash_merge, allow_merge_commit, allow_rebase_merge, delete_branch_on_merge, allow_update_branch}'

# Workflow permissions
gh api "repos/$REPO/actions/permissions/workflow"

# Rulesets (list, then inspect one by id)
gh api "repos/$REPO/rulesets"
gh api "repos/$REPO/rulesets/$RULESET_ID"

# Labels
gh label list --limit 100
```

## Updating required checks later

Edit the `required_status_checks` contexts in `scripts/setup-repo.sh` and
re-run it. To patch a ruleset directly, fetch it, modify the context list, and
PUT it back with the same full body:

```bash
REPO="$(gh repo view --json nameWithOwner -q .nameWithOwner)"
ID="$(gh api "repos/$REPO/rulesets" --jq '.[] | select(.name == "protect-main") | .id')"

gh api "repos/$REPO/rulesets/$ID" |
  jq '.rules |= map(if .type == "required_status_checks" then
        .parameters.required_status_checks = [
          {"context": "Check & Test (ubuntu-latest)"},
          {"context": "Check & Test (macos-15-intel)"},
          {"context": "Package app (macos-15)"},
          {"context": "pr-title"}
        ] else . end)' |
  gh api -X PUT "repos/$REPO/rulesets/$ID" --input -
```

The same change must be made to `protect-staging`.

## Release token note (`RELEASE_PLEASE_TOKEN`)

release-please should run with a repository secret named
`RELEASE_PLEASE_TOKEN` (a fine-grained PAT owned by a repository admin with
`contents: write`, `pull_requests: write`, and `issues: write`, or a GitHub App
token). PRs and tags created with the default `GITHUB_TOKEN` do not trigger
other workflows (required checks, release workflow on tag push), and the cask
sync push to protected `main` needs the PAT so it authenticates as the admin
bypass role. Auto-merge must be enabled on the repo (the script does this) for
release PRs to merge automatically.

## Merge methods

Repo merge methods: merge commits + squash; rebase disabled; auto-merge and
head-branch deletion enabled.

| Change | Path | Method |
| --- | --- | --- |
| Feature / fix | feature branch → PR → `staging` | Squash merge |
| Promote staging | `staging` → PR → `main` | Merge commit (`scripts/promote.sh`) |
| Release | release-please PR → `main` | Squash auto-merge (`gh pr merge --auto --squash`) |
| Hotfix | hotfix branch → PR → `main` (and back-merge to `staging`) | Squash merge (`scripts/task-finish.sh`) |

## Rollback / disabling protection

Temporarily disable a ruleset without deleting it:

```bash
REPO="$(gh repo view --json nameWithOwner -q .nameWithOwner)"
ID="$(gh api "repos/$REPO/rulesets" --jq '.[] | select(.name == "protect-main") | .id')"

gh api "repos/$REPO/rulesets/$ID" |
  jq '{name, target, enforcement: "disabled", bypass_actors, conditions, rules}' |
  gh api -X PUT "repos/$REPO/rulesets/$ID" --input -
```

Delete a ruleset entirely (repeat for `protect-staging`):

```bash
gh api -X DELETE "repos/$REPO/rulesets/$ID"
```

Revert repository settings:

```bash
gh api -X PATCH "repos/$REPO" \
  -F allow_auto_merge=false \
  -F allow_rebase_merge=true \
  -F delete_branch_on_merge=false \
  -F allow_update_branch=false
```
