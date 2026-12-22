# Vantage documentation

Current documentation:

- [README](../README.md) — what Vantage is, how to build and run it, and the current feature set.
- [CONTRIBUTING](../CONTRIBUTING.md) — development setup, tests and release builds.
- [WORKFLOW](WORKFLOW.md) — branch model, hooks, task lifecycle, promotion and hotfix back-merges.
- [ARCHITECTURE](ARCHITECTURE.md) — workspace layout, data flow and module map.
- [RELEASING](RELEASING.md) — release-please flow, required secrets and the manual fallback.
- [BRANCH_PROTECTION](BRANCH_PROTECTION.md) — repository settings, rulesets and merge methods.
- [RELEASE_CHECKLIST](RELEASE_CHECKLIST.md) — post-release smoke checklist for published builds.
- [PERFORMANCE](PERFORMANCE.md) — benchmark harness, baseline metrics and regression budgets.
- [GPUI upgrade plan](GPUI_UPGRADE_PLAN.md) — P3-09: version options, risks and the GPUI migration plan.
- [ACCESSIBILITY](ACCESSIBILITY.md) — contrast, text sizes, hit targets, labels and
  the current GPUI accessibility limits.
- [crates/vantage/README](../crates/vantage/README.md) — the desktop app crate in detail.

For iterative development, `scripts/dev-watch.sh` rebuilds and relaunches the app whenever
sources change.

## Historical

These documents describe the 2026-11-16 review cycle. The `fix/p0-*` / `fix/p1-*` ticket
branches they reference were merged into `main` and no longer exist, so their branch and
commit pointers are kept only as a record.

- [Review TODO](REVIEW_TODO_2026-11-16.md) — prioritized engineering follow-ups from the
  2026-11-16 project review.
- [Review branch summary](REVIEW_BRANCH_SUMMARY.md) — ticket branches, commits, verification,
  known gaps and the suggested merge order.
- [SAFETY_TEST_MATRIX](SAFETY_TEST_MATRIX.md) — P0/P1 branches, regression tests and coverage gaps.

## Archive

- [Vantage v1](archive/v1/) — the original Tauri + Svelte application's product spec,
  design spec, reviews, ADRs and screenshots. These are retained for history only and
  do not describe the current app.
