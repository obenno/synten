import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..", "..", "..");
const PACKAGE_SCRIPT = path.join(REPO_ROOT, "scripts", "package-release.sh");

function makeTempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "synten-pkg-test-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function writeExec(filePath, body) {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, body, { mode: 0o755 });
  fs.chmodSync(filePath, 0o755);
}

function stageMockRepo(baseDir) {
  const repo = path.join(baseDir, "repo");
  fs.mkdirSync(path.join(repo, "scripts"), { recursive: true });
  fs.copyFileSync(PACKAGE_SCRIPT, path.join(repo, "scripts", "package-release.sh"));
  fs.chmodSync(path.join(repo, "scripts", "package-release.sh"), 0o755);
  fs.copyFileSync(
    path.join(REPO_ROOT, "scripts", "build-last.sh"),
    path.join(repo, "scripts", "build-last.sh"),
  );
  fs.chmodSync(path.join(repo, "scripts", "build-last.sh"), 0o755);

  fs.cpSync(path.join(REPO_ROOT, "npm"), path.join(repo, "npm"), {
    recursive: true,
    filter: (src) => !src.endsWith("test") && !src.includes(`${path.sep}test${path.sep}`),
  });
  fs.cpSync(
    path.join(REPO_ROOT, "tests", "fixtures", "cross_small"),
    path.join(repo, "tests", "fixtures", "cross_small"),
    { recursive: true },
  );
  fs.copyFileSync(path.join(REPO_ROOT, "Cargo.toml"), path.join(repo, "Cargo.toml"));
  fs.copyFileSync(path.join(REPO_ROOT, "README.md"), path.join(repo, "README.md"));
  fs.writeFileSync(path.join(repo, "LICENSE-MIT"), "MIT License\n");
  fs.writeFileSync(path.join(repo, "LICENSE-APACHE"), "Apache License 2.0\n");
  fs.copyFileSync(path.join(REPO_ROOT, "NOTICE"), path.join(repo, "NOTICE"));
  fs.writeFileSync(path.join(repo, "LICENSES.md"), "LICENSES summary\n");

  const lastDir = path.join(baseDir, "last-dist");
  writeExec(path.join(lastDir, "bin", "lastdb"), "#!/bin/sh\nexit 0\n");
  writeExec(path.join(lastDir, "bin", "lastal"), "#!/bin/sh\nexit 0\n");
  fs.writeFileSync(path.join(lastDir, "COPYING.GPL-3.0"), "GNU GPL v3\n");
  fs.writeFileSync(path.join(lastDir, "LAST_BUILD_INFO.txt"),
    "last_version=1655\ncorresponding_source_url=https://github.com/obenno/synten/releases\n");

  // Fake synten binary (direct Node shebang so it works under PATH="" like the native Rust binary)
  const syntenBin = path.join(baseDir, "bin", "synten");
  writeExec(
    syntenBin,
    `#!${process.execPath}
const fs = require("node:fs");
const path = require("node:path");

const args = process.argv.slice(2);
if (args[0] === "--version") {
  process.stdout.write("synten 0.1.0\\n");
  process.exit(0);
}
if (args[0] === "ortholog") {
  const q = args[1];
  const s = args[2];
  let outDir = ".";
  let dbtype = "";
  let compress = "auto";
  for (let i = 3; i < args.length; i++) {
    if (args[i] === "--out-dir") outDir = args[++i];
    else if (args[i] === "--dbtype") dbtype = args[++i];
    else if (args[i] === "--compress") compress = args[++i];
    else if (args[i] === "--cpus" || args[i] === "--cache-dir") i++;
  }
  if (dbtype) {
    const exeDir = path.dirname(fs.realpathSync(process.argv[1]));
    const lastDir = process.env.SYNTEN_LAST_DIR || exeDir;
    for (const tool of ["lastdb", "lastal"]) {
      const p = path.join(lastDir, tool);
      try {
        fs.accessSync(p, fs.constants.X_OK);
      } catch {
        process.stderr.write("missing " + tool + " in " + lastDir + "\\n");
        process.exit(1);
      }
    }
  }
  fs.mkdirSync(outDir, { recursive: true });
  if (dbtype && compress === "none") {
    const eol = process.env.MOCK_CRLF ? "\\r\\n" : "\\n";
    fs.writeFileSync(path.join(outDir, q + "." + s + ".last"), "Q1\\tS1" + eol);
  }
  fs.writeFileSync(path.join(outDir, q + "." + s + ".anchors"), "###\\n" + q + "1\\t" + s + "1\\t100\\n");
  fs.writeFileSync(path.join(outDir, q + "." + s + ".lifted.anchors"), "###\\n" + q + "1\\t" + s + "1\\t100\\n");
  process.exit(0);
}
process.stderr.write("unexpected args: " + args.join(" ") + "\\n");
process.exit(2);
`,
  );

  return { repo, lastDir, syntenBin };
}

