#!/usr/bin/env node
/**
 * Release helper library & CLI for synten's GitHub Actions release pipeline.
 *
 * Pure functions are exported for unit testing; invoking this file directly
 * dispatches one of the subcommands:
 *   - prepare             Parse ref/channel, verify SSOT, main ancestry, & npm monotonicity
 *   - verify-ssot         Verify Cargo.toml, Cargo.lock, and all npm manifests match
 *   - verify-binaries     Verify ELF/Mach-O/PE headers + Linux readelf / Windows objdump on archive
 *   - verify-crate-clean  Verify `cargo package --list` contains zero GPL/LAST/bundle files
 *   - publish-npm         Publish platform packages first, poll visibility, then publish launcher
 */

import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const PLATFORM_SLUGS = Object.freeze([
  "linux-x64",
  "linux-arm64",
  "darwin-x64",
  "darwin-arm64",
  "win32-x64",
]);

export const NPM_LAUNCHER_PACKAGE = "@axonflux/synten";

export const PLATFORM_PACKAGE_NAMES = Object.freeze(
  PLATFORM_SLUGS.map((slug) => `@axonflux/synten-${slug}`),
);

export const ALL_NPM_PACKAGES = Object.freeze([
  ...PLATFORM_PACKAGE_NAMES,
  NPM_LAUNCHER_PACKAGE,
]);

/**
 * Compute the exact tarball filename emitted by `npm pack` for a package name & version.
 * For scoped packages (`@scope/pkg`), npm strips `@` and replaces `/` with `-`.
 */
export function npmTarballFilename(packageName, version) {
  const stem = packageName.replace(/^@/, "").replace("/", "-");
  return `${stem}-${version}.tgz`;
}

const SEMVER_RE =
  /^([0-9]+)\.([0-9]+)\.([0-9]+)(?:-(rc|beta|alpha)\.([0-9A-Za-z.-]+))?$/;
const TAG_REF_RE =
  /^refs\/tags\/v([0-9]+\.[0-9]+\.[0-9]+(?:-(rc|beta|alpha)\.[0-9A-Za-z.-]+)?)$/;

const TARGET_BINARY_SPECS = Object.freeze({
  "x86_64-unknown-linux-gnu": { format: "elf", machine: 62, label: "ELF x86_64" },
  "aarch64-unknown-linux-gnu": { format: "elf", machine: 183, label: "ELF aarch64" },
  "x86_64-apple-darwin": { format: "macho", cputype: 0x01000007, label: "Mach-O x86_64" },
  "aarch64-apple-darwin": { format: "macho", cputype: 0x0100000c, label: "Mach-O arm64" },
  "x86_64-pc-windows-msvc": { format: "pe", machine: 0x8664, label: "PE32+ x86_64" },
});

const ALLOWED_WINDOWS_SYSTEM_DLLS = new Set([
  "advapi32.dll",
  // Exact API-set contracts from MinGW-w64's libwindowsapp.a and libucrt.a.
  "api-ms-win-core-path-l1-1-0.dll",
  "api-ms-win-core-synch-l1-2-0.dll",
  "api-ms-win-crt-conio-l1-1-0.dll",
  "api-ms-win-crt-convert-l1-1-0.dll",
  "api-ms-win-crt-environment-l1-1-0.dll",
  "api-ms-win-crt-filesystem-l1-1-0.dll",
  "api-ms-win-crt-heap-l1-1-0.dll",
  "api-ms-win-crt-locale-l1-1-0.dll",
  "api-ms-win-crt-math-l1-1-0.dll",
  "api-ms-win-crt-multibyte-l1-1-0.dll",
  "api-ms-win-crt-private-l1-1-0.dll",
  "api-ms-win-crt-process-l1-1-0.dll",
  "api-ms-win-crt-runtime-l1-1-0.dll",
  "api-ms-win-crt-stdio-l1-1-0.dll",
  "api-ms-win-crt-string-l1-1-0.dll",
  "api-ms-win-crt-time-l1-1-0.dll",
  "api-ms-win-crt-utility-l1-1-0.dll",
  "bcrypt.dll",
  "bcryptprimitives.dll",
  "crypt32.dll",
  "dbghelp.dll",
  "kernel32.dll",
  "ntdll.dll",
  "ole32.dll",
  "powrprof.dll",
  "psapi.dll",
  "rpcrt4.dll",
  "secur32.dll",
  "shell32.dll",
  "shlwapi.dll",
  "ucrtbase.dll",
  "user32.dll",
  "userenv.dll",
  "version.dll",
  "winmm.dll",
  "ws2_32.dll",
]);

const FORBIDDEN_CRATE_PATTERNS = [
  /(^|\/)COPYING\.GPL/i,
  /(^|\/)lastdb(\.exe)?$/i,
  /(^|\/)lastal(\.exe)?$/i,
  /(^|\/)last-\d+-source\.tar\.gz/i,
  /^npm\//,
  /^website\//,
  /^scripts\//,
  /^\.github\//,
  /^docs\/benchmarks\//,
  /^docs\/dev-log\//,
];

/**
 * Parse a strict release SemVer string (stable or rc/beta/alpha prerelease).
 */
