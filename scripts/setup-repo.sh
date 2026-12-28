#!/usr/bin/env bash
# Configure GitHub repository settings, branch rulesets, and labels for Vantage's
# release pipeline. Safe to re-run (idempotent).
#
# Usage: scripts/setup-repo.sh [--dry-run] [--help]
set -euo pipefail

DRY_RUN=false

usage() {
  cat <<'EOF'
Usage: scripts/setup-repo.sh [--dry-run] [--help]

Configure GitHub repository settings, rulesets, and labels for the Vantage
release workflow. Requires an authenticated `gh` account with admin access to
the repository.

Options:
  --dry-run   Print the commands and JSON payloads without applying them.
  -h, --help  Show this help message and exit.

What it configures:
  * Repository merge settings (auto-merge, squash + merge commits, no rebase,
    delete branch on merge, allow update branch).
  * GitHub Actions workflow permissions (allow Actions to create/approve PRs,
    preserving the current default GITHUB_TOKEN permission).
  * Rulesets `protect-main` and `protect-staging`: block deletion and
    force-pushes, require PRs, require checks `Check & Test (ubuntu-latest)`,
    `Check & Test (macos-15-intel)`, `Package app (macos-15)`, and `pr-title`.
    Repository admins can bypass.
  * Labels used by release-please and the PR workflow.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run)
      DRY_RUN=true
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

if ! command -v gh >/dev/null 2>&1; then
  echo "error: gh CLI is required but was not found in PATH." >&2
  exit 1
fi

if ! gh auth status >/dev/null 2>&1; then
  echo "error: gh is not authenticated. Run 'gh auth login' first." >&2
  exit 1
fi

if ! REPO="$(gh repo view --json nameWithOwner -q .nameWithOwner 2>/dev/null)" || [[ -z "$REPO" ]]; then
  echo "error: could not detect the GitHub repository. Run this from inside a git repository with a GitHub remote." >&2
  exit 1
fi

have_jq() {
  command -v jq >/dev/null 2>&1
}

if ! have_jq && ! command -v python3 >/dev/null 2>&1; then
  echo "error: either jq or python3 is required for JSON processing." >&2
  exit 1
fi

validate_json() {
  if have_jq; then
    jq empty >/dev/null
  else
    python3 -m json.tool >/dev/null
  fi
}

pretty_json() {
  if have_jq; then
    jq .
  else
    python3 -m json.tool
  fi
}

find_ruleset_id() {
  local name="$1" json
  json="$(gh api "repos/$REPO/rulesets")"
  if have_jq; then
    printf '%s' "$json" | jq -r --arg name "$name" \
      '.[] | select(.name == $name) | .id' | head -n 1
  else
    printf '%s' "$json" | python3 -c '
import json, sys
name = sys.argv[1]
rulesets = json.load(sys.stdin)
print(next((str(r["id"]) for r in rulesets if r.get("name") == name), ""))
' "$name"
  fi
}

current_workflow_permissions() {
  local json perm=""
  if json="$(gh api "repos/$REPO/actions/permissions/workflow" 2>/dev/null)"; then
    if have_jq; then
      perm="$(printf '%s' "$json" | jq -r '.default_workflow_permissions // empty')"
    else
      perm="$(printf '%s' "$json" | python3 -c '
import json, sys
print(json.load(sys.stdin).get("default_workflow_permissions") or "")
')"
    fi
  fi
  case "$perm" in
    read|write) printf '%s' "$perm" ;;
    *) printf 'read' ;;
  esac
}

repo_settings_payload() {
  cat <<'JSON'
{
  "allow_auto_merge": true,
  "allow_squash_merge": true,
  "allow_merge_commit": true,
  "allow_rebase_merge": false,
  "delete_branch_on_merge": true,
  "allow_update_branch": true,
  "squash_merge_commit_title": "PR_TITLE",
  "squash_merge_commit_message": "PR_BODY"
}
JSON
}

workflow_permissions_payload() {
  local default_perm="$1"
  cat <<JSON
{
  "default_workflow_permissions": "${default_perm}",
  "can_approve_pull_request_reviews": true
}
JSON
}

