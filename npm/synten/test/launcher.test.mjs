import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const LAUNCHER_BIN = path.resolve(__dirname, "..", "bin", "synten.js");
const LAUNCHER_LIB = path.resolve(__dirname, "..", "lib", "resolve.js");
const require = createRequire(import.meta.url);
const {
  getPlatformPackageName,
  resolveSynten,
  buildChildEnv,
  exitCodeFromSpawnResult,
} = require("../lib/resolve.js");

function makeTempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "synten-npm-test-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function writeExecutable(filePath, content = "#!/bin/sh\nexit 0\n") {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, content, { mode: 0o755 });
  fs.chmodSync(filePath, 0o755);
  return filePath;
}

test("maps supported Linux, macOS, and Windows x64 platform/arch pairs to platform package names", () => {
  assert.equal(getPlatformPackageName("linux", "x64"), "@axonflux/synten-linux-x64");
  assert.equal(getPlatformPackageName("linux", "arm64"), "@axonflux/synten-linux-arm64");
  assert.equal(getPlatformPackageName("darwin", "x64"), "@axonflux/synten-darwin-x64");
  assert.equal(getPlatformPackageName("darwin", "arm64"), "@axonflux/synten-darwin-arm64");
  assert.equal(getPlatformPackageName("win32", "x64"), "@axonflux/synten-win32-x64");
});

test("returns null for unsupported platforms and architectures", () => {
  assert.equal(getPlatformPackageName("win32", "arm64"), null);
  assert.equal(getPlatformPackageName("freebsd", "x64"), null);
  assert.equal(getPlatformPackageName("linux", "ia32"), null);
});

test("resolveSynten prefers SYNTEN_BINARY_PATH override and validates existence", (t) => {
  const dir = makeTempDir(t);
  const customBin = writeExecutable(path.join(dir, "custom-synten"));

  const resolved = resolveSynten({
    platform: "linux",
    arch: "x64",
    env: { SYNTEN_BINARY_PATH: customBin, PATH: "" },
    resolvePackage: () => {
      throw new Error("should not check optional package when SYNTEN_BINARY_PATH is set");
    },
  });

  assert.equal(resolved.binaryPath, customBin);
  assert.equal(resolved.bundledLastDir, null);
  assert.equal(resolved.source, "env");

  const missingBin = path.join(dir, "does-not-exist");
  assert.throws(
    () =>
      resolveSynten({
        platform: "linux",
        arch: "x64",
        env: { SYNTEN_BINARY_PATH: missingBin, PATH: "" },
      }),
    (err) => {
      assert.match(err.message, /SYNTEN_BINARY_PATH/);
      assert.match(err.message, /does-not-exist/);
      return true;
    },
  );

  const nonExecBin = path.join(dir, "non-exec-synten");
  fs.writeFileSync(nonExecBin, "plain file", { mode: 0o644 });
  fs.chmodSync(nonExecBin, 0o644);
  assert.throws(
    () =>
      resolveSynten({
        platform: "linux",
        arch: "x64",
        env: { SYNTEN_BINARY_PATH: nonExecBin, PATH: "" },
      }),
    /SYNTEN_BINARY_PATH/,
  );
});

test("resolveSynten resolves bundled platform optional package and sets bundledLastDir", (t) => {
  const dir = makeTempDir(t);
  const bundledBin = writeExecutable(path.join(dir, "@axonflux", "synten-linux-x64", "bin", "synten"));

  const resolved = resolveSynten({
    platform: "linux",
    arch: "x64",
    env: { PATH: "" },
    resolvePackage: (specifier) => {
      assert.equal(specifier, "@axonflux/synten-linux-x64/bin/synten");
      return bundledBin;
    },
  });

  assert.equal(resolved.binaryPath, bundledBin);
  assert.equal(resolved.bundledLastDir, path.dirname(bundledBin));
  assert.equal(resolved.source, "platform-package");

  // Windows x64 resolves @axonflux/synten-win32-x64/bin/synten.exe
  const winBundledBin = writeExecutable(
    path.join(dir, "@axonflux", "synten-win32-x64", "bin", "synten.exe"),
  );
  const winResolved = resolveSynten({
    platform: "win32",
    arch: "x64",
    env: { PATH: "" },
    resolvePackage: (specifier) => {
      assert.equal(specifier, "@axonflux/synten-win32-x64/bin/synten.exe");
      return winBundledBin;
    },
  });
  assert.equal(winResolved.binaryPath, winBundledBin);
  assert.equal(winResolved.bundledLastDir, path.dirname(winBundledBin));
  assert.equal(winResolved.source, "platform-package");
});

