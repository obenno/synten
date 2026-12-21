#!/usr/bin/env node
"use strict";

const { spawn } = require("node:child_process");
const {
  resolveSynten,
  buildChildEnv,
  exitCodeFromSpawnResult,
} = require("../lib/resolve.js");

let resolved;
try {
  resolved = resolveSynten({
    selfPath: __filename,
  });
} catch (err) {
  process.stderr.write(`${err && err.message ? err.message : String(err)}\n`);
  process.exit(1);
}

const childEnv = buildChildEnv(process.env, resolved.bundledLastDir);
const child = spawn(resolved.binaryPath, process.argv.slice(2), {
  stdio: "inherit",
  env: childEnv,
});

const forwardedSignals = ["SIGINT", "SIGTERM"];
const signalHandlers = new Map();

for (const sig of forwardedSignals) {
  const handler = () => {
    if (child.exitCode === null && child.signalCode === null) {
      try {
        child.kill(sig);
      } catch {
        // Child may already have exited.
      }
    }
  };
  signalHandlers.set(sig, handler);
  process.on(sig, handler);
}

function cleanupSignals() {
  for (const [sig, handler] of signalHandlers.entries()) {
    process.removeListener(sig, handler);
  }
}

child.on("error", (err) => {
  cleanupSignals();
  process.stderr.write(
    `synten: failed to launch native binary "${resolved.binaryPath}": ${err.message}\n`,
  );
  process.exit(1);
});

child.on("exit", (code, signal) => {
  cleanupSignals();
  process.exit(exitCodeFromSpawnResult({ status: code, signal }));
});