# GitHub rejects the built-in GitHub Actions integration as a ruleset bypass
# actor on user-owned repositories ("Actor GitHub Actions integration must be
# part of the ruleset source or owner organization"). Only the repository admin
# role can bypass; release.yml uses RELEASE_PLEASE_TOKEN (an admin-owned PAT)
# when it pushes the cask commit to protected main.
ruleset_payload() {
  local name="$1" ref="$2"
  cat <<JSON
{
  "name": "${name}",
  "target": "branch",
  "enforcement": "active",
  "bypass_actors": [
    {
      "actor_id": 5,
      "actor_type": "RepositoryRole",
      "bypass_mode": "always"
    }
  ],
  "conditions": {
    "ref_name": {
      "include": [
        "${ref}"
      ],
      "exclude": []
    }
  },
  "rules": [
    {
      "type": "deletion"
    },
    {
      "type": "non_fast_forward"
    },
    {
      "type": "pull_request",
      "parameters": {
        "allowed_merge_methods": [
          "merge",
          "squash"
        ],
        "dismiss_stale_reviews_on_push": true,
        "require_code_owner_review": false,
        "require_last_push_approval": false,
        "required_approving_review_count": 0,
        "required_review_thread_resolution": true
      }
    },
    {
      "type": "required_status_checks",
      "parameters": {
        "do_not_enforce_on_create": false,
        "strict_required_status_checks_policy": false,
        "required_status_checks": [
          {
            "context": "Check & Test (ubuntu-latest)"
          },
          {
            "context": "Check & Test (macos-15-intel)"
          },
          {
            "context": "Package app (macos-15)"
          },
          {
            "context": "pr-title"
          }
        ]
      }
    }
  ]
}
JSON
}

apply_ruleset() {
  local name="$1" ref="$2"
  local payload existing_id method endpoint

  payload="$(ruleset_payload "$name" "$ref")"
  printf '%s\n' "$payload" | validate_json

  existing_id="$(find_ruleset_id "$name")"
  if [[ -n "$existing_id" ]]; then
    method="PUT"
    endpoint="repos/$REPO/rulesets/$existing_id"
  else
    method="POST"
    endpoint="repos/$REPO/rulesets"
  fi

  if $DRY_RUN; then
    echo "[dry-run] $method $endpoint  (ruleset '$name' -> $ref)"
    printf '%s\n' "$payload"
  else
    echo "==> Applying ruleset '$name' ($method $endpoint)..."
    printf '%s\n' "$payload" | gh api -X "$method" "$endpoint" --input - >/dev/null
  fi
}

echo "Repository: $REPO"
if $DRY_RUN; then
  echo "Mode: dry-run (no changes will be made)"
else
  echo "Mode: apply"
fi
echo

# --- 1. Repository settings -------------------------------------------------
SETTINGS_PAYLOAD="$(repo_settings_payload)"
printf '%s\n' "$SETTINGS_PAYLOAD" | validate_json

if $DRY_RUN; then
  echo "[dry-run] PATCH repos/$REPO"
  printf '%s\n' "$SETTINGS_PAYLOAD"
else
  echo "==> Updating repository settings..."
  printf '%s\n' "$SETTINGS_PAYLOAD" | gh api -X PATCH "repos/$REPO" --input - >/dev/null
fi
echo

# --- 2. Actions workflow permissions ---------------------------------------
CURRENT_WORKFLOW_PERM="$(current_workflow_permissions)"
WF_PAYLOAD="$(workflow_permissions_payload "$CURRENT_WORKFLOW_PERM")"
printf '%s\n' "$WF_PAYLOAD" | validate_json

if $DRY_RUN; then
  echo "[dry-run] PUT repos/$REPO/actions/permissions/workflow"
  printf '%s\n' "$WF_PAYLOAD"
else
  echo "==> Updating GitHub Actions workflow permissions..."
  printf '%s\n' "$WF_PAYLOAD" | gh api -X PUT "repos/$REPO/actions/permissions/workflow" --input - >/dev/null
fi
echo

