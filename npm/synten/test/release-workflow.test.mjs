import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  ALL_NPM_PACKAGES,
  NPM_LAUNCHER_PACKAGE,
  PLATFORM_SLUGS,
  checkNpmMonotonicity,
  compareSemver,
  npmTarballFilename,
  parseReleaseRef,
  parseSemver,
  readCargoVersion,
  verifyBinaryHeaderBuffer,
  verifyCrateFileList,
  verifyLinuxElfPortability,
  verifyVersionSsot,
  verifyWindowsPeImports,
} from "../../../scripts/release/release-lib.mjs";
import { bumpRepoVersion } from "../../../scripts/bump-version.mjs";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "..", "..", "..");
const RELEASE_YML = path.join(REPO_ROOT, ".github", "workflows", "release.yml");
const CI_YML = path.join(REPO_ROOT, ".github", "workflows", "ci.yml");
const DOCS_YML = path.join(REPO_ROOT, ".github", "workflows", "docs.yml");
const DEPENDABOT_YML = path.join(REPO_ROOT, ".github", "dependabot.yml");

function makeTempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "synten-rel-test-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function stageManifestRepo(dir) {
  fs.copyFileSync(path.join(REPO_ROOT, "Cargo.toml"), path.join(dir, "Cargo.toml"));
  fs.copyFileSync(path.join(REPO_ROOT, "Cargo.lock"), path.join(dir, "Cargo.lock"));
  fs.mkdirSync(path.join(dir, "npm", "synten"), { recursive: true });
  fs.copyFileSync(
    path.join(REPO_ROOT, "npm", "synten", "package.json"),
    path.join(dir, "npm", "synten", "package.json"),
  );
  for (const slug of PLATFORM_SLUGS) {
    fs.mkdirSync(path.join(dir, "npm", "platforms", slug), { recursive: true });
    fs.copyFileSync(
      path.join(REPO_ROOT, "npm", "platforms", slug, "package.json"),
      path.join(dir, "npm", "platforms", slug, "package.json"),
    );
  }
  fs.mkdirSync(path.join(dir, "website"), { recursive: true });
  fs.copyFileSync(
    path.join(REPO_ROOT, "website", "package.json"),
    path.join(dir, "website", "package.json"),
  );
}

/**
 * Extract top-level `jobs:` blocks as `{ jobName: jobText }` from a standard
 * 2-space-indented GitHub Actions YAML file.
 */
function extractWorkflowJobs(yamlText) {
  const lines = yamlText.split(/\r?\n/);
  const jobsIdx = lines.findIndex((l) => l === "jobs:");
  assert.notEqual(jobsIdx, -1, "workflow must define top-level jobs:");

  const jobs = {};
  let current = null;
  for (let i = jobsIdx + 1; i < lines.length; i++) {
    const line = lines[i];
    if (/^[A-Za-z0-9_-]+:/.test(line)) break;
    const jobMatch = /^  ([A-Za-z0-9_-]+):\s*$/.exec(line);
    if (jobMatch) {
      current = jobMatch[1];
      jobs[current] = [];
      continue;
    }
    if (current) {
      jobs[current].push(line);
    }
  }
  return Object.fromEntries(
    Object.entries(jobs).map(([k, v]) => [k, v.join("\n")]),
  );
}

/**
 * Extract all `run:` block bodies from a workflow YAML file to verify zero
 * raw `${{ ... }}` script-injection interpolations exist inside shell steps.
 */
function extractRunBodies(yamlText) {
  const lines = yamlText.split(/\r?\n/);
  const bodies = [];
  for (let i = 0; i < lines.length; i++) {
    const m = /^(\s*)(?:-\s*)?run:\s*(.*)$/.exec(lines[i]);
    if (!m) continue;
    const indent = m[1].length;
    const rest = m[2].trim();
    if (rest && !rest.startsWith("|") && !rest.startsWith(">")) {
      bodies.push({ line: i + 1, body: rest });
      continue;
    }
    const block = [];
    for (let j = i + 1; j < lines.length; j++) {
      const next = lines[j];
      if (next.trim() === "") {
        block.push("");
        continue;
      }
      const nextIndent = next.match(/^(\s*)/)[1].length;
      if (nextIndent <= indent) break;
      block.push(next);
      i = j;
    }
    bodies.push({ line: i + 1, body: block.join("\n") });
  }
  return bodies;
}

// ---------------------------------------------------------------------------
// 1. Workflow YAML security & structural invariants
// ---------------------------------------------------------------------------