test("buildChildEnv injects SYNTEN_LAST_DIR only when user has not set it", () => {
  const injected = buildChildEnv({ PATH: "/usr/bin" }, "/pkg/bin", "linux");
  assert.equal(injected.SYNTEN_LAST_DIR, "/pkg/bin");
  assert.equal(injected.PATH, "/usr/bin");

  const preserved = buildChildEnv(
    { PATH: "/usr/bin", SYNTEN_LAST_DIR: "/user/last/bin" },
    "/pkg/bin",
    "linux",
  );
  assert.equal(preserved.SYNTEN_LAST_DIR, "/user/last/bin");

  // Windows env keys are case-insensitive even on plain copied objects
  const preservedWinLower = buildChildEnv(
    { Path: "C:\\Windows", synten_last_dir: "C:\\custom\\last" },
    "C:\\pkg\\bin",
    "win32",
  );
  assert.equal(preservedWinLower.synten_last_dir, "C:\\custom\\last");
  assert.equal(Object.prototype.hasOwnProperty.call(preservedWinLower, "SYNTEN_LAST_DIR"), false);

  const none = buildChildEnv({ PATH: "/usr/bin" }, null, "linux");
  assert.equal(Object.prototype.hasOwnProperty.call(none, "SYNTEN_LAST_DIR"), false);
});

test("resolveSynten honors case-insensitive synten_binary_path on Windows", () => {
  const customExe = "C:\\tools\\synten.exe";
  const resolved = resolveSynten({
    platform: "win32",
    arch: "x64",
    env: { synten_binary_path: customExe, Path: "" },
    isExecutable: (p) => p === customExe,
  });
  assert.equal(resolved.binaryPath, customExe);
  assert.equal(resolved.source, "env");
});

test("resolveSynten falls back to PATH while skipping the JS launcher itself (self-recursion guard)", (t) => {
  const dir = makeTempDir(t);
  const launcherDir = path.join(dir, "launcher-bin");
  const launcherFile = writeExecutable(path.join(launcherDir, "synten.js"));
  const symlinkDir = path.join(dir, "npm-bin");
  fs.mkdirSync(symlinkDir, { recursive: true });
  fs.symlinkSync(launcherFile, path.join(symlinkDir, "synten"));

  const nativeDir = path.join(dir, "cargo-bin");
  const nativeBin = writeExecutable(path.join(nativeDir, "synten"));

  // PATH lists symlink to JS launcher first, then real native binary.
  const resolved = resolveSynten({
    platform: "linux",
    arch: "x64",
    env: { PATH: `${symlinkDir}${path.delimiter}${nativeDir}` },
    selfPath: launcherFile,
    resolvePackage: () => {
      const err = new Error("Cannot find module");
      err.code = "MODULE_NOT_FOUND";
      throw err;
    },
  });

  assert.equal(resolved.binaryPath, nativeBin);
  assert.equal(resolved.bundledLastDir, null);
  assert.equal(resolved.source, "path");

  // When PATH contains ONLY the symlink to the JS launcher, resolution must fail instead of recursing.
  assert.throws(
    () =>
      resolveSynten({
        platform: "linux",
        arch: "x64",
        env: { PATH: symlinkDir },
        selfPath: launcherFile,
        resolvePackage: () => {
          const err = new Error("Cannot find module");
          err.code = "MODULE_NOT_FOUND";
          throw err;
        },
      }),
    /optional/i,
  );
});

test("resolveSynten gives actionable error on unsupported platforms", () => {
  assert.throws(
    () =>
      resolveSynten({
        platform: "win32",
        arch: "arm64",
        env: { PATH: "" },
      }),
    (err) => {
      assert.match(err.message, /win32\/arm64/);
      assert.match(err.message, /Linux.*macOS.*Windows/i);
      assert.ok(err.message.includes("cargo install --git https://github.com/obenno/synten.git --locked"));
      assert.match(err.message, /WSL/i);
      return true;
    },
  );
});

test("exitCodeFromSpawnResult propagates exact exit code or 128 + signal number", () => {
  assert.equal(exitCodeFromSpawnResult({ status: 0, signal: null }), 0);
  assert.equal(exitCodeFromSpawnResult({ status: 1, signal: null }), 1);
  assert.equal(exitCodeFromSpawnResult({ status: 2, signal: null }), 2);
  assert.equal(
    exitCodeFromSpawnResult({ status: null, signal: "SIGINT" }),
    128 + os.constants.signals.SIGINT,
  );
  assert.equal(
    exitCodeFromSpawnResult({ status: null, signal: "SIGTERM" }),
    128 + os.constants.signals.SIGTERM,
  );
  assert.equal(exitCodeFromSpawnResult({ status: null, signal: null }), 1);
});

