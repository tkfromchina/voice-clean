#!/usr/bin/env node
/**
 * Single-Source-of-Truth version sync & assertion script (SPEC.md §0.4).
 * Synchronizes package.json, src-tauri/Cargo.toml, and src-tauri/tauri.conf.json
 * to a target semver (from CLI arg or GITHUB_REF_NAME tag) and asserts strict equality.
 */
import fs from "node:fs";
import path from "node:path";

const root = process.cwd();
const pkgPath = path.join(root, "package.json");
const cargoPath = path.join(root, "src-tauri", "Cargo.toml");
const tauriConfPath = path.join(root, "src-tauri", "tauri.conf.json");

function stripLeadingV(raw) {
  return raw.trim().replace(/^v/i, "");
}

function isValidSemver(v) {
  return /^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$/.test(v);
}

function readVersions() {
  const pkg = JSON.parse(fs.readFileSync(pkgPath, "utf8"));
  const tauriConf = JSON.parse(fs.readFileSync(tauriConfPath, "utf8"));
  const cargoText = fs.readFileSync(cargoPath, "utf8");
  const cargoMatch = cargoText.match(/^version\s*=\s*"([^"]+)"/m);
  if (!cargoMatch) {
    throw new Error("Could not locate package version in src-tauri/Cargo.toml");
  }
  return {
    pkg: pkg.version,
    cargo: cargoMatch[1],
    tauriConf: tauriConf.version,
  };
}

const args = process.argv.slice(2);
const checkOnly = args.includes("--check");
let targetVersion = "";

const vFlagIdx = args.indexOf("--version");
if (vFlagIdx !== -1 && args[vFlagIdx + 1]) {
  targetVersion = stripLeadingV(args[vFlagIdx + 1]);
} else if (process.env.GITHUB_REF_NAME && /^v\d+\./.test(process.env.GITHUB_REF_NAME)) {
  targetVersion = stripLeadingV(process.env.GITHUB_REF_NAME);
}

if (!checkOnly && targetVersion) {
  if (!isValidSemver(targetVersion)) {
    console.error(`Invalid semver target version: "${targetVersion}"`);
    process.exit(1);
  }

  // 1. Update package.json
  const pkg = JSON.parse(fs.readFileSync(pkgPath, "utf8"));
  pkg.version = targetVersion;
  fs.writeFileSync(pkgPath, JSON.stringify(pkg, null, 2) + "\n", "utf8");

  // 2. Update src-tauri/Cargo.toml ([package] version)
  const cargoText = fs.readFileSync(cargoPath, "utf8");
  const updatedCargo = cargoText.replace(
    /^(version\s*=\s*")([^"]+)(")/m,
    `$1${targetVersion}$3`,
  );
  fs.writeFileSync(cargoPath, updatedCargo, "utf8");

  // 3. Update src-tauri/tauri.conf.json
  const tauriConf = JSON.parse(fs.readFileSync(tauriConfPath, "utf8"));
  tauriConf.version = targetVersion;
  fs.writeFileSync(tauriConfPath, JSON.stringify(tauriConf, null, 2) + "\n", "utf8");

  console.log(`Synced all 3 manifests to version ${targetVersion}`);
}

const versions = readVersions();
console.log("Version check:", versions);

if (versions.pkg !== versions.cargo || versions.pkg !== versions.tauriConf) {
  console.error(
    `Version mismatch! package.json=${versions.pkg}, Cargo.toml=${versions.cargo}, tauri.conf.json=${versions.tauriConf}`,
  );
  process.exit(1);
}

if (targetVersion && versions.pkg !== targetVersion) {
  console.error(`Expected version ${targetVersion}, but found ${versions.pkg}`);
  process.exit(1);
}

console.log(`OK: All 3 manifests strictly match version ${versions.pkg}`);