export function parseSemver(version) {
  if (typeof version !== "string") {
    throw new Error(`Invalid release version: ${String(version)}`);
  }
  const match = SEMVER_RE.exec(version);
  if (!match) {
    throw new Error(
      `Invalid release version "${version}" (expected X.Y.Z or X.Y.Z-(rc|beta|alpha).N)`,
    );
  }
  const major = Number(match[1]);
  const minor = Number(match[2]);
  const patch = Number(match[3]);
  const preChannel = match[4] ?? null;
  const preTail = match[5] ?? null;

  // Reject leading zeroes in numeric core components (SemVer 2.0.0 §2)
  for (const raw of [match[1], match[2], match[3]]) {
    if (raw.length > 1 && raw.startsWith("0")) {
      throw new Error(`Invalid SemVer numeric component with leading zero in "${version}"`);
    }
  }

  let prerelease = [];
  if (preChannel !== null) {
    const tailParts = preTail.split(".");
    if (tailParts.some((p) => p.length === 0)) {
      throw new Error(`Invalid empty prerelease identifier in "${version}"`);
    }
    for (const part of tailParts) {
      if (/^[0-9]+$/.test(part) && part.length > 1 && part.startsWith("0")) {
        throw new Error(`Invalid numeric prerelease identifier with leading zero in "${version}"`);
      }
    }
    prerelease = [preChannel, ...tailParts];
  }

  return {
    raw: version,
    major,
    minor,
    patch,
    channel: preChannel ?? "stable",
    isPrerelease: preChannel !== null,
    prerelease,
  };
}

/**
 * Compare two SemVer 2.0.0 strings (returns -1, 0, or 1).
 */
export function compareSemver(a, b) {
  const pa = parseLooseSemver(a);
  const pb = parseLooseSemver(b);

  if (pa.major !== pb.major) return pa.major < pb.major ? -1 : 1;
  if (pa.minor !== pb.minor) return pa.minor < pb.minor ? -1 : 1;
  if (pa.patch !== pb.patch) return pa.patch < pb.patch ? -1 : 1;

  const aPre = pa.prerelease;
  const bPre = pb.prerelease;
  if (aPre.length === 0 && bPre.length === 0) return 0;
  if (aPre.length === 0) return 1;
  if (bPre.length === 0) return -1;

  const len = Math.max(aPre.length, bPre.length);
  for (let i = 0; i < len; i++) {
    if (i >= aPre.length) return -1;
    if (i >= bPre.length) return 1;
    const ai = aPre[i];
    const bi = bPre[i];
    if (ai === bi) continue;
    const aNum = /^[0-9]+$/.test(ai);
    const bNum = /^[0-9]+$/.test(bi);
    if (aNum && bNum) {
      const diff = Number(ai) - Number(bi);
      if (diff !== 0) return diff < 0 ? -1 : 1;
    } else if (aNum && !bNum) {
      return -1;
    } else if (!aNum && bNum) {
      return 1;
    } else {
      return ai < bi ? -1 : 1;
    }
  }
  return 0;
}

function parseLooseSemver(version) {
  const m = /^([0-9]+)\.([0-9]+)\.([0-9]+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/.exec(
    version,
  );
  if (!m) {
    throw new Error(`Invalid SemVer string: "${version}"`);
  }
  return {
    major: Number(m[1]),
    minor: Number(m[2]),
    patch: Number(m[3]),
    prerelease: m[4] ? m[4].split(".") : [],
  };
}

/**
 * Derive release metadata, channel routing, and publish permissions strictly
 * and case-sensitively from GitHub Actions context.
 */
export function parseReleaseRef({
  ref,
  eventName,
  inputVersion = "",
  inputDryRun = true,
  inputSkipNpm = false,
  repoVersion = "",
}) {
  if (typeof ref !== "string" || ref.length === 0) {
    throw new Error("GITHUB_REF is required");
  }

  const isTagRef = ref.startsWith("refs/tags/");
  let dryRun = Boolean(inputDryRun);
  if (eventName === "push") {
    dryRun = false;
  }

  if (!isTagRef && !dryRun) {
    throw new Error(
      `Refusing non-dry-run release from non-tag ref "${ref}". Push a vX.Y.Z tag or set dry_run=true.`,
    );
  }

  let version;
  let tag;

  if (isTagRef) {
    // Strictly case-sensitive: refs/tags/V1.0.0 MUST fail.
    const match = TAG_REF_RE.exec(ref);
    if (!match) {
      throw new Error(
        `Invalid release tag ref "${ref}" (expected lowercase refs/tags/vX.Y.Z or refs/tags/vX.Y.Z-(rc|beta|alpha).N)`,
      );
    }
    version = match[1];
    tag = `v${version}`;
    if (inputVersion && inputVersion !== version) {
      throw new Error(
        `Input version "${inputVersion}" conflicts with tag "${tag}"`,
      );
    }
  } else {
    version = (inputVersion || repoVersion || "").trim();
    if (!version) {
      throw new Error("Unable to determine release version from input or Cargo.toml");
    }
    tag = `v${version}`;
  }

  const parsed = parseSemver(version);
  const channel = parsed.channel;
  const isPrerelease = parsed.isPrerelease;
  const makeLatest = !isPrerelease;
  const npmTag =
    channel === "stable" ? "latest" : channel === "rc" ? "next" : channel;
  const shouldPublish = isTagRef && !dryRun;
  const shouldPublishNpm = shouldPublish && !inputSkipNpm;

  return {
    version: parsed.raw,
    tag,
    channel,
    isPrerelease,
    makeLatest,
    npmTag,
    isTagRef,
    dryRun,
    shouldPublish,
    shouldPublishNpm,
    enforceSsot: isTagRef || !inputVersion,
  };
}

/**
 * Read `[package] version` from Cargo.toml.
 */
export function readCargoVersion(cargoTomlPath) {
  const text = fs.readFileSync(cargoTomlPath, "utf8");
  let inPkg = false;
  for (const line of text.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (trimmed === "[package]") {
      inPkg = true;
      continue;
    }
    if (trimmed.startsWith("[")) {
      inPkg = false;
      continue;
    }
    if (inPkg) {
      const m = /^version\s*=\s*"([^"]+)"/.exec(trimmed);
      if (m) {
        return m[1];
      }
    }
  }
  throw new Error(`Could not find [package] version in ${cargoTomlPath}`);
}

