#!/usr/bin/env node
// Sign the Vantage update manifest (latest.json).
//
// Usage:
//   node scripts/sign-update-manifest.mjs \
//     --version <version> \
//     --download-url <url> \
//     --sha256 <hex> \
//     --private-key-file <path> \
//     --out <path>
//
// The manifest payload is `${version}\n${downloadUrl}\n${sha256}` with no
// trailing newline. It is signed with an Ed25519 private key in PEM PKCS#8
// format. The output JSON has the shape:
//
//   {
//     "version": "<version>",
//     "pub_date": "<RFC3339 UTC>",
//     "download_url": "<url>",
//     "sha256": "<lowercase hex>",
//     "signature": "<base64 Ed25519 signature>"
//   }

import { createPrivateKey, sign } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";

function die(message) {
  console.error(`sign-update-manifest: ${message}`);
  process.exit(1);
}

function parseArgs(argv) {
  const values = {};
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    switch (arg) {
      case "--version":
      case "--download-url":
      case "--sha256":
      case "--private-key-file":
      case "--out":
        if (i + 1 >= argv.length) {
          die(`${arg} requires a value`);
        }
        values[arg.slice(2)] = argv[i + 1];
        i += 1;
        break;
      case "-h":
      case "--help":
        console.log(
          "usage: sign-update-manifest.mjs --version <version> " +
            "--download-url <url> --sha256 <hex> " +
            "--private-key-file <path> --out <path>",
        );
        process.exit(0);
        break;
      default:
        die(`unknown argument: ${arg}`);
    }
  }
  return values;
}

const args = parseArgs(process.argv.slice(2));
const required = ["version", "download-url", "sha256", "private-key-file", "out"];
for (const key of required) {
  if (!args[key] || args[key].trim() === "") {
    die(`missing --${key}`);
  }
}

const version = args.version.trim();
const downloadUrl = args["download-url"].trim();
const sha256 = args.sha256.trim().toLowerCase();
if (!/^[0-9a-f]{64}$/.test(sha256)) {
  die("--sha256 must be a 64-character hex digest");
}
if (!/^https?:\/\//.test(downloadUrl) || /[\s]/.test(downloadUrl)) {
  die("--download-url must be an http(s) URL without whitespace");
}
if (/[\s]/.test(version)) {
  die("--version must not contain whitespace or newlines");
}

let privateKey;
try {
  const pem = readFileSync(args["private-key-file"], "utf8");
  privateKey = createPrivateKey({ key: pem, format: "pem", type: "pkcs8" });
} catch (error) {
  die(`could not read the Ed25519 private key: ${error.message}`);
}
if (privateKey.asymmetricKeyType !== "ed25519") {
  die("private key is not Ed25519");
}

const payload = `${version}\n${downloadUrl}\n${sha256}`;
let signature;
try {
  signature = sign(null, Buffer.from(payload, "utf8"), privateKey).toString("base64");
} catch (error) {
  die(`could not sign the manifest payload: ${error.message}`);
}

const manifest = {
  version,
  pub_date: new Date().toISOString(),
  download_url: downloadUrl,
  sha256,
  signature,
};

try {
  mkdirSync(dirname(args.out), { recursive: true });
  writeFileSync(args.out, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
} catch (error) {
  die(`could not write ${args.out}: ${error.message}`);
}