# --- 3. Branch rulesets ------------------------------------------------------
echo "==> Configuring branch rulesets..."
apply_ruleset "protect-main" "refs/heads/main"
echo
apply_ruleset "protect-staging" "refs/heads/staging"
echo

# --- 4. Labels ---------------------------------------------------------------
LABELS=(
  "feat|1D76DB|New feature"
  "fix|D93F0B|Bug fix"
  "docs|0075CA|Documentation"
  "chore|FBCA04|Maintenance tasks"
  "ci|BFD4F2|CI/CD changes"
  "release|5319E7|Release management"
  "app|0052CC|Vantage app changes"
  "engine|006B75|Vantage core engine changes"
  "dependencies|0366D6|Dependency updates"
  "autorelease: pending|E4E669|Release Please release PR pending"
  "autorelease: tagged|0E8A16|Release Please release tagged"
)

echo "==> Configuring labels..."
for entry in "${LABELS[@]}"; do
  IFS='|' read -r label_name color description <<<"$entry"
  if $DRY_RUN; then
    echo "[dry-run] gh label create \"$label_name\" --color \"$color\" --description \"$description\" --force"
  else
    gh label create "$label_name" --color "$color" --description "$description" --force >/dev/null
  fi
done
echo

if $DRY_RUN; then
  echo "Dry run complete. No changes were made."
  exit 0
fi

# --- 5. Verification ---------------------------------------------------------
echo "==> Verification"

echo "-- Repository settings:"
if have_jq; then
  gh api "repos/$REPO" --jq '{allow_auto_merge, allow_squash_merge, allow_merge_commit, allow_rebase_merge, delete_branch_on_merge, allow_update_branch, squash_merge_commit_title, squash_merge_commit_message}'
else
  gh api "repos/$REPO" | python3 -c '
import json, sys
keys = [
    "allow_auto_merge", "allow_squash_merge", "allow_merge_commit",
    "allow_rebase_merge", "delete_branch_on_merge", "allow_update_branch",
    "squash_merge_commit_title", "squash_merge_commit_message",
]
repo = json.load(sys.stdin)
print(json.dumps({k: repo.get(k) for k in keys}, indent=2))
'
fi
echo

echo "-- GitHub Actions workflow permissions:"
gh api "repos/$REPO/actions/permissions/workflow" | pretty_json
echo

echo "-- Rulesets:"
if have_jq; then
  gh api "repos/$REPO/rulesets" --jq '.[] | "  \(.id)\t\(.name)\t\(.enforcement)\t\(.target)"'
else
  gh api "repos/$REPO/rulesets" | python3 -c '
import json, sys
for r in json.load(sys.stdin):
    print("  {}\t{}\t{}\t{}".format(
        r.get("id"), r.get("name"), r.get("enforcement"), r.get("target")))
'
fi

for name in protect-main protect-staging; do
  ruleset_id="$(find_ruleset_id "$name")"
  if [[ -z "$ruleset_id" ]]; then
    echo "warning: ruleset '$name' was not found after apply" >&2
    continue
  fi
  echo "-- Ruleset '$name' (id $ruleset_id):"
  if have_jq; then
    gh api "repos/$REPO/rulesets/$ruleset_id" --jq '{name, enforcement, target, conditions, bypass_actors, rules: [.rules[] | {type, parameters}]}'
  else
    gh api "repos/$REPO/rulesets/$ruleset_id" | python3 -c '
import json, sys
r = json.load(sys.stdin)
out = {
    "name": r.get("name"),
    "enforcement": r.get("enforcement"),
    "target": r.get("target"),
    "conditions": r.get("conditions"),
    "bypass_actors": r.get("bypass_actors"),
    "rules": [{"type": rule.get("type"), "parameters": rule.get("parameters")} for rule in r.get("rules", [])],
}
print(json.dumps(out, indent=2))
'
  fi
done
echo

echo "-- Labels:"
if have_jq; then
  label_count="$(gh label list --limit 200 --json name | jq 'length')"
else
  label_count="$(gh label list --limit 200 --json name | python3 -c 'import json, sys; print(len(json.load(sys.stdin)))')"
fi
echo "  total labels: $label_count"
echo
echo "Done."