function currentTargetTriple() {
  const key = `${process.platform}:${process.arch}`;
  const map = {
    "linux:x64": "x86_64-unknown-linux-gnu",
    "linux:arm64": "aarch64-unknown-linux-gnu",
    "darwin:x64": "x86_64-apple-darwin",
    "darwin:arm64": "aarch64-apple-darwin",
  };
  return map[key] || null;
}

function listTarEntries(archivePath) {
  const res = spawnSync("tar", ["-tzf", archivePath], { encoding: "utf8" });
  assert.equal(res.status, 0, res.stderr);
  return res.stdout
    .split(/\r?\n/)
    .map((line) => line.replace(/^\.\//, "").trim())
    .filter(Boolean);
}

function readTarEntry(archive, name) {
  const res = spawnSync("tar", ["-xOzf", archive, name], { encoding: "utf8" });
  assert.equal(res.status, 0, res.stderr);
  return res.stdout;
}

// Tiny offline LAST substitute: real patch, make and tar; no upstream source or compiler.
function stageLastSource(t) {
  const dir = makeTempDir(t);
  const source = path.join(dir, "last-1655");
  const patches = path.join(dir, "patches", "last-1655");
  const archive = path.join(dir, "last-1655-source.tar.gz");
  fs.copyFileSync(path.join(REPO_ROOT, "scripts/build-last.sh"), path.join(dir, "build-last.sh"));
  fs.cpSync(path.join(REPO_ROOT, "scripts/patches/last-1655"), patches, { recursive: true });
  fs.mkdirSync(path.join(source, "src"), { recursive: true });
  fs.writeFileSync(path.join(source, "COPYING.txt"), "pinned\n");
  const patch = (name) => {
    fs.writeFileSync(path.join(source, "src", name), "original\n");
    return `--- a/src/${name}\n+++ b/src/${name}\n@@ -1 +1 @@\n-original\n+patched\n`;
  };
  fs.writeFileSync(path.join(patches, "0001-win32-filemap.patch"), patch("fileMap.cc"));
  fs.writeFileSync(path.join(patches, "0002-win32-binary-stdout.patch"), patch("lastal.cc") + patch("lastdb.cc"));
  fs.writeFileSync(path.join(source, "src/makefile"), `../bin/lastdb ../bin/lastal:
\tfor file in *.cc; do grep -qx patched "$$file" || exit 1; done
\tprintf '#!/bin/sh\\necho LAST 1655\\n' > $@
\tchmod +x $@
`);
  const pack = () => {
    const res = spawnSync("tar", ["-czf", archive, "last-1655"], { cwd: dir, encoding: "utf8" });
    assert.equal(res.status, 0, res.stderr);
  };
  const env = {
    PATH: process.env.PATH, HOME: dir, TMPDIR: dir, CXX: "true",
    GIT_CONFIG_NOSYSTEM: "1", GIT_ALLOW_PROTOCOL: "file",
  };
  const run = (...args) => spawnSync("bash", ["build-last.sh", ...args], {
    cwd: dir, encoding: "utf8", env,
  });
  return { dir, source, patches, archive, pack, run, env };
}

test("build-last.sh archives the pinned Git tree with applied patches and raw assets, isolating local edits", (t) => {
  const { dir, source, patches, run, env } = stageLastSource(t);
  const dirty = path.join(dir, "dirty checkout");
  fs.renameSync(source, dirty);
  const date = "2026-01-01T00:00:00Z";
  const git = (...args) => {
    const res = spawnSync("git", ["-c", "user.name=Fixture", "-c", "user.email=test@example.invalid", ...args], {
      cwd: dirty, encoding: "utf8", env: { ...env, GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: date },
    });
    assert.equal(res.status, 0, res.stderr);
    return res.stdout.trim();
  };
  git("init", "-q");
  git("add", "COPYING.txt", "src");
  const pin = git("commit-tree", git("write-tree"), "-m", "Pristine fixture");
  git("update-ref", "HEAD", pin);
  assert.match(run("--source-dir", dirty, "--verify-only").stderr, /LAST commit mismatch/);
  // Substitute only the pin in the disposable script. Use real Git throughout.
  const script = path.join(dir, "build-last.sh");
  fs.writeFileSync(script, fs.readFileSync(script, "utf8").replace(
    /^readonly LAST_COMMIT="[a-f0-9]{40}"$/m, `readonly LAST_COMMIT="${pin}"`,
  ));

  const assets = fs.readdirSync(patches);
  fs.writeFileSync(path.join(dirty, "COPYING.txt"), "local edit");
  git("add", "COPYING.txt");
  const localIndex = git("write-tree");
  fs.writeFileSync(path.join(dirty, "src/lastdb.cc"), "unstaged edit");
  fs.writeFileSync(path.join(dirty, "notes.txt"), "private");
  fs.writeFileSync(path.join(patches, "notes.txt"), "unreleased");
  const res = run("--source-dir", dirty, "--out-dir", "out");
  assert.equal(res.status, 0, res.stderr);
  assert.equal(fs.readFileSync(path.join(dir, "out/COPYING.GPL-3.0"), "utf8"), "pinned\n");
  assert.equal(git("rev-parse", "HEAD"), pin);
  assert.equal(git("write-tree"), localIndex);
  assert.equal(fs.readFileSync(path.join(dirty, "COPYING.txt"), "utf8"), "local edit");
  assert.equal(fs.readFileSync(path.join(dirty, "src/lastdb.cc"), "utf8"), "unstaged edit");
  assert.equal(fs.readFileSync(path.join(dirty, "notes.txt"), "utf8"), "private");
  assert.ok(!fs.existsSync(path.join(dirty, "synten-patches")));

  const archive = path.join(dir, "out/last-1655-source.tar.gz");
  assert.ok(!listTarEntries(archive).some((name) => name.endsWith("notes.txt")));
  assert.equal(readTarEntry(archive, "last-1655/COPYING.txt"), "pinned\n");
  for (const file of ["fileMap.cc", "lastdb.cc", "lastal.cc"]) {
    assert.equal(readTarEntry(archive, `last-1655/src/${file}`), "patched\n");
  }
  for (const file of assets) {
    assert.equal(
      readTarEntry(archive, `last-1655/synten-patches/${file}`),
      fs.readFileSync(path.join(patches, file), "utf8"),
    );
  }
  const repeat = run("--source-dir", dirty, "--source-tarball-out", "again.tar.gz");
  assert.equal(repeat.status, 0, repeat.stderr);
  assert.deepEqual(fs.readFileSync(path.join(dir, "again.tar.gz")), fs.readFileSync(archive));
});

test("build-last.sh --verify-only isolates a non-Git source directory reached via absolute symlink", (t) => {
  const { dir, source, run } = stageLastSource(t);
  const link = path.join(dir, "source link");
  fs.symlinkSync(path.resolve(source), link, "dir");
  const res = run("--source-dir", link, "--verify-only");
  assert.equal(res.status, 0, res.stderr);
  for (const file of ["fileMap.cc", "lastdb.cc", "lastal.cc"]) {
    assert.equal(fs.readFileSync(path.join(source, "src", file), "utf8"), "original\n");
  }
  assert.ok(!fs.existsSync(path.join(source, "synten-patches")));
});

test("build-last.sh builds legacy tarballs without re-exporting pristine source", (t) => {
  const { dir, archive, pack, run } = stageLastSource(t);
  pack();
  const res = run("--source-tarball", archive, "--out-dir", "out");
  assert.equal(res.status, 0, res.stderr);
  assert.ok(fs.existsSync(path.join(dir, "out/bin/lastal")));
  assert.ok(!fs.readdirSync(path.join(dir, "out")).some((name) => name.includes("source.tar.gz")));
  const refused = run("--source-tarball", archive, "--source-tarball-out", "bad.tar.gz");
  assert.notEqual(refused.status, 0);
  assert.match(refused.stderr, /refusing to re-export unpatched/);
  assert.ok(!fs.existsSync(path.join(dir, "bad.tar.gz")));
});

test("build-last.sh refuses stale source and checksum collisions before installing legacy builds", (t) => {
  const { dir, archive, pack, run } = stageLastSource(t);
  pack();
  for (const name of ["last-1655-source.tar.gz", "last-1655-source.tar.gz.sha256"]) {
    const out = path.join(dir, `out-${name}`);
    fs.mkdirSync(path.join(out, "bin"), { recursive: true });
    fs.writeFileSync(path.join(out, name), "stale");
    fs.writeFileSync(path.join(out, "bin/lastdb"), "keep me");
    const res = run("--source-tarball", archive, "--out-dir", out);
    assert.notEqual(res.status, 0);
    assert.match(res.stderr, /existing source asset/);
    assert.ok(res.stderr.includes(path.join(out, name)));
    assert.deepEqual(fs.readdirSync(out).sort(), ["bin", name]);
    assert.deepEqual(fs.readdirSync(path.join(out, "bin")), ["lastdb"]);
    assert.equal(fs.readFileSync(path.join(out, "bin/lastdb"), "utf8"), "keep me");
    assert.equal(fs.readFileSync(path.join(out, name), "utf8"), "stale");
  }
});

test("build-last.sh verifies both raw and applied patches in bundled offline source", (t) => {
  const { dir, source, patches, archive, pack, run } = stageLastSource(t);
  const bundled = path.join(source, "synten-patches");
  const reject = (message) => {
    const result = run("--source-dir", source, "--verify-only");
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, message);
  };
  fs.mkdirSync(bundled);
  fs.copyFileSync(path.join(patches, "PATCHES.txt"), path.join(bundled, "PATCHES.txt"));
  reject(/missing or empty patch asset/);
  fs.cpSync(patches, bundled, { recursive: true });
  reject(/patch not applied: 0001/);
  fs.writeFileSync(path.join(source, "src/fileMap.cc"), "patched\n");
  fs.writeFileSync(path.join(source, "src/lastdb.cc"), "patched\n");
  reject(/patch not applied: 0002/);
  fs.writeFileSync(path.join(source, "src/lastal.cc"), "patched\n");
  for (const name of fs.readdirSync(patches)) {
    fs.unlinkSync(path.join(bundled, name));
    reject(/missing or empty patch asset/);
    fs.writeFileSync(path.join(bundled, name), "");
    reject(/missing or empty patch asset/);
    fs.copyFileSync(path.join(patches, name), path.join(bundled, name));
  }
  pack();
  fs.rmSync(patches, { recursive: true });
  const checked = run("--source-tarball", archive, "--verify-only");
  assert.equal(checked.status, 0, checked.stderr);
  const built = run("--source-tarball", archive, "--out-dir", "out");
  assert.equal(built.status, 0, built.stderr);
  assert.deepEqual(fs.readFileSync(path.join(dir, "out/last-1655-source.tar.gz")), fs.readFileSync(archive));
});

test("build-last.sh invokes windres with --use-temp-file and relative paths from $RES_DIR when TMPDIR has spaces", (t) => {
  const { dir, source, env } = stageLastSource(t);
  const tmpWithSpaces = path.join(dir, "tmp with spaces");
  const stubBin = path.join(dir, "stub-bin");
  const windresLog = path.join(dir, "windres.log");
  fs.mkdirSync(tmpWithSpaces, { recursive: true });
  fs.mkdirSync(stubBin, { recursive: true });

  writeExec(
    path.join(stubBin, "uname"),
    `#!/bin/sh
case "$1" in
  -s) printf 'MINGW64_NT-10.0\\n' ;;
  -m) printf 'x86_64\\n' ;;
  *) printf 'MINGW64_NT-10.0\\n' ;;
esac
`,
  );

  writeExec(
    path.join(stubBin, "windres"),
    `#!/usr/bin/env bash
set -euo pipefail
case "$PWD" in
  *" "*/*synten-patches) ;;
  *) printf 'unexpected windres cwd: %s\\n' "$PWD" >&2; exit 1 ;;
esac
for arg in "$@"; do
  case "$arg" in
    *" "*) printf 'windres received argument with whitespace: %s\\n' "$arg" >&2; exit 1 ;;
  esac
done
printf '%s\\n' "$*" >> ${JSON.stringify(windresLog)}
out=""
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-o" ]; then
    out="$2"
    shift 2
  else
    shift
  fi
done
[ -n "$out" ] || exit 1
printf 'fake-coff\\n' > "$out"
`,
  );

  fs.writeFileSync(
    path.join(source, "src", "makefile"),
    `../bin/lastdb ../bin/lastal:
\tfor file in *.cc; do grep -qx patched "$$file" || exit 1; done
\tbase=$$(basename "$@"); test -f "win32-$$base.o"
\tprintf '#!/bin/sh\\necho LAST 1655\\n' > "$@.exe"
\tchmod +x "$@.exe"
`,
  );

  const res = spawnSync("bash", ["build-last.sh", "--source-dir", source, "--out-dir", "out"], {
    cwd: dir,
    encoding: "utf8",
    env: {
      ...env,
      PATH: `${stubBin}:${env.PATH}`,
      TMPDIR: tmpWithSpaces,
    },
  });
  assert.equal(res.status, 0, `stdout:\n${res.stdout}\nstderr:\n${res.stderr}`);
  assert.ok(fs.existsSync(path.join(dir, "out", "bin", "lastdb.exe")));
  assert.ok(fs.existsSync(path.join(dir, "out", "bin", "lastal.exe")));
  assert.deepEqual(
    fs.readFileSync(windresLog, "utf8").trim().split(/\r?\n/),
    [
      "--use-temp-file -O coff -c 65001 -I . win32-lastdb.rc -o ../src/win32-lastdb.o",
      "--use-temp-file -O coff -c 65001 -I . win32-lastal.rc -o ../src/win32-lastal.o",
    ],
  );
});

test("package-release.sh --help prints usage and exits 0", () => {
  const res = spawnSync(PACKAGE_SCRIPT, ["--help"], { encoding: "utf8" });
  assert.equal(res.status, 0, res.stderr);
  assert.match(res.stdout, /--target/);
  assert.match(res.stdout, /--smoke-test/);
  assert.match(res.stdout, /--print-version/);
});

test("package-release.sh --print-version prints Cargo.toml package version", () => {
  const cargoToml = fs.readFileSync(path.join(REPO_ROOT, "Cargo.toml"), "utf8");
  const match = cargoToml.match(/^version\s*=\s*"([^"]+)"/m);
  assert.ok(match, "expected version in Cargo.toml");

  const res = spawnSync(PACKAGE_SCRIPT, ["--print-version"], { encoding: "utf8" });
  assert.equal(res.status, 0, res.stderr);
  assert.equal(res.stdout.trim(), match[1]);
});