/**
 * Read root `synten` package version from Cargo.lock.
 */
export function readCargoLockVersion(cargoLockPath) {
  const text = fs.readFileSync(cargoLockPath, "utf8");
  const blocks = text.split(/\r?\n\[\[package\]\]\r?\n/);
  for (const block of blocks) {
    if (/^name\s*=\s*"synten"\s*$/m.test(block)) {
      const m = /^version\s*=\s*"([^"]+)"\s*$/m.exec(block);
      if (m) return m[1];
    }
  }
  throw new Error(`Could not find synten package version in ${cargoLockPath}`);
}

/**
 * Verify every tracked manifest and lockfile matches `expectedVersion`.
 */
export function verifyVersionSsot(repoRoot, expectedVersion) {
  const mismatches = [];

  const cargoPath = path.join(repoRoot, "Cargo.toml");
  const cargoVer = readCargoVersion(cargoPath);
  if (cargoVer !== expectedVersion) {
    mismatches.push(`Cargo.toml: expected ${expectedVersion}, got ${cargoVer}`);
  }

  const cargoLockPath = path.join(repoRoot, "Cargo.lock");
  if (fs.existsSync(cargoLockPath)) {
    const lockVer = readCargoLockVersion(cargoLockPath);
    if (lockVer !== expectedVersion) {
      mismatches.push(`Cargo.lock: expected ${expectedVersion}, got ${lockVer}`);
    }
  }

  const mainPkgPath = path.join(repoRoot, "npm", "synten", "package.json");
  const mainPkg = JSON.parse(fs.readFileSync(mainPkgPath, "utf8"));
  if (mainPkg.version !== expectedVersion) {
    mismatches.push(
      `npm/synten/package.json version: expected ${expectedVersion}, got ${mainPkg.version}`,
    );
  }

  const optDeps = mainPkg.optionalDependencies ?? {};
  for (const pkgName of PLATFORM_PACKAGE_NAMES) {
    if (optDeps[pkgName] !== expectedVersion) {
      mismatches.push(
        `npm/synten/package.json optionalDependencies.${pkgName}: expected ${expectedVersion}, got ${String(optDeps[pkgName])}`,
      );
    }
  }

  for (const slug of PLATFORM_SLUGS) {
    const platPkgPath = path.join(repoRoot, "npm", "platforms", slug, "package.json");
    const platPkg = JSON.parse(fs.readFileSync(platPkgPath, "utf8"));
    if (platPkg.version !== expectedVersion) {
      mismatches.push(
        `npm/platforms/${slug}/package.json: expected ${expectedVersion}, got ${platPkg.version}`,
      );
    }
  }

  const websitePkgPath = path.join(repoRoot, "website", "package.json");
  if (fs.existsSync(websitePkgPath)) {
    const webPkg = JSON.parse(fs.readFileSync(websitePkgPath, "utf8"));
    if (webPkg.version !== expectedVersion) {
      mismatches.push(
        `website/package.json: expected ${expectedVersion}, got ${webPkg.version}`,
      );
    }
  }

  if (mismatches.length > 0) {
    throw new Error(
      `Version SSOT mismatch (expected ${expectedVersion}):\n  - ${mismatches.join("\n  - ")}`,
    );
  }

  return { ok: true, version: expectedVersion };
}

/**
 * Check npm version monotonicity against already-published versions.
 */
export function checkNpmMonotonicity({
  packageName,
  version,
  channel,
  publishedVersions,
}) {
  if (!Array.isArray(publishedVersions) || publishedVersions.length === 0) {
    return { ok: true, alreadyPublished: false };
  }

  if (publishedVersions.includes(version)) {
    throw new Error(
      `npm package "${packageName}@${version}" is already published on the registry`,
    );
  }

  if (channel === "stable") {
    const stableVersions = publishedVersions.filter((v) => {
      try {
        return parseLooseSemver(v).prerelease.length === 0;
      } catch {
        return false;
      }
    });
    for (const existing of stableVersions) {
      if (compareSemver(version, existing) <= 0) {
        throw new Error(
          `Stable release "${packageName}@${version}" must be strictly newer than published stable "${existing}"`,
        );
      }
    }
  }

  return { ok: true, alreadyPublished: false };
}

/**
 * A bare npm view implicitly selects latest, which prerelease-only packages lack.
 * Query an exact version, or all stable versions for the monotonicity check.
 */
