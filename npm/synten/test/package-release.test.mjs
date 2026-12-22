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
  fs.writeFileSync(path.join(repo, "NOTICE"), "synten NOTICE\n");
  fs.writeFileSync(path.join(repo, "LICENSES.md"), "LICENSES summary\n");

  const lastDir = path.join(baseDir, "last-dist");
  writeExec(path.join(lastDir, "bin", "lastdb"), "#!/bin/sh\nexit 0\n");
  writeExec(path.join(lastDir, "bin", "lastal"), "#!/bin/sh\nexit 0\n");
  fs.writeFileSync(path.join(lastDir, "COPYING.GPL-3.0"), "GNU GPL v3\n");
  fs.writeFileSync(path.join(lastDir, "LAST_BUILD_INFO.txt"), "LAST 1655 7485309\n");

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
  for (let i = 3; i < args.length; i++) {
    if (args[i] === "--out-dir") outDir = args[++i];
    else if (args[i] === "--dbtype") dbtype = args[++i];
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
  const platformArchive = path.join(outDir, `synten-${slug}-0.1.0.tgz`);
  assert.ok(fs.existsSync(standaloneArchive));
  assert.ok(fs.existsSync(standaloneShaPath));
  assert.ok(fs.existsSync(platformArchive));
  assert.ok(fs.existsSync(path.join(outDir, "synten-0.1.0.tgz")));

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
      "0.1.0",
    ],
    { encoding: "utf8" },
  );
  assert.equal(res.status, 0, `stdout:\n${res.stdout}\nstderr:\n${res.stderr}`);

  const zipArchive = path.join(outDir, "synten-0.1.0-x86_64-pc-windows-msvc.zip");
  const zipShaPath = `${zipArchive}.sha256`;
  const platTgz = path.join(outDir, "synten-win32-x64-0.1.0.tgz");
  assert.ok(fs.existsSync(zipArchive));
  assert.ok(fs.existsSync(zipShaPath));
  assert.ok(fs.existsSync(platTgz));

  const expectedHash = crypto
    .createHash("sha256")
    .update(fs.readFileSync(zipArchive))
    .digest("hex");
  assert.equal(
    fs.readFileSync(zipShaPath, "utf8").trim(),
    `${expectedHash}  synten-0.1.0-x86_64-pc-windows-msvc.zip`,
  );

  // Independently verify .zip contents use forward slashes and include all required Windows entries
  const pyBin = spawnSync("python3", ["--version"], { encoding: "utf8" }).status === 0
    ? "python3"
    : "python";
  const zipListRes = spawnSync(
    pyBin,
    ["-c", "import sys, zipfile; print('\\n'.join(zipfile.ZipFile(sys.argv[1]).namelist()))", zipArchive],
    { encoding: "utf8" },
  );
  assert.equal(zipListRes.status, 0, zipListRes.stderr);
  const zipEntries = zipListRes.stdout
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  for (const required of [
    "synten-0.1.0-x86_64-pc-windows-msvc/bin/synten.exe",
    "synten-0.1.0-x86_64-pc-windows-msvc/bin/lastdb.exe",
    "synten-0.1.0-x86_64-pc-windows-msvc/bin/lastal.exe",
    "synten-0.1.0-x86_64-pc-windows-msvc/COPYING.GPL-3.0",
    "synten-0.1.0-x86_64-pc-windows-msvc/LAST_BUILD_INFO.txt",
    "synten-0.1.0-x86_64-pc-windows-msvc/build-last.sh",
    "synten-0.1.0-x86_64-pc-windows-msvc/README.md",
  ]) {
    assert.ok(zipEntries.includes(required), `Windows .zip must include ${required}`);
  }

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