test("package-release.sh fails fast when GPL-3.0 compliance files are missing", (t) => {
  const dir = makeTempDir(t);
  const { repo, lastDir, syntenBin } = stageMockRepo(dir);
  const outDir = path.join(dir, "out");

  // Remove COPYING.GPL-3.0 and assert packaging fails fast
  fs.unlinkSync(path.join(lastDir, "COPYING.GPL-3.0"));
  const res = spawnSync(
    path.join(repo, "scripts", "package-release.sh"),
    [
      "--target",
      "x86_64-unknown-linux-gnu",
      "--synten-bin",
      syntenBin,
      "--last-dir",
      lastDir,
      "--out-dir",
      outDir,
    ],
    { encoding: "utf8" },
  );
  assert.notEqual(res.status, 0);
  assert.match(res.stderr, /COPYING\.GPL-3\.0/);
});

test("package-release.sh fails fast when build-last.sh or platform README.md is missing", (t) => {
  for (const scenario of [
    {
      name: "build-last.sh",
      relPath: path.join("scripts", "build-last.sh"),
      pattern: /build-last\.sh/,
    },
    {
      name: "platform README.md",
      relPath: path.join("npm", "platforms", "linux-x64", "README.md"),
      pattern: /README\.md/,
    },
  ]) {
    const dir = makeTempDir(t);
    const { repo, lastDir, syntenBin } = stageMockRepo(dir);
    const outDir = path.join(dir, "out");
    const targetFile = path.join(repo, scenario.relPath);
    if (fs.existsSync(targetFile)) {
      fs.unlinkSync(targetFile);
    }

    const res = spawnSync(
      path.join(repo, "scripts", "package-release.sh"),
      [
        "--target",
        "x86_64-unknown-linux-gnu",
        "--synten-bin",
        syntenBin,
        "--last-dir",
        lastDir,
        "--out-dir",
        outDir,
      ],
      { encoding: "utf8" },
    );
    assert.notEqual(res.status, 0, `expected failure when ${scenario.name} is missing`);
    assert.match(res.stderr, scenario.pattern);
  }
});