export function fetchPublishedNpmVersions(packageName, selector = ">=0.0.0") {
  const spec = `${packageName}@${selector}`;
  const res = spawnSync(
    "npm",
    ["view", spec, "version", "--json", "--prefer-online"],
    { encoding: "utf8" },
  );
  if (res.status !== 0) {
    const combined = `${res.stdout}\n${res.stderr}`;
    if (/\bE404\b|404 Not Found|is not in this registry/i.test(combined)) {
      return [];
    }
    throw new Error(
      `Failed to query npm versions for "${spec}" (exit ${res.status}): ${combined.trim()}`,
    );
  }
  const raw = res.stdout.trim();
  if (!raw) return [];
  const parsed = JSON.parse(raw);
  if (Array.isArray(parsed) && parsed.every((v) => typeof v === "string")) return parsed;
  if (typeof parsed === "string") return [parsed];
  throw new Error(`Unexpected npm view version JSON for "${spec}": ${raw}`);
}

/**
 * Verify ELF, Mach-O, or PE32+ executable magic, 64-bit class, endianness, and CPU arch.
 */
export function verifyBinaryHeaderBuffer(buf, targetTriple, label = "binary") {
  const spec = TARGET_BINARY_SPECS[targetTriple];
  if (!spec) {
    throw new Error(`Unsupported target triple for binary verification: "${targetTriple}"`);
  }

  if (spec.format === "elf") {
    if (buf.length < 20) {
      throw new Error(`${label}: truncated ELF header (${buf.length} bytes)`);
    }
    if (buf[0] !== 0x7f || buf[1] !== 0x45 || buf[2] !== 0x4c || buf[3] !== 0x46) {
      throw new Error(`${label}: expected ELF magic (\\x7fELF) for ${targetTriple}`);
    }
    if (buf[4] !== 2) {
      throw new Error(`${label}: expected 64-bit ELF class (2), got ${buf[4]}`);
    }
    if (buf[5] !== 1) {
      throw new Error(`${label}: expected little-endian ELF data (1), got ${buf[5]}`);
    }
    const machine = buf.readUInt16LE(18);
    if (machine !== spec.machine) {
      throw new Error(
        `${label}: ELF e_machine mismatch for ${targetTriple} (expected ${spec.machine} [${spec.label}], got ${machine})`,
      );
    }
    return { format: "elf", machine };
  }

  if (spec.format === "macho") {
    if (buf.length < 16) {
      throw new Error(`${label}: truncated Mach-O header (${buf.length} bytes)`);
    }
    const magic = buf.readUInt32LE(0);
    if (magic !== 0xfeedfacf) {
      throw new Error(
        `${label}: expected 64-bit little-endian Mach-O magic 0xfeedfacf for ${targetTriple}, got 0x${magic.toString(16)}`,
      );
    }
    const cputype = buf.readUInt32LE(4);
    if (cputype !== spec.cputype) {
      throw new Error(
        `${label}: Mach-O cputype mismatch for ${targetTriple} (expected 0x${spec.cputype.toString(16)} [${spec.label}], got 0x${cputype.toString(16)})`,
      );
    }
    const filetype = buf.readUInt32LE(12);
    if (filetype !== 2) {
      throw new Error(
        `${label}: expected Mach-O MH_EXECUTE (2), got filetype ${filetype}`,
      );
    }
    return { format: "macho", cputype, filetype };
  }

  if (spec.format === "pe") {
    if (buf.length < 64) {
      throw new Error(`${label}: truncated PE DOS header (${buf.length} bytes)`);
    }
    if (buf[0] !== 0x4d || buf[1] !== 0x5a) {
      throw new Error(`${label}: expected PE DOS magic (MZ) for ${targetTriple}`);
    }
    const peOffset = buf.readUInt32LE(0x3c);
    if (peOffset + 26 > buf.length) {
      throw new Error(
        `${label}: truncated PE header at offset 0x${peOffset.toString(16)} (${buf.length} bytes available)`,
      );
    }
    if (
      buf[peOffset] !== 0x50 ||
      buf[peOffset + 1] !== 0x45 ||
      buf[peOffset + 2] !== 0x00 ||
      buf[peOffset + 3] !== 0x00
    ) {
      throw new Error(`${label}: expected PE\\0\\0 signature at offset 0x${peOffset.toString(16)}`);
    }
    const machine = buf.readUInt16LE(peOffset + 4);
    if (machine !== spec.machine) {
      throw new Error(
        `${label}: PE COFF machine mismatch for ${targetTriple} (expected 0x${spec.machine.toString(16)} [${spec.label}], got 0x${machine.toString(16)})`,
      );
    }
    const sizeOfOptionalHeader = buf.readUInt16LE(peOffset + 20);
    if (sizeOfOptionalHeader < 2) {
      throw new Error(
        `${label}: PE SizeOfOptionalHeader (${sizeOfOptionalHeader}) too small to contain PE32+ magic`,
      );
    }
    const characteristics = buf.readUInt16LE(peOffset + 22);
    if ((characteristics & 0x0002) === 0 || (characteristics & 0x2000) !== 0) {
      throw new Error(
        `${label}: expected executable PE image (not DLL), got characteristics 0x${characteristics.toString(16)}`,
      );
    }
    const optionalMagic = buf.readUInt16LE(peOffset + 24);
    if (optionalMagic !== 0x020b) {
      throw new Error(
        `${label}: expected PE32+ optional header magic 0x020b, got 0x${optionalMagic.toString(16)}`,
      );
    }
    return { format: "pe", machine, optionalMagic, characteristics };
  }

  throw new Error(`Unhandled binary format: ${spec.format}`);
}