test("resolveSynten falls back to synten.exe on Windows PATH", () => {
  const expectedExe = path.join("C:\\cargo\\bin", "synten.exe");
  const resolved = resolveSynten({
    platform: "win32",
    arch: "x64",
    env: { Path: "C:\\empty;C:\\cargo\\bin" },
    isExecutable: (candidate) => candidate === expectedExe,
    realpathSync: (p) => p,
  });

  assert.equal(resolved.binaryPath, expectedExe);
  assert.equal(resolved.bundledLastDir, null);
  assert.equal(resolved.source, "path");
});

test("CLI launcher forwards argv verbatim and propagates exit codes 0, 1, and 2", (t) => {
  const dir = makeTempDir(t);
  const fakeBin = writeExecutable(
    path.join(dir, "fake-synten"),
    `#!/bin/sh
if [ "$1" = "--exit-code" ]; then
  exit "$2"
fi
for arg in "$@"; do
  printf 'ARG:%s\\n' "$arg"
done
`,
  );

  const ok = spawnSync(process.execPath, [LAUNCHER_BIN, "ortholog", "A", "B", "--out-dir", "dir with space"], {
    env: { PATH: "", SYNTEN_BINARY_PATH: fakeBin },
    encoding: "utf8",
  });
  assert.equal(ok.status, 0);
  assert.equal(
    ok.stdout,
    "ARG:ortholog\nARG:A\nARG:B\nARG:--out-dir\nARG:dir with space\n",
  );

  const err1 = spawnSync(process.execPath, [LAUNCHER_BIN, "--exit-code", "1"], {
    env: { PATH: "", SYNTEN_BINARY_PATH: fakeBin },
    encoding: "utf8",
  });
  assert.equal(err1.status, 1);

  const err2 = spawnSync(process.execPath, [LAUNCHER_BIN, "--exit-code", "2"], {
    env: { PATH: "", SYNTEN_BINARY_PATH: fakeBin },
    encoding: "utf8",
  });
  assert.equal(err2.status, 2);
});

test("CLI launcher resolves bundled platform package and injects SYNTEN_LAST_DIR unless already set", (t) => {
  const pkgName = getPlatformPackageName(process.platform, process.arch);
  if (!pkgName) {
    t.skip(`no bundled platform package mapped for ${process.platform}/${process.arch}`);
    return;
  }

  const dir = makeTempDir(t);
  const pkgRoot = path.join(dir, "node_modules", "@axonflux", "synten");
  fs.mkdirSync(path.join(pkgRoot, "bin"), { recursive: true });
  fs.mkdirSync(path.join(pkgRoot, "lib"), { recursive: true });
  fs.copyFileSync(LAUNCHER_BIN, path.join(pkgRoot, "bin", "synten.js"));
  fs.copyFileSync(LAUNCHER_LIB, path.join(pkgRoot, "lib", "resolve.js"));
  fs.writeFileSync(
    path.join(pkgRoot, "package.json"),
    JSON.stringify({ name: "@axonflux/synten", version: "0.1.0" }),
  );

  const platformPkgRoot = path.join(dir, "node_modules", ...pkgName.split("/"));
  const platformBinDir = path.join(platformPkgRoot, "bin");
  fs.mkdirSync(platformBinDir, { recursive: true });
  fs.writeFileSync(
    path.join(platformPkgRoot, "package.json"),
    JSON.stringify({ name: pkgName, version: "0.1.0" }),
  );
  const exeName = process.platform === "win32" ? "synten.exe" : "synten";
  fs.copyFileSync(process.execPath, path.join(platformBinDir, exeName));

  const stagedLauncher = path.join(pkgRoot, "bin", "synten.js");
  const args = [stagedLauncher, "-e", "console.log(process.env.SYNTEN_LAST_DIR)"];

  // 1. Auto-injects SYNTEN_LAST_DIR when unset
  const injected = spawnSync(process.execPath, args, {
    env: { PATH: "" },
    encoding: "utf8",
  });
  assert.equal(injected.status, 0, injected.stderr);
  assert.equal(injected.stdout.trim(), fs.realpathSync(platformBinDir));

  // 2. Preserves user-supplied SYNTEN_LAST_DIR
  const customLastDir = path.join(dir, "user-last-bin");
  const preserved = spawnSync(process.execPath, args, {
    env: { PATH: "", SYNTEN_LAST_DIR: customLastDir },
    encoding: "utf8",
  });
  assert.equal(preserved.status, 0, preserved.stderr);
  assert.equal(preserved.stdout.trim(), customLastDir);
});