test("package-release.sh compliance check fails if build-last.sh is omitted from npm platform files", (t) => {
  const dir = makeTempDir(t);
  const { repo, lastDir, syntenBin } = stageMockRepo(dir);
  const outDir = path.join(dir, "out");
  const pkgPath = path.join(repo, "npm", "platforms", "linux-x64", "package.json");
  const pkg = JSON.parse(fs.readFileSync(pkgPath, "utf8"));
  pkg.files = pkg.files.filter((entry) => entry !== "build-last.sh");
  fs.writeFileSync(pkgPath, JSON.stringify(pkg, null, 2) + "\n");

  const res = spawnSync(
    path.join(repo, "scripts", "package-release.sh"),
    [
      "--target",
      "x86_64-unknown-linux-gnu",
      "--synten-bin",
      syntenBin,
      "--last-dir",
      lastDir,
      "--out-dir",
      outDir,
      "--version",
      "0.1.0",
    ],
    { encoding: "utf8" },
  );
  assert.notEqual(res.status, 0, "expected compliance failure when build-last.sh omitted");
  assert.match(res.stderr, /COMPLIANCE ERROR: missing 'package\/build-last\.sh'/);
});

test("package-release.sh assembles compliant archives, packs npm tarballs, and passes --smoke-test", (t) => {
  const target = currentTargetTriple();
  if (!target) {
    t.skip(`unsupported host target for full smoke test: ${process.platform}/${process.arch}`);
    return;
  }

  const dir = makeTempDir(t);
  const { repo, lastDir, syntenBin } = stageMockRepo(dir);
  const outDir = path.join(dir, "out");
  const pkgJsonBefore = fs.readFileSync(
    path.join(repo, "npm", "synten", "package.json"),
    "utf8",
  );
  const noticeBefore = fs.readFileSync(path.join(repo, "NOTICE"), "utf8");
  const infoBefore = fs.readFileSync(path.join(lastDir, "LAST_BUILD_INFO.txt"), "utf8");

  const res = spawnSync(
    path.join(repo, "scripts", "package-release.sh"),
    [
      "--target",
      target,
      "--synten-bin",
      syntenBin,
      "--last-dir",
      lastDir,
      "--out-dir",
      outDir,
      "--version",
      "0.1.0",
      "--smoke-test",
    ],
    { encoding: "utf8" },
  );
  assert.equal(res.status, 0, `stdout:\n${res.stdout}\nstderr:\n${res.stderr}`);

  const slug = `${process.platform}-${process.arch}`;
  const standaloneArchive = path.join(outDir, `synten-0.1.0-${target}.tar.gz`);
  const standaloneShaPath = `${standaloneArchive}.sha256`;
  const platformArchive = path.join(outDir, `axonflux-synten-${slug}-0.1.0.tgz`);
  assert.ok(fs.existsSync(standaloneArchive));
  assert.ok(fs.existsSync(standaloneShaPath));
  assert.ok(fs.existsSync(platformArchive));
  assert.ok(fs.existsSync(path.join(outDir, "axonflux-synten-0.1.0.tgz")));

  const standaloneEntries = listTarEntries(standaloneArchive);
  assert.ok(
    standaloneEntries.includes(`synten-0.1.0-${target}/build-last.sh`),
    "standalone archive must include build-last.sh",
  );
  const platformEntries = listTarEntries(platformArchive);
  assert.ok(
    platformEntries.includes("package/build-last.sh"),
    "npm platform tarball must include package/build-last.sh",
  );
  assert.ok(
    platformEntries.includes("package/README.md"),
    "npm platform tarball must include package/README.md",
  );

  const sourceUrl = "https://github.com/obenno/synten/releases/download/v0.1.0/last-1655-source.tar.gz";
  const notice = readTarEntry(standaloneArchive, `synten-0.1.0-${target}/NOTICE`);
  const info = readTarEntry(standaloneArchive, `synten-0.1.0-${target}/LAST_BUILD_INFO.txt`);
  assert.ok(notice.includes(noticeBefore));
  assert.ok(notice.includes(sourceUrl));
  assert.equal(info, infoBefore.replace(/^corresponding_source_url=.*$/m, `corresponding_source_url=${sourceUrl}`));
  assert.equal(readTarEntry(platformArchive, "package/NOTICE"), notice);
  assert.equal(readTarEntry(platformArchive, "package/LAST_BUILD_INFO.txt"), info);
  assert.equal(readTarEntry(path.join(outDir, "axonflux-synten-0.1.0.tgz"), "package/NOTICE"), noticeBefore);
  assert.equal(fs.readFileSync(path.join(repo, "NOTICE"), "utf8"), noticeBefore);
  assert.equal(fs.readFileSync(path.join(lastDir, "LAST_BUILD_INFO.txt"), "utf8"), infoBefore);

  const expectedHash = crypto
    .createHash("sha256")
    .update(fs.readFileSync(standaloneArchive))
    .digest("hex");
  const recordedShaLine = fs.readFileSync(standaloneShaPath, "utf8").trim();
  assert.equal(recordedShaLine, `${expectedHash}  synten-0.1.0-${target}.tar.gz`);

  // Ensure tracked npm templates were never mutated
  assert.equal(
    fs.readFileSync(path.join(repo, "npm", "synten", "package.json"), "utf8"),
    pkgJsonBefore,
  );
  assert.equal(fs.existsSync(path.join(repo, "npm", "synten", "LICENSE-MIT")), false);
});

