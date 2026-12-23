#!/usr/bin/env bash
# Smoke-test scripts/sign-update-manifest.mjs with a throwaway Ed25519 key.
# Never uses or prints a production signing key.

set -euo pipefail

cd "$(dirname "$0")/.."

if ! command -v node >/dev/null 2>&1; then
    echo "test-sign-update-manifest: node is required" >&2
    exit 1
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

node - "$tmp" <<'NODE'
const { generateKeyPairSync } = require("node:crypto");
const { writeFileSync } = require("node:fs");
const path = require("node:path");

const dir = process.argv[2];
const { privateKey, publicKey } = generateKeyPairSync("ed25519");
writeFileSync(
  path.join(dir, "private.pem"),
  privateKey.export({ type: "pkcs8", format: "pem" }),
);
writeFileSync(
  path.join(dir, "public.pem"),
  publicKey.export({ type: "spki", format: "pem" }),
);
NODE

version="1.2.3"
url="https://example.test/Vantage_${version}_universal.app.zip"
sha="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

node scripts/sign-update-manifest.mjs \
    --version "$version" \
    --download-url "$url" \
    --sha256 "$sha" \
    --private-key-file "$tmp/private.pem" \
    --out "$tmp/latest.json"

node - "$tmp" "$version" "$url" "$sha" <<'NODE'
const { createPublicKey, verify } = require("node:crypto");
const { readFileSync } = require("node:fs");
const path = require("node:path");

const [dir, version, url, sha] = process.argv.slice(2);
const manifest = JSON.parse(readFileSync(path.join(dir, "latest.json"), "utf8"));
const expectedKeys = ["version", "pub_date", "download_url", "sha256", "signature"];
const actualKeys = Object.keys(manifest);
if (JSON.stringify(actualKeys) !== JSON.stringify(expectedKeys)) {
  throw new Error(`unexpected manifest keys: ${actualKeys.join(", ")}`);
}
if (manifest.version !== version) throw new Error("version mismatch");
if (manifest.download_url !== url) throw new Error("download_url mismatch");
if (manifest.sha256 !== sha) throw new Error("sha256 mismatch");
if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}/.test(manifest.pub_date)) {
  throw new Error(`pub_date is not RFC3339: ${manifest.pub_date}`);
}
if (Number.isNaN(Date.parse(manifest.pub_date))) {
  throw new Error(`pub_date is invalid: ${manifest.pub_date}`);
}
const publicKey = createPublicKey(readFileSync(path.join(dir, "public.pem"), "utf8"));
const payload = `${version}\n${url}\n${sha}`;
const ok = verify(
  null,
  Buffer.from(payload, "utf8"),
  publicKey,
  Buffer.from(manifest.signature, "base64"),
);
if (!ok) throw new Error("signature did not verify");
NODE

echo "sign-update-manifest smoke test passed"
