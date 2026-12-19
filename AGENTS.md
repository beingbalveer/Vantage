# Agent instructions

## Delegation rule

- Every task requested by the user MUST be executed via sub-agents — never do the work directly.
- Before delegating, break the task into independent parts.
- When parts are independent, run them in parallel using multiple sub-agents.
- Only fall back to a single sub-agent when the task cannot be parallelized.

## Response style

- Final responses to the user must be in simple, human-readable form.

## Task workflow

- Start every new task on a branch with `scripts/task-start.sh <type> <slug>`.
- Use Conventional Commits for commit messages and PR titles.
- Run `scripts/ci-local.sh` locally and finish tasks with `scripts/task-finish.sh`.
- Never commit or push directly to `main` or `staging`; use task branches and PRs.
- Follow `docs/WORKFLOW.md` for branch model, hooks, hotfix back-merges, promotion and release flow.