test("package-release.sh rejects CRLF in raw live LAST output even with valid anchors", (t) => {
  const dir = makeTempDir(t);
  const { repo, lastDir, syntenBin } = stageMockRepo(dir);
  const res = spawnSync(path.join(repo, "scripts", "package-release.sh"), [
    "--target", "x86_64-unknown-linux-gnu", "--synten-bin", syntenBin,
    "--last-dir", lastDir, "--out-dir", path.join(dir, "out"), "--smoke-test",
  ], { encoding: "utf8", env: { ...process.env, MOCK_CRLF: "1" } });
  assert.notEqual(res.status, 0);
  assert.match(res.stderr, /Q\.S\.last must use LF/);
});

test("package-release.sh assembles compliant Windows .zip archive and win32-x64 npm tarball", (t) => {
  const dir = makeTempDir(t);
  const { repo } = stageMockRepo(dir);
  const outDir = path.join(dir, "out");

  const winLastDir = path.join(dir, "win-last-dist");
  writeExec(path.join(winLastDir, "bin", "lastdb.exe"), "MZ fake lastdb\n");
  writeExec(path.join(winLastDir, "bin", "lastal.exe"), "MZ fake lastal\n");
  fs.writeFileSync(path.join(winLastDir, "COPYING.GPL-3.0"), "GNU GPL v3\n");
  fs.writeFileSync(path.join(winLastDir, "LAST_BUILD_INFO.txt"), "LAST 1655 7485309\n");

  const winSyntenBin = path.join(dir, "bin", "synten.exe");
  writeExec(winSyntenBin, "MZ fake synten\n");
  const version = "0.2.0-rc.1";
  const root = `synten-${version}-x86_64-pc-windows-msvc`;

  const res = spawnSync(
    path.join(repo, "scripts", "package-release.sh"),
    [
      "--target",
      "x86_64-pc-windows-msvc",
      "--synten-bin",
      winSyntenBin,
      "--last-dir",
      winLastDir,
      "--out-dir",
      outDir,
      "--version",
      version,
    ],
    { encoding: "utf8" },
  );
  assert.equal(res.status, 0, `stdout:\n${res.stdout}\nstderr:\n${res.stderr}`);

  const zipArchive = path.join(outDir, `${root}.zip`);
  const zipShaPath = `${zipArchive}.sha256`;
  const platTgz = path.join(outDir, `axonflux-synten-win32-x64-${version}.tgz`);
  assert.ok(fs.existsSync(zipArchive));
  assert.ok(fs.existsSync(zipShaPath));
  assert.ok(fs.existsSync(platTgz));

  const expectedHash = crypto
    .createHash("sha256")
    .update(fs.readFileSync(zipArchive))
    .digest("hex");
  assert.equal(
    fs.readFileSync(zipShaPath, "utf8").trim(),
    `${expectedHash}  ${root}.zip`,
  );

  // Independently verify .zip contents use forward slashes and include all required Windows entries
  const pyBin = spawnSync("python3", ["--version"], { encoding: "utf8" }).status === 0
    ? "python3"
    : "python";
  const zipListRes = spawnSync(
    pyBin,
    ["-c", `import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as z:
    print('\\n'.join(z.namelist()))
    z.extractall(sys.argv[2])`, zipArchive, dir],
    { encoding: "utf8" },
  );
  assert.equal(zipListRes.status, 0, zipListRes.stderr);
  const zipEntries = zipListRes.stdout
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  for (const required of [
    `${root}/bin/synten.exe`, `${root}/bin/lastdb.exe`, `${root}/bin/lastal.exe`,
    `${root}/COPYING.GPL-3.0`, `${root}/NOTICE`, `${root}/LAST_BUILD_INFO.txt`,
    `${root}/build-last.sh`, `${root}/README.md`,
  ]) {
    assert.ok(zipEntries.includes(required), `Windows .zip must include ${required}`);
  }

  const sourceUrl = `https://github.com/obenno/synten/releases/download/v${version}/last-1655-source.tar.gz`;
  const notice = fs.readFileSync(path.join(dir, root, "NOTICE"), "utf8");
  const info = fs.readFileSync(path.join(dir, root, "LAST_BUILD_INFO.txt"), "utf8");
  assert.ok(notice.includes(sourceUrl));
  assert.deepEqual(info.match(/^corresponding_source_url=.*$/gm), [`corresponding_source_url=${sourceUrl}`]);
  assert.equal(readTarEntry(platTgz, "package/NOTICE"), notice);
  assert.equal(readTarEntry(platTgz, "package/LAST_BUILD_INFO.txt"), info);

  const platformEntries = listTarEntries(platTgz);
  for (const required of [
    "package/bin/synten.exe",
    "package/bin/lastdb.exe",
    "package/bin/lastal.exe",
    "package/COPYING.GPL-3.0",
    "package/build-last.sh",
    "package/README.md",
  ]) {
    assert.ok(
      platformEntries.includes(required),
      `win32-x64 npm tarball must include ${required}`,
    );
  }
});
