"use strict";

const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const PLATFORM_PACKAGES = Object.freeze({
  "linux:x64": "@axonflux/synten-linux-x64",
  "linux:arm64": "@axonflux/synten-linux-arm64",
  "darwin:x64": "@axonflux/synten-darwin-x64",
  "darwin:arm64": "@axonflux/synten-darwin-arm64",
  "win32:x64": "@axonflux/synten-win32-x64",
});

class ResolutionError extends Error {
  constructor(message) {
    super(message);
    this.name = "ResolutionError";
  }
}

/**
 * Map a Node (platform, arch) pair to the corresponding optional npm package name,
 * or null if no bundled binary package exists for that target.
 *
 * @param {string} platform
 * @param {string} arch
 * @returns {string | null}
 */
function getPlatformPackageName(platform, arch) {
  return PLATFORM_PACKAGES[`${platform}:${arch}`] || null;
}

/**
 * Default check that a path refers to an existing regular file with execute permission.
 *
 * @param {string} filePath
 * @param {string} platform
 * @returns {boolean}
 */
function defaultIsExecutable(filePath, platform) {
  try {
    const stat = fs.statSync(filePath);
    if (!stat.isFile()) {
      return false;
    }
    if (platform === "win32") {
      fs.accessSync(filePath, fs.constants.F_OK);
    } else {
      fs.accessSync(filePath, fs.constants.X_OK);
    }
    return true;
  } catch {
    return false;
  }
}

function safeRealpath(targetPath, realpathSync) {
  try {
    return realpathSync(targetPath);
  } catch {
    return path.resolve(targetPath);
  }
}

function readEnvVar(env, name, platform) {
  if (!env) {
    return "";
  }
  if (typeof env[name] === "string") {
    return env[name];
  }
  if (platform === "win32") {
    const targetLower = name.toLowerCase();
    for (const key of Object.keys(env)) {
      if (key.toLowerCase() === targetLower && typeof env[key] === "string") {
        return env[key];
      }
    }
  }
  return "";
}

function findBinaryOnPath({ platform, env, selfPath, isExecutable, realpathSync }) {
  const pathValue = readEnvVar(env, "PATH", platform);
  if (!pathValue) {
    return null;
  }

  const delimiter = platform === "win32" ? ";" : ":";
  const candidateName = platform === "win32" ? "synten.exe" : "synten";
  const selfReal = selfPath ? safeRealpath(selfPath, realpathSync) : null;

  for (const rawDir of pathValue.split(delimiter)) {
    const dir = rawDir.trim();
    if (!dir) {
      continue;
    }
    const candidate = path.join(dir, candidateName);
    if (!isExecutable(candidate, platform)) {
      continue;
    }
    if (selfReal) {
      const candidateReal = safeRealpath(candidate, realpathSync);
      if (candidateReal === selfReal) {
        continue;
      }
    }
    return candidate;
  }

  return null;
}

function formatMissingBinaryMessage(platform, arch, pkgName) {
  const lines = [];
  if (pkgName) {
    lines.push(
      `synten: could not find the bundled native binary package "${pkgName}" for ${platform}/${arch}, and no native "synten" executable was found on PATH.`,
    );
    lines.push(
      `  - Reinstall without disabling optional dependencies (avoid --no-optional / --omit=optional): npm install -g @axonflux/synten`,
    );
  } else {
    lines.push(
      `synten: prebuilt npm bundles with LAST are currently published for Linux (x64, arm64), macOS (x64, arm64), and Windows (x64); ${platform}/${arch} is not bundled.`,
    );
  }
  lines.push(
    `  - On other targets: install via "cargo install --git https://github.com/obenno/synten.git --locked" with external LAST (lastdb/lastal) on PATH or --last-dir, or run synten inside WSL (Linux).`,
  );
  lines.push(
    `  - Or point SYNTEN_BINARY_PATH to an existing native synten executable.`,
  );
  return lines.join("\n");
}