export function verifyBinaryHeaderFile(filePath, targetTriple) {
  const fd = fs.openSync(filePath, "r");
  try {
    const buf = Buffer.alloc(4096);
    const bytesRead = fs.readSync(fd, buf, 0, buf.length, 0);
    return verifyBinaryHeaderBuffer(
      buf.subarray(0, bytesRead),
      targetTriple,
      path.basename(filePath),
    );
  } finally {
    fs.closeSync(fd);
  }
}

/**
 * Audit `objdump -p <exe>` DLL import table on Windows PE binaries:
 *  - Fail-closed: requires at least one imported DLL
 *  - Allows only built-in Windows 10/11 OS & UCRT DLLs (rejects MinGW, zlib,
 *    Cygwin, MSYS, and dynamic VCRUNTIME/MSVCP redistributable DLLs)
 */
export function verifyWindowsPeImports(objdumpOutput, label = "binary") {
  if (typeof objdumpOutput !== "string" || objdumpOutput.trim().length === 0) {
    throw new Error(`${label}: empty objdump output`);
  }

  // Inspect the whole record, including spaces in names. Never consume a
  // newline as whitespace after an empty DLL Name field.
  const imports = new Set();
  for (const [line] of objdumpOutput.matchAll(/^[ \t]*DLL[ \t]+Name\b[^\n]*/gim)) {
    const record = /^[ \t]*DLL Name:[ \t](\S.*)\r?$/i.exec(line);
    if (!record) {
      throw new Error(`${label}: malformed DLL Name record in objdump output: ${line}`);
    }
    imports.add(record[1]);
  }
  const dlls = [...imports];
  if (dlls.length === 0) {
    throw new Error(
      `${label}: no DLL Name imports found in objdump output (fail-closed PE import check)`,
    );
  }

  const forbidden = dlls.filter((dll) => !ALLOWED_WINDOWS_SYSTEM_DLLS.has(dll.toLowerCase()));

  if (forbidden.length > 0) {
    throw new Error(
      `${label}: forbidden non-system Windows DLL import(s) detected: ${forbidden.join(", ")}`,
    );
  }

  return { ok: true, dlls };
}

function compareDotVersions(a, b) {
  const pa = a.split(".").map(Number);
  const pb = b.split(".").map(Number);
  const len = Math.max(pa.length, pb.length);
  for (let i = 0; i < len; i++) {
    const ai = pa[i] ?? 0;
    const bi = pb[i] ?? 0;
    if (ai !== bi) return ai < bi ? -1 : 1;
  }
  return 0;
}

/**
 * Audit `LC_ALL=C readelf --version-info --wide --dynamic <bin>` output:
 *  - Rejects any (RPATH) or (RUNPATH)
 *  - Rejects GLIBC_PRIVATE
 *  - Requires at least one GLIBC_* version need (fail-closed)
 *  - Enforces every GLIBC_X.Y[.Z] <= maxGlibc
 */
export function verifyLinuxElfPortability(readelfOutput, maxGlibc = "2.35", label = "binary") {
  if (typeof readelfOutput !== "string" || readelfOutput.trim().length === 0) {
    throw new Error(`${label}: empty readelf output`);
  }

  for (const line of readelfOutput.split(/\r?\n/)) {
    if (/\((RPATH|RUNPATH)\)/.test(line)) {
      throw new Error(`${label}: forbidden dynamic RPATH/RUNPATH detected: ${line.trim()}`);
    }
  }

  if (/\bGLIBC_PRIVATE\b/.test(readelfOutput)) {
    throw new Error(`${label}: forbidden GLIBC_PRIVATE symbol dependency detected`);
  }

  const glibcMatches = [...readelfOutput.matchAll(/\bGLIBC_([0-9]+(?:\.[0-9]+){1,2})\b/g)];
  if (glibcMatches.length === 0) {
    throw new Error(
      `${label}: no GLIBC_* version symbols found in readelf output (fail-closed glibc check)`,
    );
  }

  const versions = [...new Set(glibcMatches.map((m) => m[1]))].sort(compareDotVersions);
  const violations = versions.filter((v) => compareDotVersions(v, maxGlibc) > 0);
  if (violations.length > 0) {
    throw new Error(
      `${label}: requires GLIBC ${violations.join(", ")} exceeding max floor ${maxGlibc}`,
    );
  }

  return { ok: true, maxFound: versions[versions.length - 1], versions };
}

/**
 * Verify `cargo package --list` contains zero GPL/LAST/npm/script artifacts.
 */
export function verifyCrateFileList(fileListText) {
  const files = fileListText
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);

  if (files.length === 0) {
    throw new Error("cargo package --list returned no files");
  }

  const forbidden = [];
  for (const file of files) {
    if (FORBIDDEN_CRATE_PATTERNS.some((re) => re.test(file))) {
      forbidden.push(file);
    }
  }

  if (forbidden.length > 0) {
    throw new Error(
      `Cargo crate package contains forbidden/non-crate files:\n  - ${forbidden.join("\n  - ")}`,
    );
  }

  return { ok: true, count: files.length };
}

