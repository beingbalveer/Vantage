# Contributing to Vantage

Thank you for your interest in contributing to Vantage!

## Prerequisites

1. **Rust:** Stable toolchain (`rustc`, `cargo` edition 2021+). [Install Rust](https://rustup.rs/).
2. **Git:** System `git` CLI installed and available on `PATH`.

### Linux Dependencies
GPUI needs the platform graphics, input and font packages. On Debian/Ubuntu:
```bash
sudo apt-get update && sudo apt-get install -y \
  build-essential \
  pkg-config \
  libssl-dev \
  libfontconfig1-dev \
  libfreetype6-dev \
  libwayland-dev \
  libxkbcommon-dev \
  libxkbcommon-x11-dev \
  libx11-xcb-dev \
  libxcb1-dev \
  libxcb-render0-dev \
  libxcb-shape0-dev \
  libxcb-xfixes0-dev \
  libvulkan-dev
```

---

## Running Locally

```bash
# Build the app
cargo build -p vantage

# Build and launch it
cargo run -p vantage
```

The debug binary is written to `target/debug/vantage`.

The workspace has two crates: `crates/vantage-core` (the Git engine) and
`crates/vantage` (the GPUI desktop app).

### macOS folder permissions

macOS ties the Documents/Desktop/Downloads permission to the app's code
signature. A rebuild produces a new signature, so macOS may ask again after
each build. If you keep repositories inside a protected folder and want to stop
the prompts while developing, keep the repositories outside `~/Documents`,
`~/Desktop` and `~/Downloads` (for example `~/Projects`), which needs no
permission at all.

Release builds are only remembered across versions when they are signed with a
stable identity (Developer ID), which is a separate signing/notarization setup.

---

## Branching & Workflow

`main` is production and `staging` is the integration branch. Never commit or push directly to either; start each task on a short-lived branch and land it through a pull request.

```bash
# One-time per clone: install the local Git hooks
scripts/install-hooks.sh

# Start a branch from origin/staging (or origin/main for hotfix/<slug>)
scripts/task-start.sh feat add-repo-drawer

# Make changes, commit using Conventional Commits, then validate
scripts/ci-local.sh

# Push, open a PR and enable auto-merge (squash + delete branch)
scripts/task-finish.sh --title "feat(ui): add repo drawer shortcut"
```

`scripts/task-finish.sh` runs `scripts/ci-local.sh` before pushing and targets `main` for `hotfix/*` branches, otherwise `staging`. To promote `staging` to `main`, run `scripts/promote.sh`. See `docs/WORKFLOW.md` for the full branch model, hooks, bypass variables, hotfix back-merges and promotion flow, and `docs/RELEASING.md` for the release process.

---

## Testing & Quality Checks

Before submitting a pull request, please ensure all checks pass:

```bash
# Run all workspace tests
cargo test --workspace --locked

# Run the strict linter
cargo clippy --workspace --all-targets --locked -- -D warnings

# Check code formatting
cargo fmt --all -- --check
```

A pull request to `main` or `staging` runs exactly these on macOS and Linux,
plus a macOS-only packaging step so a broken bundle fails before a tag.

---

## Building a Release Binary

To build an optimized binary for your operating system:

```bash
cargo build --release -p vantage --locked
```

The compiled binary is written to `target/release/vantage`.

A distributable macOS app is **universal**. Build both slices, then let the
packaging script assemble them (it uses `sips`, `iconutil`, `hdiutil`, `lipo`
and `codesign` from the system):

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release -p vantage --locked --target aarch64-apple-darwin
cargo build --release -p vantage --locked --target x86_64-apple-darwin
./scripts/bundle-macos.sh
```

Everything lands in `dist/`: `Vantage.app`, `Vantage_<version>_universal.dmg`,
`Vantage_<version>_universal.app.zip`, `SHA256SUMS` and a `vantage.rb` cask
pinned to that DMG's checksum.

---

## Releasing

Releases are universal (arm64 + x86_64) signed DMGs, published from a tag by
`.github/workflows/release.yml`.

Releases are automated with release-please from Conventional Commits merged to
`main`; see `docs/RELEASING.md` for the full automated flow, configuration and
release PR process. `RELEASE_PLEASE_TOKEN` is required for CI checks to run on
release PRs and for the release workflow to push the cask-sync commit to
protected `main`. The release workflow signs `latest.json` with
`UPDATE_SIGNING_PRIVATE_KEY`; missing that secret fails the release. The manual
tag process below remains available as a fallback.

### Manual release fallback

1. Bump the version in both `Cargo.toml` and `Cargo.lock`: change
   `[workspace.package] version` in `Cargo.toml`, then refresh the lockfile
   with `cargo update -p vantage --precise X.Y.Z` (and the same for
   `vantage-core`), or run `cargo check` so Cargo records the new version in
   `Cargo.lock`. Both crates inherit the workspace version, and CI builds with
   `--locked`, so a stale lockfile fails the build.
2. Update the README if the install story changed, and commit.
3. Open and merge the `staging` → `main` promotion PR with `scripts/promote.sh`,
   and wait for CI to go green.
4. Tag and push:

   ```bash
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

   The workflow refuses to build when the tag and the workspace version
   disagree, cross-compiles both slices, packages the bundle, verifies
   `codesign`/checksums and uploads the DMG, the zipped bundle, `SHA256SUMS`,
   `vantage.rb` and `latest.json`. When release-please owns the release it is a
   draft; the workflow uploads assets first and then publishes it with
   `gh release edit --draft=false --latest` (or `--prerelease --latest=false`
   for an ad-hoc preview).
5. The workflow then commits `Casks/vantage.rb` back to `main`, so the in-repo
   cask always pins the published DMG.

### Signing and notarization

The workflow requires a Developer ID signature and notarization. If any of the
Apple secrets below is missing, the release fails before building unless the
repository variable `ALLOW_ADHOC_RELEASE=true` is set. That escape hatch is
for previews only: it publishes an ad-hoc signed prerelease with the DMG, zip,
`SHA256SUMS` and `latest.json`, no `vantage.rb` cask asset, and no cask-sync
commit (the in-repo `Casks/vantage.rb` stays on the last notarized release).
Ad-hoc builds are blocked by Gatekeeper on first launch and need
**right-click → Open**. Published builds rely on signing and notarization: the
generated Homebrew cask does not strip the quarantine attribute.

| Secret / variable | Contents |
|---|---|
| `APPLE_SIGNING_IDENTITY` | `Developer ID Application: Name (TEAMID)` |
| `APPLE_CERTIFICATE` | base64 of the exported `.p12` |
| `APPLE_CERTIFICATE_PASSWORD` | password for that `.p12` |
| `APPLE_ID` | Apple ID email used for notarytool |
| `APPLE_TEAM_ID` | Apple developer team id |
| `APPLE_APP_PASSWORD` | app-specific password for notarytool |
| `UPDATE_SIGNING_PRIVATE_KEY` | Ed25519 private key (PEM PKCS#8) used to sign `latest.json`; matches the public key embedded in the app |
| `ALLOW_ADHOC_RELEASE` (variable) | Set to `true` to permit an ad-hoc preview prerelease when Apple secrets are missing |
