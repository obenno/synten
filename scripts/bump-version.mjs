#!/usr/bin/env node
/**
 * Lockstep SemVer version bump & SSOT checker for synten.
 *
 * Updates (or checks):
 *   - Cargo.toml ([package] version)
 *   - Cargo.lock (synten package stanza)
 *   - npm/synten/package.json (version + optionalDependencies)
 *   - npm/platforms/{linux-x64,linux-arm64,darwin-x64,darwin-arm64,win32-x64}/package.json
 *   - website/package.json
 *
 * Usage:
 *   node scripts/bump-version.mjs <version> [--dry-run]
 *   node scripts/bump-version.mjs --check [version]
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  PLATFORM_PACKAGE_NAMES,
  PLATFORM_SLUGS,
  parseSemver,
  readCargoVersion,
  verifyVersionSsot,
} from "./release/release-lib.mjs";

function usage() {
  console.log(`Usage:
  node scripts/bump-version.mjs <version> [--dry-run] [--repo-root <dir>]
  node scripts/bump-version.mjs --check [version] [--repo-root <dir>]

Examples:
  node scripts/bump-version.mjs 0.2.0
  node scripts/bump-version.mjs 0.2.0-rc.1 --dry-run
  node scripts/bump-version.mjs --check`);
}

export function updateCargoTomlVersion(content, newVersion) {
  const lines = content.split("\n");
  let inPkg = false;
  let replaced = false;
  const out = lines.map((line) => {
    const trimmed = line.trim();
    if (trimmed === "[package]") {
      inPkg = true;
      return line;
    }
    if (trimmed.startsWith("[")) {
      inPkg = false;
      return line;
    }
    if (inPkg && !replaced && /^version\s*=\s*"[^"]+"/.test(trimmed)) {
      replaced = true;
      return line.replace(/version\s*=\s*"[^"]+"/, `version = "${newVersion}"`);
    }
    return line;
  });
  if (!replaced) {
    throw new Error("Could not locate [package] version line in Cargo.toml");
  }
  return out.join("\n");
}

export function updateCargoLockVersion(content, newVersion) {
  const re = /(\[\[package\]\]\r?\nname = "synten"\r?\nversion = ")([^"]+)(")/;
  if (!re.test(content)) {
    throw new Error('Could not locate [[package]] name = "synten" stanza in Cargo.lock');
  }
  return content.replace(re, `$1${newVersion}$3`);
}

export function bumpRepoVersion(repoRoot, newVersion, { dryRun = false } = {}) {
  const parsed = parseSemver(newVersion);
  const version = parsed.raw;
  const changed = [];

  // 1. Cargo.toml
  const cargoTomlPath = path.join(repoRoot, "Cargo.toml");
  const cargoBefore = fs.readFileSync(cargoTomlPath, "utf8");
  const cargoAfter = updateCargoTomlVersion(cargoBefore, version);
  if (cargoAfter !== cargoBefore) {
    changed.push("Cargo.toml");
    if (!dryRun) fs.writeFileSync(cargoTomlPath, cargoAfter);
  }

  // 2. Cargo.lock (if present)
  const cargoLockPath = path.join(repoRoot, "Cargo.lock");
  if (fs.existsSync(cargoLockPath)) {
    const lockBefore = fs.readFileSync(cargoLockPath, "utf8");
    const lockAfter = updateCargoLockVersion(lockBefore, version);
    if (lockAfter !== lockBefore) {
      changed.push("Cargo.lock");
      if (!dryRun) fs.writeFileSync(cargoLockPath, lockAfter);
    }
  }

  // 3. npm/synten/package.json
  const mainPkgPath = path.join(repoRoot, "npm", "synten", "package.json");
  const mainBefore = fs.readFileSync(mainPkgPath, "utf8");
  const mainPkg = JSON.parse(mainBefore);
  mainPkg.version = version;
  if (!mainPkg.optionalDependencies) {
    mainPkg.optionalDependencies = {};
  }
  for (const pkgName of PLATFORM_PACKAGE_NAMES) {
    mainPkg.optionalDependencies[pkgName] = version;
  }
  const mainAfter = `${JSON.stringify(mainPkg, null, 2)}\n`;
  if (mainAfter !== mainBefore) {
    changed.push("npm/synten/package.json");
    if (!dryRun) fs.writeFileSync(mainPkgPath, mainAfter);
  }

  // 4. npm/platforms/*/package.json
  for (const slug of PLATFORM_SLUGS) {
    const rel = path.join("npm", "platforms", slug, "package.json");
    const abs = path.join(repoRoot, rel);
    const before = fs.readFileSync(abs, "utf8");
    const pkg = JSON.parse(before);
    pkg.version = version;
    const after = `${JSON.stringify(pkg, null, 2)}\n`;
    if (after !== before) {
      changed.push(rel.replaceAll(path.sep, "/"));
      if (!dryRun) fs.writeFileSync(abs, after);
    }
  }

  // 5. website/package.json (if present)
  const webPkgPath = path.join(repoRoot, "website", "package.json");
  if (fs.existsSync(webPkgPath)) {
    const before = fs.readFileSync(webPkgPath, "utf8");
    const pkg = JSON.parse(before);
    pkg.version = version;
    const after = `${JSON.stringify(pkg, null, 2)}\n`;
    if (after !== before) {
      changed.push("website/package.json");
      if (!dryRun) fs.writeFileSync(webPkgPath, after);
    }
  }

  if (!dryRun) {
    verifyVersionSsot(repoRoot, version);
  }

  return { version, channel: parsed.channel, changed, dryRun };
}

function main() {
  const __dirname = path.dirname(fileURLToPath(import.meta.url));
  let repoRoot = path.resolve(__dirname, "..");
  let checkOnly = false;
  let dryRun = false;
  let versionArg = "";

  const args = process.argv.slice(2);
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === "-h" || arg === "--help") {
      usage();
      process.exit(0);
    } else if (arg === "--check") {
      checkOnly = true;
    } else if (arg === "--dry-run") {
      dryRun = true;
    } else if (arg === "--repo-root") {
      repoRoot = path.resolve(args[++i] ?? "");
    } else if (!arg.startsWith("-") && !versionArg) {
      versionArg = arg;
    } else {
      throw new Error(`Unknown or unexpected argument: ${arg}`);
    }
  }

  if (checkOnly) {
    const expected = versionArg || readCargoVersion(path.join(repoRoot, "Cargo.toml"));
    parseSemver(expected);
    verifyVersionSsot(repoRoot, expected);
    console.log(`Version SSOT OK: ${expected}`);
    return;
  }

  if (!versionArg) {
    usage();
    process.exit(2);
  }

  const res = bumpRepoVersion(repoRoot, versionArg, { dryRun });
  const verb = dryRun ? "Would update" : "Updated";
  console.log(
    `${verb} synten to ${res.version} (channel: ${res.channel}): ${res.changed.length ? res.changed.join(", ") : "already up to date"}`,
  );
  if (!dryRun) {
    const branchHint = res.channel === "stable" ? "main" : "dev";
    console.log(
      `Next: update DEVELOPMENT.md, commit, ensure commit is on ${branchHint}, then tag & push v${res.version}`,
    );
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (err) {
    console.error(`bump-version.mjs: error: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  }
}