function writeGitHubOutputs(outputs) {
  const outPath = process.env.GITHUB_OUTPUT;
  if (!outPath) return;
  const lines = Object.entries(outputs).map(([k, v]) => `${k}=${String(v)}`);
  fs.appendFileSync(outPath, `${lines.join("\n")}\n`);
}

function sha256FileHex(filePath) {
  const hash = crypto.createHash("sha256");
  hash.update(fs.readFileSync(filePath));
  return hash.digest("hex");
}

function sleepMs(ms) {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

function waitForNpmPackageVersion(packageName, version, { maxAttempts = 24, intervalMs = 5000 } = {}) {
  for (let attempt = 1; attempt <= maxAttempts; attempt++) {
    const versions = fetchPublishedNpmVersions(packageName, version);
    if (versions.includes(version)) {
      console.log(`Confirmed ${packageName}@${version} is visible on npm (attempt ${attempt}/${maxAttempts})`);
      return;
    }
    if (attempt < maxAttempts) {
      console.log(
        `Waiting for ${packageName}@${version} CDN propagation (attempt ${attempt}/${maxAttempts})...`,
      );
      sleepMs(intervalMs);
    }
  }
  throw new Error(
    `Timed out waiting for ${packageName}@${version} to appear on npm registry`,
  );
}

function verifyNpmDistTags(packageName, expectedTag, expectedVersion, channel) {
  const res = spawnSync(
    "npm",
    ["view", `${packageName}@${expectedVersion}`, "dist-tags", "--json", "--prefer-online"],
    { encoding: "utf8" },
  );
  if (res.status !== 0) {
    throw new Error(
      `Failed to read dist-tags for ${packageName}: ${res.stderr.trim()}`,
    );
  }
  const tags = JSON.parse(res.stdout.trim());
  if (tags[expectedTag] !== expectedVersion) {
    throw new Error(
      `Expected ${packageName} dist-tag "${expectedTag}" to be ${expectedVersion}, got ${String(tags[expectedTag])}`,
    );
  }
  if (channel !== "stable" && tags.latest === expectedVersion) {
    throw new Error(
      `Prerelease ${packageName}@${expectedVersion} unexpectedly overwrote "latest" dist-tag!`,
    );
  }
  console.log(`Verified ${packageName} dist-tags:`, JSON.stringify(tags));
}

function runPrepare(repoRoot) {
  const cargoVer = readCargoVersion(path.join(repoRoot, "Cargo.toml"));
  const meta = parseReleaseRef({
    ref: process.env.GITHUB_REF ?? "",
    eventName: process.env.GITHUB_EVENT_NAME ?? "workflow_dispatch",
    inputVersion: process.env.INPUT_VERSION ?? "",
    inputDryRun: (process.env.INPUT_DRY_RUN ?? "true") !== "false",
    inputSkipNpm: (process.env.INPUT_SKIP_NPM ?? "false") === "true",
    repoVersion: cargoVer,
  });

  if (meta.enforceSsot) {
    verifyVersionSsot(repoRoot, meta.version);
    console.log(`Version SSOT verified across Cargo.toml, Cargo.lock, and npm manifests: ${meta.version}`);
  } else {
    console.log(
      `Dry-run version override active (${meta.version}); skipping strict manifest match against ${cargoVer}`,
    );
  }

  if (meta.shouldPublish && meta.channel === "stable") {
    const sha = process.env.GITHUB_SHA;
    if (!sha) {
      throw new Error("GITHUB_SHA is required to verify main-branch ancestry");
    }
    const fetchRes = spawnSync("git", ["fetch", "--no-tags", "origin", "main"], {
      cwd: repoRoot,
      encoding: "utf8",
    });
    if (fetchRes.status !== 0) {
      throw new Error(`Failed to fetch origin/main: ${fetchRes.stderr.trim()}`);
    }
    const ancRes = spawnSync(
      "git",
      ["merge-base", "--is-ancestor", sha, "origin/main"],
      { cwd: repoRoot, encoding: "utf8" },
    );
    if (ancRes.status !== 0) {
      throw new Error(
        `Stable tag ${meta.tag} (${sha}) is not an ancestor of origin/main. Merge dev -> main before cutting a stable release.`,
      );
    }
    console.log(`Verified stable tag ${meta.tag} (${sha.slice(0, 7)}) is on origin/main`);
  }

  if (meta.shouldPublishNpm) {
    for (const pkg of ALL_NPM_PACKAGES) {
      const published = meta.isPrerelease
        ? fetchPublishedNpmVersions(pkg, meta.version)
        : fetchPublishedNpmVersions(pkg);
      checkNpmMonotonicity({
        packageName: pkg,
        version: meta.version,
        channel: meta.channel,
        publishedVersions: published,
      });
    }
    console.log(`Verified npm monotonicity for ${ALL_NPM_PACKAGES.length} packages @ ${meta.version}`);
  }

  writeGitHubOutputs({
    version: meta.version,
    tag: meta.tag,
    channel: meta.channel,
    is_prerelease: meta.isPrerelease,
    make_latest: meta.makeLatest,
    npm_tag: meta.npmTag,
    should_publish: meta.shouldPublish,
    should_publish_npm: meta.shouldPublishNpm,
  });

  console.log("Resolved release plan:", JSON.stringify(meta, null, 2));
}

function formatSpawnFailure(res) {
  return (res.stderr || res.error?.message || `exit ${String(res.status)}`).trim();
}

function runVerifyBinaries(args) {
  let archive = "";
  let target = "";
  let maxGlibc = "2.35";

  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--archive") archive = args[++i] ?? "";
    else if (args[i] === "--target") target = args[++i] ?? "";
    else if (args[i] === "--max-glibc") maxGlibc = args[++i] ?? "";
    else throw new Error(`Unknown verify-binaries argument: ${args[i]}`);
  }
  if (!archive || !target) {
    throw new Error("verify-binaries requires --archive <path> and --target <triple>");
  }

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "synten-bin-verify-"));
  try {
    if (archive.endsWith(".zip")) {
      const pyBin = spawnSync("python3", ["--version"], { encoding: "utf8" }).status === 0
        ? "python3"
        : "python";
      const zipRes = spawnSync(
        pyBin,
        ["-c", "import sys, zipfile; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])", archive, tmpDir],
        { encoding: "utf8" },
      );
      if (zipRes.status !== 0) {
        throw new Error(`Failed to extract ${archive}: ${formatSpawnFailure(zipRes)}`);
      }
    } else {
      const tarRes = spawnSync("tar", ["-xzf", archive, "-C", tmpDir], {
        encoding: "utf8",
      });
      if (tarRes.status !== 0) {
        throw new Error(`Failed to extract ${archive}: ${formatSpawnFailure(tarRes)}`);
      }
    }
    const entries = fs.readdirSync(tmpDir);
    if (entries.length !== 1) {
      throw new Error(
        `Expected single top-level directory in ${archive}, found: ${entries.join(", ")}`,
      );
    }
    const binDir = path.join(tmpDir, entries[0], "bin");
    const isLinux = target.includes("linux");
    const isWindows = target.includes("windows");
    const exeExt = isWindows ? ".exe" : "";

    for (const baseName of ["synten", "lastdb", "lastal"]) {
      const binName = `${baseName}${exeExt}`;
      const binPath = path.join(binDir, binName);
      if (!fs.existsSync(binPath)) {
        throw new Error(`Missing expected binary inside archive: bin/${binName}`);
      }
      const hdr = verifyBinaryHeaderFile(binPath, target);
      console.log(`Header OK [${target}] bin/${binName}:`, JSON.stringify(hdr));

      if (isLinux) {
        const readelfRes = spawnSync(
          "readelf",
          ["--version-info", "--wide", "--dynamic", binPath],
          { encoding: "utf8", env: { ...process.env, LC_ALL: "C" } },
        );
        if (readelfRes.status !== 0) {
          throw new Error(
            `readelf failed on bin/${binName}: ${formatSpawnFailure(readelfRes)}`,
          );
        }
        const elf = verifyLinuxElfPortability(readelfRes.stdout, maxGlibc, `bin/${binName}`);
        console.log(
          `ELF portability OK [<= GLIBC_${maxGlibc}] bin/${binName}: max=GLIBC_${elf.maxFound}`,
        );
      }

      if (isWindows) {
        const objdumpRes = spawnSync(
          "objdump",
          ["-p", binPath],
          { encoding: "utf8", env: { ...process.env, LC_ALL: "C" }, maxBuffer: 64 * 1024 * 1024 },
        );
        if (objdumpRes.error || objdumpRes.status !== 0) {
          throw new Error(
            `objdump -p failed on bin/${binName}: ${formatSpawnFailure(objdumpRes)}`,
          );
        }
        const pe = verifyWindowsPeImports(objdumpRes.stdout, `bin/${binName}`);
        console.log(
          `PE DLL import portability OK bin/${binName}: [${pe.dlls.join(", ")}]`,
        );
      }
    }
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

function runPublishNpm(args) {
  let distDir = "";
  let version = "";
  let npmTag = "";
  let channel = "";
  let isPrivateRepo = false;
  let expectedSumsSha = "";

  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--dist-dir") distDir = args[++i] ?? "";
    else if (args[i] === "--version") version = args[++i] ?? "";
    else if (args[i] === "--npm-tag") npmTag = args[++i] ?? "";
    else if (args[i] === "--channel") channel = args[++i] ?? "";
    else if (args[i] === "--private-repo") isPrivateRepo = (args[++i] ?? "") === "true";
    else if (args[i] === "--expected-sums-sha256") expectedSumsSha = args[++i] ?? "";
    else throw new Error(`Unknown publish-npm argument: ${args[i]}`);
  }

  if (!distDir || !version || !npmTag || !channel) {
    throw new Error(
      "publish-npm requires --dist-dir, --version, --npm-tag, and --channel",
    );
  }

  const sumsPath = path.join(distDir, "SHA256SUMS.txt");
  if (!fs.existsSync(sumsPath)) {
    throw new Error(`Missing ${sumsPath}`);
  }
  if (expectedSumsSha) {
    const actualSumsSha = sha256FileHex(sumsPath);
    if (actualSumsSha !== expectedSumsSha) {
      throw new Error(
        `SHA256SUMS.txt digest mismatch: expected ${expectedSumsSha}, got ${actualSumsSha}`,
      );
    }
    console.log(`Verified SHA256SUMS.txt digest: ${actualSumsSha}`);
  }

  const verifyRes = spawnSync("sha256sum", ["-c", "SHA256SUMS.txt"], {
    cwd: distDir,
    encoding: "utf8",
  });
  if (verifyRes.status !== 0) {
    throw new Error(`SHA256SUMS.txt verification failed:\n${verifyRes.stdout}\n${verifyRes.stderr}`);
  }

  const pubEnv = { ...process.env };
  const extraArgs = [];
  let tempNpmrc = "";

  const bootstrapToken = (process.env.NPM_BOOTSTRAP_TOKEN ?? "").trim();
  if (bootstrapToken) {
    console.log(
      "WARNING: Using temporary NPM_BOOTSTRAP_TOKEN for first-publish bootstrap. Remove NPM_TOKEN secret after configuring npm Trusted Publishers.",
    );
    const runnerTemp = process.env.RUNNER_TEMP || os.tmpdir();
    tempNpmrc = path.join(runnerTemp, `synten-publish-${process.pid}.npmrc`);
    fs.writeFileSync(
      tempNpmrc,
      "//registry.npmjs.org/:_authToken=${NODE_AUTH_TOKEN}\n",
      { mode: 0o600 },
    );
    fs.chmodSync(tempNpmrc, 0o600);
    pubEnv.NODE_AUTH_TOKEN = bootstrapToken;
    extraArgs.push("--userconfig", tempNpmrc);
  } else {
    // OIDC Trusted Publishing: ensure ambient NODE_AUTH_TOKEN cannot bypass OIDC.
    delete pubEnv.NODE_AUTH_TOKEN;
    delete pubEnv.NPM_TOKEN;
  }

  if (!isPrivateRepo) {
    extraArgs.push("--provenance");
  }

  const publishOne = (pkgName, tarballName) => {
    const existing = fetchPublishedNpmVersions(pkgName, version);
    if (existing.includes(version)) {
      console.log(`Skipping ${pkgName}@${version} (already published on npm; retry-safe)`);
      return;
    }
    // Always pass explicit ./ relative path from distDir so npm never parses it as GitHub shorthand
    const relTarball = `./${tarballName}`;
    const absTarball = path.join(distDir, tarballName);
    if (!fs.existsSync(absTarball)) {
      throw new Error(`Missing expected npm tarball: ${absTarball}`);
    }
    console.log(`Publishing ${pkgName}@${version} (${relTarball}) with --tag ${npmTag}`);
    const res = spawnSync(
      "npm",
      ["publish", relTarball, "--access", "public", "--tag", npmTag, ...extraArgs],
      { cwd: distDir, env: pubEnv, stdio: "inherit" },
    );
    if (res.status !== 0) {
      throw new Error(`npm publish failed for ${pkgName}@${version} (exit ${res.status})`);
    }
  };

  try {
    // 1. Publish all 5 platform sub-packages FIRST
    for (const pkgName of PLATFORM_PACKAGE_NAMES) {
      publishOne(pkgName, npmTarballFilename(pkgName, version));
    }

    // 2. Confirm all 5 platform packages are visible on registry CDN before root launcher
    for (const pkgName of PLATFORM_PACKAGE_NAMES) {
      waitForNpmPackageVersion(pkgName, version);
    }

    // 3. Publish root thin launcher package
    publishOne(NPM_LAUNCHER_PACKAGE, npmTarballFilename(NPM_LAUNCHER_PACKAGE, version));
    waitForNpmPackageVersion(NPM_LAUNCHER_PACKAGE, version);
    verifyNpmDistTags(NPM_LAUNCHER_PACKAGE, npmTag, version, channel);
  } finally {
    if (tempNpmrc && fs.existsSync(tempNpmrc)) {
      fs.rmSync(tempNpmrc, { force: true });
    }
  }
}