test("CLI launcher skips self symlink on PATH and invokes next native binary (or fails cleanly)", (t) => {
  const dir = makeTempDir(t);
  const shimDir = path.join(dir, "shim-bin");
  fs.mkdirSync(shimDir, { recursive: true });
  fs.symlinkSync(LAUNCHER_BIN, path.join(shimDir, "synten"));

  const nativeDir = path.join(dir, "native-bin");
  writeExecutable(
    path.join(nativeDir, "synten"),
    `#!/bin/sh
printf 'FROM_NATIVE\\n'
`,
  );

  const res = spawnSync(process.execPath, [LAUNCHER_BIN], {
    env: { PATH: `${shimDir}${path.delimiter}${nativeDir}` },
    encoding: "utf8",
  });
  assert.equal(res.status, 0, res.stderr);
  assert.equal(res.stdout.trim(), "FROM_NATIVE");

  // Without a native binary behind the shim, exit 1 cleanly (no infinite recursion)
  const missing = spawnSync(process.execPath, [LAUNCHER_BIN], {
    env: { PATH: shimDir },
    encoding: "utf8",
    timeout: 5000,
  });
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /synten:/);
});

test("CLI launcher exits 128 + signal number when child is killed by SIGTERM", (t) => {
  const dir = makeTempDir(t);
  const killerBin = writeExecutable(
    path.join(dir, "self-term"),
    `#!/bin/sh
kill -TERM $$
`,
  );

  const res = spawnSync(process.execPath, [LAUNCHER_BIN], {
    env: { PATH: "/usr/bin:/bin", SYNTEN_BINARY_PATH: killerBin },
    encoding: "utf8",
  });
  assert.equal(res.status, 128 + os.constants.signals.SIGTERM);
});

test("CLI launcher exits 1 with stderr diagnostic when SYNTEN_BINARY_PATH is invalid", (t) => {
  const dir = makeTempDir(t);
  const res = spawnSync(process.execPath, [LAUNCHER_BIN, "--version"], {
    env: { PATH: "", SYNTEN_BINARY_PATH: path.join(dir, "no-such-bin") },
    encoding: "utf8",
  });
  assert.equal(res.status, 1);
  assert.match(res.stderr, /SYNTEN_BINARY_PATH/);
});

test("npm launcher and platform package manifests stay aligned and GPL-compliant", () => {
  const mainPkg = JSON.parse(
    fs.readFileSync(path.resolve(__dirname, "..", "package.json"), "utf8"),
  );
  assert.equal(mainPkg.name, "@axonflux/synten");
  assert.equal(mainPkg.publishConfig?.access, "public");
  assert.equal(mainPkg.license, "MIT OR Apache-2.0");
  assert.equal(mainPkg.dependencies, undefined, "launcher must have zero runtime dependencies");
  assert.equal(mainPkg.scripts?.postinstall, undefined, "launcher must have no postinstall hook");

  const expectedPlatforms = [
    ["linux-x64", "linux", "x64"],
    ["linux-arm64", "linux", "arm64"],
    ["darwin-x64", "darwin", "x64"],
    ["darwin-arm64", "darwin", "arm64"],
    ["win32-x64", "win32", "x64"],
  ];

  for (const [slug, expectedOs, expectedCpu] of expectedPlatforms) {
    const pkgName = `@axonflux/synten-${slug}`;
    assert.equal(mainPkg.optionalDependencies[pkgName], mainPkg.version);

    const platPkg = JSON.parse(
      fs.readFileSync(
        path.resolve(__dirname, "..", "..", "platforms", slug, "package.json"),
        "utf8",
      ),
    );
    assert.equal(platPkg.name, pkgName);
    assert.equal(platPkg.publishConfig?.access, "public");
    assert.equal(platPkg.version, mainPkg.version);
    assert.deepEqual(platPkg.os, [expectedOs]);
    assert.deepEqual(platPkg.cpu, [expectedCpu]);
    assert.equal(platPkg.license, "(MIT OR Apache-2.0) AND GPL-3.0-or-later");
    assert.equal(platPkg.preferUnplugged, true);
    for (const requiredFile of [
      "bin/",
      "LICENSE-MIT",
      "LICENSE-APACHE",
      "COPYING.GPL-3.0",
      "NOTICE",
      "LAST_BUILD_INFO.txt",
      "build-last.sh",
      "README.md",
    ]) {
      assert.ok(
        platPkg.files.includes(requiredFile),
        `${pkgName} files must include ${requiredFile}`,
      );
    }

    const platReadme = fs.readFileSync(
      path.resolve(__dirname, "..", "..", "platforms", slug, "README.md"),
      "utf8",
    );
    assert.match(platReadme, /MIT OR Apache-2\.0/);
    assert.match(platReadme, /GPL-3\.0-or-later/);
    assert.match(platReadme, /last-1655-source\.tar\.gz/);
    assert.match(platReadme, /build-last\.sh/);
  }
});