/**
 * Resolve the native synten executable and optional bundled LAST directory.
 *
 * Resolution order:
 *   1. SYNTEN_BINARY_PATH environment override (fails immediately if invalid)
 *   2. Bundled platform optional package (`<pkg>/bin/synten`)
 *   3. Native `synten` (`synten.exe` on win32) on PATH, skipping this JS launcher
 *   4. Actionable ResolutionError
 *
 * @param {object} [options]
 * @returns {{ binaryPath: string, bundledLastDir: string | null, source: "env" | "platform-package" | "path" }}
 */
function resolveSynten(options = {}) {
  const platform = options.platform ?? process.platform;
  const arch = options.arch ?? process.arch;
  const env = options.env ?? process.env;
  const resolvePackage = options.resolvePackage ?? ((specifier) => require.resolve(specifier));
  const isExecutable = options.isExecutable ?? defaultIsExecutable;
  const realpathSync = options.realpathSync ?? fs.realpathSync;
  const selfPath = options.selfPath ?? null;

  // 1. Explicit env override
  const envOverride = readEnvVar(env, "SYNTEN_BINARY_PATH", platform).trim();
  if (envOverride) {
    if (!isExecutable(envOverride, platform)) {
      throw new ResolutionError(
        `synten: SYNTEN_BINARY_PATH is set to "${envOverride}", but that path does not exist or is not an executable file.`,
      );
    }
    return {
      binaryPath: envOverride,
      bundledLastDir: null,
      source: "env",
    };
  }

  // 2. Bundled platform optional package
  const pkgName = getPlatformPackageName(platform, arch);
  if (pkgName) {
    const bundledExeName = platform === "win32" ? "synten.exe" : "synten";
    let pkgBinary = null;
    try {
      pkgBinary = resolvePackage(`${pkgName}/bin/${bundledExeName}`);
    } catch {
      pkgBinary = null;
    }
    if (pkgBinary && isExecutable(pkgBinary, platform)) {
      return {
        binaryPath: pkgBinary,
        bundledLastDir: path.dirname(pkgBinary),
        source: "platform-package",
      };
    }
  }

  // 3. Fallback to native binary on PATH (skipping self to prevent infinite recursion)
  const pathBinary = findBinaryOnPath({
    platform,
    env,
    selfPath,
    isExecutable,
    realpathSync,
  });
  if (pathBinary) {
    return {
      binaryPath: pathBinary,
      bundledLastDir: null,
      source: "path",
    };
  }

  // 4. Actionable failure
  throw new ResolutionError(formatMissingBinaryMessage(platform, arch, pkgName));
}

/**
 * Build child process environment, injecting SYNTEN_LAST_DIR from the bundled platform
 * package only if the user has not already set SYNTEN_LAST_DIR.
 *
 * @param {NodeJS.ProcessEnv} env
 * @param {string | null} bundledLastDir
 * @returns {NodeJS.ProcessEnv}
 */
function buildChildEnv(env, bundledLastDir, platform = process.platform) {
  const childEnv = { ...env };
  const userSet = readEnvVar(env, "SYNTEN_LAST_DIR", platform).length > 0;
  if (bundledLastDir && !userSet) {
    childEnv.SYNTEN_LAST_DIR = bundledLastDir;
  }
  return childEnv;
}

/**
 * Compute process exit code from child_process status/signal result.
 *
 * @param {{ status: number | null, signal: NodeJS.Signals | null }} result
 * @returns {number}
 */
function exitCodeFromSpawnResult(result) {
  if (typeof result.status === "number") {
    return result.status;
  }
  if (result.signal && os.constants && os.constants.signals) {
    const sigNum = os.constants.signals[result.signal];
    if (typeof sigNum === "number") {
      return 128 + sigNum;
    }
  }
  return 1;
}

module.exports = {
  PLATFORM_PACKAGES,
  ResolutionError,
  getPlatformPackageName,
  resolveSynten,
  buildChildEnv,
  exitCodeFromSpawnResult,
};