function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  const __dirname = path.dirname(fileURLToPath(import.meta.url));
  const repoRoot = path.resolve(__dirname, "..", "..");

  switch (cmd) {
    case "prepare":
      runPrepare(repoRoot);
      break;
    case "verify-ssot": {
      const expected = rest[0] || readCargoVersion(path.join(repoRoot, "Cargo.toml"));
      verifyVersionSsot(repoRoot, expected);
      console.log(`Version SSOT OK: ${expected}`);
      break;
    }
    case "verify-binaries":
      runVerifyBinaries(rest);
      break;
    case "verify-crate-clean": {
      const res = spawnSync("cargo", ["package", "--list", "--locked"], {
        cwd: repoRoot,
        encoding: "utf8",
      });
      if (res.status !== 0) {
        throw new Error(`cargo package --list --locked failed: ${res.stderr.trim()}`);
      }
      const out = verifyCrateFileList(res.stdout);
      console.log(`Cargo crate compliance OK (${out.count} pure-Rust files, 0 GPL/bundle files)`);
      break;
    }
    case "publish-npm":
      runPublishNpm(rest);
      break;
    default:
      console.error(
        "Usage: node scripts/release/release-lib.mjs <prepare|verify-ssot|verify-binaries|verify-crate-clean|publish-npm> [args]",
      );
      process.exit(2);
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main();
  } catch (err) {
    console.error(`release-lib.mjs: error: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  }
}