for (const [label, filePath] of [
  ["release.yml", RELEASE_YML],
  ["ci.yml", CI_YML],
  ["docs.yml", DOCS_YML],
]) {
  test(`${label} enforces least-privilege permissions, SHA pinning, timeouts, and zero run-block injection`, () => {
    const yaml = fs.readFileSync(filePath, "utf8");

    // Top-level deny-by-default permissions
    assert.match(yaml, /^permissions: \{\}\s*$/m, `${label} must set top-level permissions: {}`);

    // Every third-party uses: must be pinned to a 40-char commit SHA with comment
    const usesLines = yaml
      .split(/\r?\n/)
      .map((l, idx) => ({ line: idx + 1, text: l }))
      .filter(({ text }) => /^\s*(?:-\s*)?uses:\s+/.test(text));
    assert.ok(usesLines.length > 0, `${label} should use GitHub Actions`);
    for (const { line, text } of usesLines) {
      assert.match(
        text,
        /uses:\s+[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+@[0-9a-f]{40}\s+#\s+\S+/,
        `${label}:${line} must pin action to 40-char SHA with version comment: ${text.trim()}`,
      );
    }

    // Every actions/checkout must disable persist-credentials
    const checkoutMatches = [...yaml.matchAll(/uses:\s+actions\/checkout@[0-9a-f]{40}[^\n]*\n([\s\S]*?)(?=\n\s*-\s|\n  [a-z]|$)/g)];
    assert.ok(checkoutMatches.length > 0);
    for (const match of checkoutMatches) {
      assert.match(
        match[1],
        /persist-credentials:\s*false/,
        `${label}: every actions/checkout step must set persist-credentials: false`,
      );
    }

    // Every job must declare timeout-minutes and explicit permissions
    const jobs = extractWorkflowJobs(yaml);
    assert.ok(Object.keys(jobs).length > 0);
    for (const [jobName, body] of Object.entries(jobs)) {
      assert.match(body, /^\s+timeout-minutes:\s+\d+/m, `${label} job "${jobName}" missing timeout-minutes`);
      assert.match(body, /^\s+permissions:/m, `${label} job "${jobName}" missing explicit permissions`);
    }

    // Zero raw `${{ ... }}` interpolation inside `run:` shell bodies
    for (const { line, body } of extractRunBodies(yaml)) {
      assert.equal(
        body.includes("${{"),
        false,
        `${label}:${line} must pass expressions via env: instead of interpolating \${{ ... }} in run:`,
      );
    }
  });
}

test("release.yml enforces split retry-safe job DAG, environment isolation, OIDC, SLSA, and ./ tarball prefix", () => {
  const yaml = fs.readFileSync(RELEASE_YML, "utf8");
  const jobs = extractWorkflowJobs(yaml);

  assert.deepEqual(Object.keys(jobs), [
    "prepare",
    "build",
    "stage",
    "publish-release",
    "publish-npm",
  ]);

  // Verify dependency DAG
  assert.match(jobs.build, /needs:\s*\[prepare\]/);
  assert.match(jobs.stage, /needs:\s*\[prepare,\s*build\]/);
  assert.match(jobs["publish-release"], /needs:\s*\[prepare,\s*stage\]/);
  assert.match(jobs["publish-release"], /^    if: needs\.prepare\.outputs\.should_publish == 'true'$/m);
  assert.doesNotMatch(jobs["publish-release"], /needs\.publish-npm|npm view|always\(\)/);
  assert.match(jobs["publish-npm"], /needs:\s*\[prepare,\s*stage,\s*publish-release\]/);
  assert.match(jobs["publish-npm"], /^    if: needs\.prepare\.outputs\.should_publish_npm == 'true'$/m);
  assert.doesNotMatch(jobs["publish-npm"], /always\(\)|continue-on-error|gh release/);

  // Protected environments ONLY on publish jobs (never on prepare/build/stage)
  for (const nonPub of ["prepare", "build", "stage"]) {
    assert.doesNotMatch(
      jobs[nonPub],
      /^\s+environment:/m,
      `${nonPub} must not require a protected environment (breaks dry runs)`,
    );
  }
  assert.match(jobs["publish-npm"], /name:\s*npm-publish/);
  assert.match(jobs["publish-release"], /name:\s*release/);

  // Build artifact hygiene + explicit ./ tarball dry-run path + Windows x64 leg
  assert.match(jobs.build, /compression-level:\s*0/);
  assert.match(jobs.build, /if-no-files-found:\s*error/);
  assert.match(jobs.build, /npm publish "\.\/dist\/\$\{plat_tgz\}"/);
  assert.match(jobs.build, /npm publish "\.\/dist\/\$\{main_tgz\}"/);
  assert.match(jobs.build, /verify-crate-clean/);
  assert.match(jobs.build, /verify-binaries/);
  assert.match(jobs.build, /target:\s*x86_64-pc-windows-msvc/);
  assert.match(jobs.build, /os:\s*windows-2025/);
  assert.match(jobs.build, /platform_slug:\s*win32-x64/);
  assert.match(jobs.build, /msys2\/setup-msys2@[0-9a-f]{40}/);
  assert.match(jobs.build, /target-feature=\+crt-static/);
  assert.match(jobs.build, /SYNTEN_REQUIRE_WIN32_RESOURCE=1/);

  // Stage SLSA attestation + draft-first release + GH_REPO without checkout + Windows .zip
  assert.match(jobs.stage, /actions\/attest-build-provenance@[0-9a-f]{40}/);
  assert.match(jobs.stage, /subject-checksums:\s*dist\/SHA256SUMS\.txt/);
  assert.match(jobs.stage, /--draft/);
  assert.match(jobs.stage, /refusing to mutate published release/);
  assert.match(jobs.stage, /name: synten-release-bundle-\$\{\{ github\.run_id \}\}[\s\S]*retention-days: 7/);
  assert.match(jobs.stage, /GH_REPO:\s*\$\{\{\s*github\.repository\s*\}\}/);
  assert.match(jobs.stage, /x86_64-pc-windows-msvc\.zip/);
  assert.match(jobs.stage, /win32-x64/);

  // Publish npm OIDC (id-token: write, Node 24, no ambient NODE_AUTH_TOKEN)
  assert.match(jobs["publish-npm"], /id-token:\s*write/);
  assert.match(jobs["publish-npm"], /node-version:\s*"24"/);
  assert.match(jobs["publish-npm"], /--expected-sums-sha256 "\$\{EXPECTED_SUMS_SHA256\}"/);
  assert.doesNotMatch(jobs["publish-npm"], /NODE_AUTH_TOKEN:/);

  // Publish release flips draft live with channel-aware --prerelease / --latest flags + GH_REPO
  assert.match(jobs["publish-release"], /GH_REPO:\s*\$\{\{\s*github\.repository\s*\}\}/);
  assert.match(jobs["publish-release"], /gh release edit "\$\{TAG\}" --draft=false --prerelease --latest=false/);
  assert.match(jobs["publish-release"], /gh release edit "\$\{TAG\}" --draft=false --prerelease=false --latest/);
});

test("release.yml builds once offline from the primary export and checksums all GPL source assets", (t) => {
  const { build, stage } = extractWorkflowJobs(fs.readFileSync(RELEASE_YML, "utf8"));
  const primary = extractRunBodies(build).find(({ body }) => body.includes("--source-tarball-out"));
  assert.match(build, /if: matrix\.primary == 'true'\s+shell: bash\s+run: \|\s+set -euo pipefail\s+scripts\/build-last\.sh --source-tarball-out/);
  assert.match(build, /runner\.os != 'Windows' && matrix\.primary != 'true'/);
  assert.match(primary.body, /--source-tarball-out dist\/last-1655-source\.tar\.gz\s+\(cd dist && sha256sum -c last-1655-source\.tar\.gz\.sha256\)/);
  assert.match(primary.body, /--source-tarball dist\/last-1655-source\.tar\.gz \\\s+--out-dir "\$\{RUNNER_TEMP\}\/last-dist"/);
  assert.equal(primary.body.match(/--out-dir/g).length, 1);
  for (const asset of ["last-1655-source.tar.gz", "last-1655-source.tar.gz.sha256"]) {
    assert.ok(build.includes(`cmp dist/${asset} "\${RUNNER_TEMP}/last-dist/${asset}"`));
  }

  // Run the workflow's aggregate checksum command on a minimal release inventory.
  const dir = makeTempDir(t);
  const files = ["synten-test.tar.gz", "synten-test.zip", "axonflux-synten-test.tgz",
    "last-1655-source.tar.gz", "last-1655-source.tar.gz.sha256", "build-last.sh"];
  for (const file of files) fs.writeFileSync(path.join(dir, file), file);
  const line = stage.split("\n").find((s) => s.includes("> SHA256SUMS.txt"));
  assert.ok(line);
  const res = spawnSync("bash", ["-c", line], { cwd: dir, encoding: "utf8" });
  assert.equal(res.status, 0, res.stderr);
  const sums = fs.readFileSync(path.join(dir, "SHA256SUMS.txt"), "utf8").trim().split("\n");
  assert.deepEqual(sums.map((s) => s.split("  ")[1]).sort(), files.sort());
});

test("every npm attempt requires anonymous, matching source downloads for the exact GitHub tag", (t) => {
  const npm = extractWorkflowJobs(fs.readFileSync(RELEASE_YML, "utf8"))["publish-npm"];
  const steps = npm.split(/^      - name: /m);
  const gate = steps.findIndex((step) => step.includes("curl --disable"));
  assert.match(steps[gate - 1], /actions\/download-artifact@[\s\S]*needs\.stage\.outputs\.bundle_artifact/);
  assert.match(steps[gate], /TAG: \$\{\{ needs\.prepare\.outputs\.tag \}\}/);
  assert.match(steps[gate], /EXPECTED_SUMS_SHA256: \$\{\{ needs\.stage\.outputs\.sha256sums_digest \}\}/);
  assert.doesNotMatch(steps[gate], /if:|secrets\.|token|authorization/i);
  assert.match(steps[gate + 1], /NPM_BOOTSTRAP_TOKEN:[\s\S]*release-lib\.mjs publish-npm/);
  const [{ body }] = extractRunBodies(steps[gate]);

  const dir = makeTempDir(t);
  const assets = ["last-1655-source.tar.gz", "last-1655-source.tar.gz.sha256", "build-last.sh"];
  const sha = (value) => createHash("sha256").update(value).digest("hex");
  const records = [...assets, "synten-test.tgz"].map((file) => `${sha(file)}  ${file}\n`);
  const sums = records.join("");
  const manifest = path.join(dir, "dist", "SHA256SUMS.txt");
  const requests = path.join(dir, "requests");
  fs.mkdirSync(path.dirname(manifest));
  for (const file of assets) fs.writeFileSync(path.join(dir, file), file);
  fs.writeFileSync(path.join(dir, "curl"), `#!/bin/bash
set -eu
[[ -z "\${GH_TOKEN:-}\${GITHUB_TOKEN:-}\${NPM_BOOTSTRAP_TOKEN:-}\${ACTIONS_ID_TOKEN_REQUEST_TOKEN:-}" ]]
root="\${0%/*}"
printf '%s\\n' "$*" >> "$root/requests"
while [[ "$1" != --output ]]; do shift; done
file="$root/\${3##*/}"
[[ -f "$file" ]] || exit 22
cp "$file" "$2"
`, { mode: 0o755 });

  function run(text = sums, digest = sha(text)) {
    fs.writeFileSync(manifest, text);
    const result = spawnSync("bash", ["-c", body], {
      cwd: dir, encoding: "utf8",
      env: {
        PATH: `${dir}:${process.env.PATH}`, TMPDIR: dir,
        GITHUB_REPOSITORY: "owner/project", TAG: "v0.2.0-rc.1", EXPECTED_SUMS_SHA256: digest,
        GH_TOKEN: "fake", GITHUB_TOKEN: "fake", NPM_BOOTSTRAP_TOKEN: "fake", ACTIONS_ID_TOKEN_REQUEST_TOKEN: "fake",
      },
    });
    assert.equal(fs.readFileSync(manifest, "utf8"), text);
    return result;
  }

  assert.notEqual(run(sums, "").status, 0);
  assert.notEqual(run(sums, sha("wrong manifest")).status, 0);
  assert.notEqual(run(records.slice(1).join("")).status, 0);
  assert.notEqual(run(sums + records[0]).status, 0);
  assert.equal(fs.existsSync(requests), false);

  const ok = run();
  assert.equal(ok.status, 0, ok.stderr);
  const calls = fs.readFileSync(requests, "utf8").trim().split("\n");
  assert.deepEqual(calls.map((call) => call.split(" ").at(-1)),
    assets.map((file) => `https://github.com/owner/project/releases/download/v0.2.0-rc.1/${file}`));
  for (const call of calls) {
    assert.match(call, /^--disable --fail --location --silent --show-error --proto =https --proto-redir =https /);
    assert.match(call, /--max-time [1-9]\d* --retry [1-9]\d* --retry-all-errors --retry-max-time [1-9]\d* --output /);
  }

  // Retry with the same staged digest after a public asset changes or becomes inaccessible.
  for (const file of assets) {
    fs.writeFileSync(path.join(dir, file), "changed");
    assert.notEqual(run().status, 0, file);
    fs.writeFileSync(path.join(dir, file), file);
  }
  fs.rmSync(path.join(dir, assets[0]));
  assert.equal(run().status, 22);
});

test("ci.yml includes workflow_dispatch, Windows (stable), macos-latest, SYNTEN_REQUIRE_WIN32_RESOURCE, and Dependabot updates github-actions on dev", () => {
  const ciYaml = fs.readFileSync(CI_YML, "utf8");
  const ciJobs = extractWorkflowJobs(ciYaml);
  assert.match(ciYaml, /^\s+workflow_dispatch:/m);
  assert.match(ciYaml, /bump-version\.mjs --check/);
  assert.match(ciYaml, /name:\s*macOS \(stable\)\s+os:\s*macos-latest/);
  assert.match(ciYaml, /name:\s*Windows \(stable\)/);
  assert.match(ciYaml, /os:\s*windows-2025/);
  assert.match(ciJobs.check, /^\s+SYNTEN_REQUIRE_WIN32_RESOURCE:\s*"?1"?\s*$/m);
  assert.match(ciYaml, /if: runner\.os == 'Windows'\s+shell: bash\s+run: node --test --test-name-pattern='\^CLI launcher resolves bundled platform package' npm\/synten\/test\/launcher\.test\.mjs/);

  const releaseYaml = fs.readFileSync(RELEASE_YML, "utf8");
  const releaseJobs = extractWorkflowJobs(releaseYaml);
  assert.match(releaseJobs.build, /^\s+MACOSX_DEPLOYMENT_TARGET:\s*"11\.0"\s*$/m);
  assert.match(releaseJobs.build, /target:\s*aarch64-apple-darwin\s+os:\s*macos-latest/);

  const depYaml = fs.readFileSync(DEPENDABOT_YML, "utf8");
  assert.match(depYaml, /package-ecosystem:\s*"github-actions"/);
  assert.match(depYaml, /target-branch:\s*"dev"/);
});

test("all 5 npm platform READMEs document git Cargo install and GPLv3 Sections 5(a) and 6(d)", () => {
  assert.equal(PLATFORM_SLUGS.length, 5);
  for (const slug of PLATFORM_SLUGS) {
    const readme = fs.readFileSync(
      path.join(REPO_ROOT, "npm", "platforms", slug, "README.md"),
      "utf8",
    );
    assert.match(
      readme,
      /cargo install --git https:\/\/github\.com\/obenno\/synten\.git --locked/,
      `${slug} README must document git Cargo install`,
    );
    assert.doesNotMatch(
      readme,
      /\bcargo install synten\b/,
      `${slug} README must not reference unpublished crates.io install`,
    );
    assert.match(
      readme,
      /GPLv3 Sections 5\(a\) and 6\(d\)/,
      `${slug} README must cite GPLv3 Sections 5(a) and 6(d)`,
    );
  }
});

test("Linux npm platform manifests declare libc: [glibc]", () => {
  for (const slug of ["linux-x64", "linux-arm64"]) {
    const pkg = JSON.parse(
      fs.readFileSync(path.join(REPO_ROOT, "npm", "platforms", slug, "package.json"), "utf8"),
    );
    assert.deepEqual(pkg.libc, ["glibc"], `${slug} must restrict libc to glibc`);
  }
});

// ---------------------------------------------------------------------------
// 2. Release ref & channel routing tests (happy + adversarial)
// ---------------------------------------------------------------------------

test("parseReleaseRef routes stable, rc, beta, and alpha tags deterministically", () => {
  const stable = parseReleaseRef({
    ref: "refs/tags/v0.2.0",
    eventName: "push",
  });
  assert.equal(stable.version, "0.2.0");
  assert.equal(stable.tag, "v0.2.0");
  assert.equal(stable.channel, "stable");
  assert.equal(stable.isPrerelease, false);
  assert.equal(stable.makeLatest, true);
  assert.equal(stable.npmTag, "latest");
  assert.equal(stable.shouldPublish, true);
  assert.equal(stable.shouldPublishNpm, true);

  const rc = parseReleaseRef({
    ref: "refs/tags/v0.2.0-rc.1",
    eventName: "push",
  });
  assert.equal(rc.channel, "rc");
  assert.equal(rc.isPrerelease, true);
  assert.equal(rc.makeLatest, false);
  assert.equal(rc.npmTag, "next");
  assert.equal(rc.shouldPublish, true);

  const beta = parseReleaseRef({
    ref: "refs/tags/v0.2.0-beta.3",
    eventName: "push",
  });
  assert.equal(beta.channel, "beta");
  assert.equal(beta.npmTag, "beta");
  assert.equal(beta.isPrerelease, true);
  assert.equal(beta.makeLatest, false);

  const alpha = parseReleaseRef({
    ref: "refs/tags/v0.2.0-alpha.1",
    eventName: "push",
    inputSkipNpm: true,
  });
  assert.equal(alpha.channel, "alpha");
  assert.equal(alpha.npmTag, "alpha");
  assert.equal(alpha.shouldPublish, true);
  assert.equal(alpha.shouldPublishNpm, false);
});

test("parseReleaseRef supports dry-run workflow_dispatch and rejects adversarial refs/inputs", () => {
  const dry = parseReleaseRef({
    ref: "refs/heads/dev",
    eventName: "workflow_dispatch",
    inputDryRun: true,
    repoVersion: "0.1.0",
  });
  assert.equal(dry.version, "0.1.0");
  assert.equal(dry.shouldPublish, false);
  assert.equal(dry.shouldPublishNpm, false);
  assert.equal(dry.enforceSsot, true);

  const tag = { ref: "refs/tags/v0.2.0", eventName: "workflow_dispatch" };
  const rehearsal = parseReleaseRef({ ...tag, inputDryRun: true });
  assert.equal(rehearsal.shouldPublish, false);
  assert.equal(rehearsal.shouldPublishNpm, false);
  const githubOnly = parseReleaseRef({ ...tag, inputDryRun: false, inputSkipNpm: true });
  assert.equal(githubOnly.shouldPublish, true);
  assert.equal(githubOnly.shouldPublishNpm, false);

  // Case-sensitive tag rejection (GitHub Actions == is case-insensitive!)
  assert.throws(
    () => parseReleaseRef({ ref: "refs/tags/V0.2.0", eventName: "push" }),
    /lowercase refs\/tags\/v/,
  );

  // Reject non-dry-run dispatch on branch refs
  assert.throws(
    () =>
      parseReleaseRef({
        ref: "refs/heads/main",
        eventName: "workflow_dispatch",
        inputDryRun: false,
        repoVersion: "0.1.0",
      }),
    /Refusing non-dry-run release from non-tag ref/,
  );

  // Reject unsupported prerelease channels and malformed versions
  for (const badTag of [
    "refs/tags/v0.2.0-foo.1",
    "refs/tags/v01.2.0",
    "refs/tags/v0.2.0-rc.01",
    "refs/tags/v0.2.0+build1",
  ]) {
    assert.throws(() => parseReleaseRef({ ref: badTag, eventName: "push" }));
  }

  // Reject conflicting inputVersion on tag dispatch
  assert.throws(
    () =>
      parseReleaseRef({
        ref: "refs/tags/v0.2.0",
        eventName: "workflow_dispatch",
        inputDryRun: true,
        inputVersion: "0.3.0",
      }),
    /conflicts with tag/,
  );
});

// ---------------------------------------------------------------------------
// 3. Version SSOT & bump-version.mjs tests
// ---------------------------------------------------------------------------

test("repository currently satisfies Version SSOT and bump-version.mjs --check passes", () => {
  const ver = readCargoVersion(path.join(REPO_ROOT, "Cargo.toml"));
  parseSemver(ver);
  assert.equal(verifyVersionSsot(REPO_ROOT, ver).ok, true);

  const res = spawnSync(
    process.execPath,
    [path.join(REPO_ROOT, "scripts", "bump-version.mjs"), "--check"],
    { encoding: "utf8" },
  );
  assert.equal(res.status, 0, res.stderr);
  assert.match(res.stdout, /Version SSOT OK/);
});

test("bumpRepoVersion updates all tracked manifests in lockstep and detects drift", (t) => {
  const dir = makeTempDir(t);
  stageManifestRepo(dir);
  bumpRepoVersion(dir, "0.1.0");

  // --dry-run does not mutate files
  const dry = bumpRepoVersion(dir, "0.2.0-rc.1", { dryRun: true });
  assert.equal(dry.changed.length, 9);
  assert.equal(verifyVersionSsot(dir, "0.1.0").ok, true);

  // Real bump updates Cargo.toml, Cargo.lock, npm/synten, all 5 platform packages, and website/package.json
  const applied = bumpRepoVersion(dir, "0.2.0-rc.1");
  assert.deepEqual(applied.changed, dry.changed);
  assert.equal(applied.version, "0.2.0-rc.1");
  assert.equal(applied.channel, "rc");
  assert.equal(verifyVersionSsot(dir, "0.2.0-rc.1").ok, true);

  // Mutating a single optionalDependency breaks SSOT with clear diagnostics
  const mainPath = path.join(dir, "npm", "synten", "package.json");
  const mainPkg = JSON.parse(fs.readFileSync(mainPath, "utf8"));
  mainPkg.optionalDependencies["@axonflux/synten-darwin-arm64"] = "0.1.0";
  fs.writeFileSync(mainPath, JSON.stringify(mainPkg, null, 2) + "\n");
  assert.throws(
    () => verifyVersionSsot(dir, "0.2.0-rc.1"),
    /optionalDependencies\.@axonflux\/synten-darwin-arm64/,
  );
});

// ---------------------------------------------------------------------------
// 4. npm monotonicity & SemVer comparator tests
// ---------------------------------------------------------------------------

test("npmTarballFilename matches npm pack naming for scoped and unscoped packages", () => {
  assert.equal(npmTarballFilename("@axonflux/synten", "0.2.0"), "axonflux-synten-0.2.0.tgz");
  assert.equal(
    npmTarballFilename("@axonflux/synten-win32-x64", "0.2.0-rc.1"),
    "axonflux-synten-win32-x64-0.2.0-rc.1.tgz",
  );
  assert.equal(NPM_LAUNCHER_PACKAGE, "@axonflux/synten");
});

test("checkNpmMonotonicity allows new/newer versions and blocks duplicates or stable downgrades", () => {
  assert.equal(compareSemver("0.2.0", "0.2.0-rc.1"), 1);
  assert.equal(compareSemver("0.2.0-rc.2", "0.2.0-rc.10"), -1);

  // Brand-new unpublished package
  assert.equal(
    checkNpmMonotonicity({
      packageName: "@axonflux/synten",
      version: "0.1.0",
      channel: "stable",
      publishedVersions: [],
    }).ok,
    true,
  );

  // Stable newer than existing stable & rc
  assert.equal(
    checkNpmMonotonicity({
      packageName: "@axonflux/synten",
      version: "0.2.0",
      channel: "stable",
      publishedVersions: ["0.1.0", "0.2.0-rc.1"],
    }).ok,
    true,
  );

  // Duplicate version rejected
  assert.throws(
    () =>
      checkNpmMonotonicity({
        packageName: "@axonflux/synten",
        version: "0.1.0",
        channel: "stable",
        publishedVersions: ["0.1.0"],
      }),
    /already published/,
  );

  // Stable downgrade rejected
  assert.throws(
    () =>
      checkNpmMonotonicity({
        packageName: "@axonflux/synten",
        version: "0.1.5",
        channel: "stable",
        publishedVersions: ["0.1.0", "0.2.0"],
      }),
    /strictly newer than published stable "0\.2\.0"/,
  );
});

// Run the actual release CLI with only fixture executables on PATH. A regression
// in visibility polling must fail quickly, without ever reaching a real registry.
function stageNpmRelease(t, version, npmStub) {
  const dir = makeTempDir(t);
  stageManifestRepo(dir);
  bumpRepoVersion(dir, version);
  const bin = path.join(dir, "scripts", "release");
  const cli = path.join(bin, "release-lib.mjs");
  fs.mkdirSync(bin, { recursive: true });
  fs.copyFileSync(path.join(REPO_ROOT, "scripts/release/release-lib.mjs"), cli);
  fs.writeFileSync(path.join(bin, "npm"), `#!/bin/bash\nset -eu\n${npmStub}`, { mode: 0o755 });
  const run = (args, env = {}) => spawnSync(process.execPath, [cli, ...args], {
    cwd: dir, encoding: "utf8", timeout: 4000,
    env: {
      PATH: bin, VERSION: version, GITHUB_EVENT_NAME: "push",
      GITHUB_REF: `refs/tags/v${version}`, GITHUB_SHA: "fixture", ...env,
    },
  });
  return { dir, bin, run };
}

test("prerelease-only npm packages: prepare detects Windows duplicates, first publish is visible and retry skips all", (t) => {
  const version = "0.2.0-rc.1";
  const { dir, bin, run } = stageNpmRelease(t, version, `
if [[ $1 == publish ]]; then
  stem=\${2#./}
  stem=\${stem%-$VERSION.tgz}
  pkg="@\${stem%%-*}/\${stem#*-}"
  [[ $5 == --tag && $6 == next && ! -f $stem.published ]]
  echo "$pkg" >> publishes
  : > "$stem.published"
  exit 0
fi
[[ $1 == view && $4 == --json && $5 == --prefer-online ]]
[[ $2 == @*/*@* ]] || exit 0  # no latest: bare npm view succeeds with empty stdout
name=\${2%@*}
stem=\${name#@}
stem=\${stem/\\//-}
if [[ $2 != "$name@$VERSION" || ! -f $stem.published ]]; then
  echo E404 >&2
  exit 1
fi
case "$3" in
  version) printf '"%s"\\n' "$VERSION" ;;
  dist-tags) echo "$TAGS" ;;
  *) exit 2 ;;
esac
`);
  const sha256sum = spawnSync("sh", ["-c", "command -v sha256sum"], { encoding: "utf8" });
  assert.equal(sha256sum.status, 0, sha256sum.stderr);
  fs.symlinkSync(sha256sum.stdout.trim(), path.join(bin, "sha256sum"));
  const sums = ALL_NPM_PACKAGES.map((name) => {
    const file = npmTarballFilename(name, version);
    fs.writeFileSync(path.join(dir, file), name);
    return `${createHash("sha256").update(name).digest("hex")}  ${file}\n`;
  }).join("");
  fs.writeFileSync(path.join(dir, "SHA256SUMS.txt"), sums);

  const ready = run(["prepare"]);
  assert.equal(ready.status, 0, ready.stderr);
  const windows = path.join(dir, "axonflux-synten-win32-x64.published");
  fs.writeFileSync(windows, "");
  const duplicate = run(["prepare"]);
  assert.equal(duplicate.status, 1);
  assert.match(duplicate.stderr, /@axonflux\/synten-win32-x64@0\.2\.0-rc\.1" is already published/);
  fs.unlinkSync(windows);

  const publish = (tags = { next: version }) => run([
    "publish-npm", "--dist-dir", dir, "--version", version, "--channel", "rc", "--npm-tag", "next",
  ], { TAGS: JSON.stringify(tags) });
  const first = publish();
  assert.equal(first.status, 0, first.stderr);
  assert.match(first.stdout, /Confirmed @axonflux\/synten-win32-x64@0\.2\.0-rc\.1 is visible on npm \(attempt 1\/[\s\S]*Publishing @axonflux\/synten@/);
  const retry = publish();
  assert.equal(retry.status, 0, retry.stderr);
  assert.match(retry.stdout, /Skipping @axonflux\/synten-win32-x64@0\.2\.0-rc\.1/);
  const wrongTag = publish({ beta: version });
  assert.equal(wrongTag.status, 1);
  assert.match(wrongTag.stderr, /dist-tag "next"/);
  const overwritten = publish({ next: version, latest: version });
  assert.equal(overwritten.status, 1);
  assert.match(overwritten.stderr, /overwrote "latest"/);
  assert.deepEqual(fs.readFileSync(path.join(dir, "publishes"), "utf8").trim().split("\n"), ALL_NPM_PACKAGES);
});

test("stable prepare checks all stable versions even when the candidate is unpublished and propagates npm errors", (t) => {
  const { bin, run } = stageNpmRelease(t, "0.2.0", `
if [[ $ERROR ]]; then echo "$ERROR" >&2; exit 1; fi
if [[ $2 == *@">=0.0.0" && $3 == version ]]; then
  echo '["0.1.0","0.3.0"]'
else
  echo E404 >&2
  exit 1
fi
`);
  fs.writeFileSync(path.join(bin, "git"), '#!/bin/bash\n[[ $1 == fetch || $1 == merge-base ]]\n', { mode: 0o755 });
  const downgrade = run(["prepare"], { ERROR: "" });
  assert.equal(downgrade.status, 1);
  assert.match(downgrade.stderr, /strictly newer than published stable "0\.3\.0"/);
  const failure = run(["prepare"], { ERROR: "E503" });
  assert.equal(failure.status, 1);
  assert.match(failure.stderr, /Failed to query npm versions.*E503/);
});

// ---------------------------------------------------------------------------
// 5. Binary header & Linux ELF portability validator tests
// ---------------------------------------------------------------------------

function makeValidElfHeader(machine) {
  const buf = Buffer.alloc(64, 0);
  buf[0] = 0x7f;
  buf[1] = 0x45; // E
  buf[2] = 0x4c; // L
  buf[3] = 0x46; // F
  buf[4] = 2; // 64-bit
  buf[5] = 1; // little-endian
  buf.writeUInt16LE(machine, 18);
  return buf;
}

function makeValidMachoHeader(cputype, filetype = 2) {
  const buf = Buffer.alloc(64, 0);
  buf.writeUInt32LE(0xfeedfacf, 0); // MH_MAGIC_64
  buf.writeUInt32LE(cputype, 4);
  buf.writeUInt32LE(filetype, 12);
  return buf;
}

test("verifyBinaryHeaderBuffer accepts exact ELF/Mach-O headers and rejects mutated CPU architectures", () => {
  // Valid headers accepted
  assert.equal(
    verifyBinaryHeaderBuffer(makeValidElfHeader(62), "x86_64-unknown-linux-gnu").machine,
    62,
  );
  assert.equal(
    verifyBinaryHeaderBuffer(makeValidElfHeader(183), "aarch64-unknown-linux-gnu").machine,
    183,
  );
  assert.equal(
    verifyBinaryHeaderBuffer(makeValidMachoHeader(0x01000007), "x86_64-apple-darwin").cputype,
    0x01000007,
  );
  assert.equal(
    verifyBinaryHeaderBuffer(makeValidMachoHeader(0x0100000c), "aarch64-apple-darwin").cputype,
    0x0100000c,
  );

  // Mutate ONLY CPU field on an otherwise valid header -> must reject!
  assert.throws(
    () => verifyBinaryHeaderBuffer(makeValidElfHeader(183), "x86_64-unknown-linux-gnu"),
    /e_machine mismatch/,
  );
  assert.throws(
    () => verifyBinaryHeaderBuffer(makeValidElfHeader(62), "aarch64-unknown-linux-gnu"),
    /e_machine mismatch/,
  );
  assert.throws(
    () => verifyBinaryHeaderBuffer(makeValidMachoHeader(0x0100000c), "x86_64-apple-darwin"),
    /cputype mismatch/,
  );
  assert.throws(
    () => verifyBinaryHeaderBuffer(makeValidMachoHeader(0x01000007), "aarch64-apple-darwin"),
    /cputype mismatch/,
  );

  // Reject dylib instead of MH_EXECUTE
  assert.throws(
    () => verifyBinaryHeaderBuffer(makeValidMachoHeader(0x0100000c, 6), "aarch64-apple-darwin"),
    /MH_EXECUTE/,
  );
});

function makeValidPeHeader(
  machine = 0x8664,
  optionalMagic = 0x020b,
  characteristics = 0x0022,
  sizeOfOptionalHeader = 0x00f0,
) {
  const buf = Buffer.alloc(256, 0);
  buf[0] = 0x4d; // M
  buf[1] = 0x5a; // Z
  const peOffset = 0x80;
  buf.writeUInt32LE(peOffset, 0x3c);
  buf[peOffset] = 0x50; // P
  buf[peOffset + 1] = 0x45; // E
  buf[peOffset + 2] = 0x00;
  buf[peOffset + 3] = 0x00;
  buf.writeUInt16LE(machine, peOffset + 4);
  buf.writeUInt16LE(sizeOfOptionalHeader, peOffset + 20);
  buf.writeUInt16LE(characteristics, peOffset + 22);
  buf.writeUInt16LE(optionalMagic, peOffset + 24);
  return buf;
}

test("verifyBinaryHeaderBuffer accepts PE32+ x86_64 executables and rejects mutated headers", () => {
  const ok = verifyBinaryHeaderBuffer(makeValidPeHeader(), "x86_64-pc-windows-msvc");
  assert.equal(ok.format, "pe");
  assert.equal(ok.machine, 0x8664);

  // Reject wrong CPU machine (ARM64 0xaa64 on x64 target)
  assert.throws(
    () => verifyBinaryHeaderBuffer(makeValidPeHeader(0xaa64), "x86_64-pc-windows-msvc"),
    /PE COFF machine mismatch/,
  );
  // Reject PE32 (32-bit 0x010b) instead of PE32+ (64-bit 0x020b)
  assert.throws(
    () => verifyBinaryHeaderBuffer(makeValidPeHeader(0x8664, 0x010b), "x86_64-pc-windows-msvc"),
    /PE32\+/,
  );
  // Reject DLL image (IMAGE_FILE_DLL = 0x2000)
  assert.throws(
    () => verifyBinaryHeaderBuffer(makeValidPeHeader(0x8664, 0x020b, 0x2002), "x86_64-pc-windows-msvc"),
    /not DLL/,
  );
  // Reject missing/truncated optional header (SizeOfOptionalHeader < 2)
  assert.throws(
    () => verifyBinaryHeaderBuffer(makeValidPeHeader(0x8664, 0x020b, 0x0022, 0), "x86_64-pc-windows-msvc"),
    /SizeOfOptionalHeader/,
  );
});

test("verify-binaries extracts Windows zip, checks >1 MiB objdump output and rejects failed dumps and malformed zip", (t) => {
  const dir = makeTempDir(t);
  const bin = path.join(dir, "bundle", "bin");
  fs.mkdirSync(bin, { recursive: true });
  for (const name of ["synten.exe", "lastdb.exe", "lastal.exe"]) {
    fs.writeFileSync(path.join(bin, name), makeValidPeHeader());
  }
  const zip = spawnSync("python3", ["-m", "zipfile", "-c", "bundle.zip", "bundle"], { cwd: dir, encoding: "utf8" });
  assert.equal(zip.status, 0, zip.stderr);
  fs.writeFileSync(path.join(dir, "objdump"), `#!/usr/bin/env node
process.stdout.write("x".repeat(1100000) + "\\r\\n\\tDLL Name: KERNEL32.dll\\r\\n");
process.exitCode = Number(process.env.DUMP_STATUS);
`, { mode: 0o755 });
  const run = (status) => spawnSync(process.execPath, [
    path.join(REPO_ROOT, "scripts/release/release-lib.mjs"), "verify-binaries",
    "--target", "x86_64-pc-windows-msvc", "--archive", "bundle.zip",
  ], { cwd: dir, encoding: "utf8", env: { ...process.env, PATH: `${dir}:${process.env.PATH}`, DUMP_STATUS: status } });
  const ok = run("0");
  assert.equal(ok.status, 0, ok.stderr);
  assert.match(ok.stdout, /PE DLL import portability OK bin\/lastal\.exe/);
  const failed = run("1");
  assert.notEqual(failed.status, 0);
  assert.match(failed.stderr, /objdump -p failed/);
  fs.writeFileSync(path.join(dir, "bundle.zip"), "PK\x03\x04truncated");
  const malformed = run("0");
  assert.notEqual(malformed.status, 0);
  assert.match(malformed.stderr, /Failed to extract bundle\.zip:[\s\S]*BadZipFile/);
});

test("verifyWindowsPeImports allows built-in Windows OS/UCRT DLLs and rejects non-system DLLs", () => {
  const cleanObjdump = `
The Import Tables (interpreted .idata section contents)
	DLL Name: KERNEL32.dll
	DLL Name: ntdll.dll
	DLL Name: bcryptprimitives.dll
	DLL Name: api-ms-win-crt-runtime-l1-1-0.dll
	DLL Name: api-ms-win-crt-heap-l1-1-0.dll
`;
  const ok = verifyWindowsPeImports(cleanObjdump, "bin/lastal.exe");
  assert.equal(ok.ok, true);
  assert.equal(ok.dlls.length, 5);

  const mixed = (line) => `DLL Name: ntdll.dll\r\n\t${line}\r\nDLL Name: KERNEL32.dll\r\n`;
  for (const contract of [
    "conio", "convert", "environment", "filesystem", "heap", "locale", "math", "multibyte",
    "private", "process", "runtime", "stdio", "string", "time", "utility",
  ]) {
    assert.ok(verifyWindowsPeImports(mixed(`DLL Name: API-MS-WIN-CRT-${contract}-L1-1-0.DLL`)).ok);
  }
  assert.ok(verifyWindowsPeImports(mixed("DLL Name: api-ms-win-core-synch-l1-2-0.dll")).ok);
  assert.ok(verifyWindowsPeImports(mixed("DLL Name: API-MS-WIN-CORE-PATH-L1-1-0.DLL")).ok);
  assert.equal(verifyWindowsPeImports(mixed("DLL Name: bcryptprimitives.dll")).dlls.length, 3);
  assert.throws(() => verifyWindowsPeImports(mixed("DLL Name: third party.dll")), /third party\.dll/);
  for (const line of ["DLL Name:", "DLL Name:  ", "DLL Name missing.dll", "DLL Name:kernel32.dll", "DLL Name: ntdll.dll\rjunk"]) {
    assert.throws(() => verifyWindowsPeImports(mixed(line)), /malformed DLL Name/);
  }

  for (const badDll of [
    "api-ms-win-crt-unknown-l1-1-0.dll",
    "api-ms-win-core-unknown-l1-1-0.dll",
    "api-ms-win-crt-runtime-l1-1-1.dll",
    "api-ms-win-core-path-l1-2-0.dll",
    "libstdc++-6.dll",
    "libgcc_s_seh-1.dll",
    "libwinpthread-1.dll",
    "zlib1.dll",
    "VCRUNTIME140.dll",
    "cygwin1.dll",
    "msys-2.0.dll",
  ]) {
    assert.throws(
      () =>
        verifyWindowsPeImports(
          `${cleanObjdump}\tDLL Name: ${badDll}\n`,
          "bin/lastal.exe",
        ),
      /forbidden non-system Windows DLL/,
    );
  }

  // Fail-closed when no DLL imports are listed
  assert.throws(
    () => verifyWindowsPeImports("No import table here\n", "bin/synten.exe"),
    /no DLL Name imports found/,
  );
});

test("verifyLinuxElfPortability enforces glibc floor and rejects RPATH/RUNPATH/GLIBC_PRIVATE", () => {
  const cleanReadelf = `
Dynamic section at offset 0x1000 contains 5 entries:
  0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]
  0x0000000000000001 (NEEDED)             Shared library: [libm.so.6]

Version needs section '.gnu.version_r' contains 1 entry:
  0x0010:   Name: GLIBC_2.2.5  Flags: none  Version: 2
  0x0020:   Name: GLIBC_2.17   Flags: none  Version: 3
  0x0030:   Name: GLIBC_2.34   Flags: none  Version: 4
`;
  const ok = verifyLinuxElfPortability(cleanReadelf, "2.35", "bin/synten");
  assert.equal(ok.maxFound, "2.34");

  assert.throws(
    () =>
      verifyLinuxElfPortability(
        `${cleanReadelf}\n  0x0040:   Name: GLIBC_2.39   Flags: none  Version: 5\n`,
        "2.35",
      ),
    /GLIBC 2\.39 exceeding max floor 2\.35/,
  );

  assert.throws(
    () =>
      verifyLinuxElfPortability(
        `${cleanReadelf}\n  0x000000000000001d (RUNPATH) Library runpath: [/home/dev/.pixi/lib]\n`,
        "2.35",
      ),
    /RPATH\/RUNPATH/,
  );

  assert.throws(
    () =>
      verifyLinuxElfPortability(
        `${cleanReadelf}\n  0x0040:   Name: GLIBC_PRIVATE Flags: none Version: 6\n`,
        "2.35",
      ),
    /GLIBC_PRIVATE/,
  );

  // Fail-closed when no GLIBC_* symbols appear
  assert.throws(
    () => verifyLinuxElfPortability("Dynamic section: (NEEDED) [libc.so.6]\n", "2.35"),
    /no GLIBC_\* version symbols/,
  );
});

// ---------------------------------------------------------------------------
// 6. Zero-GPL Cargo crate compliance check
// ---------------------------------------------------------------------------

test("verifyCrateFileList accepts pure-Rust crate inventory and blocks GPL/bundle files", () => {
  const ok = verifyCrateFileList(
    "Cargo.toml\nLICENSE-MIT\nLICENSE-APACHE\nNOTICE\nREADME.md\nsrc/main.rs\nsrc/lib.rs\n",
  );
  assert.equal(ok.ok, true);
  assert.equal(ok.count, 7);

  for (const bad of [
    "COPYING.GPL-3.0",
    "bin/lastdb",
    "bin/lastal",
    "npm/synten/package.json",
    "scripts/build-last.sh",
    "last-1655-source.tar.gz",
  ]) {
    assert.throws(
      () => verifyCrateFileList(`Cargo.toml\nsrc/main.rs\n${bad}\n`),
      /forbidden\/non-crate files/,
    );
  }
});
