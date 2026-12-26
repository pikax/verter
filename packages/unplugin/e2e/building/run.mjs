#!/usr/bin/env node
// Builds what the fixtures under `examples/building` need from this checkout
// (the native binding, `verter-tsc` and this package) and runs their tests.
//
// Usage: node packages/unplugin/e2e/building/run.mjs [vitest options]
// Every argument goes to Vitest. `--config <file>` runs another of this
// package's suites against the same build.

import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const packageRoot = fileURLToPath(new URL("../..", import.meta.url));
const repository = path.resolve(packageRoot, "../..");

function run(command, args, cwd = repository) {
  // `pnpm` is a `.cmd` shim on Windows, which only a shell can start.
  const shell = command === "pnpm" && process.platform === "win32";
  const { error, status } = spawnSync(command, args, { cwd, stdio: "inherit", shell });
  if (error) throw error;
  if (status !== 0) process.exit(status ?? 1);
}

run("pnpm", ["--filter", "@verter/native", "run", "build:debug"]);
run("cargo", ["build", "-p", "verter_tsc"]);
run("pnpm", ["--filter", "@verter/language-shared", "run", "build"]);
run("pnpm", ["--filter", "@verter/unplugin", "run", "build"]);

const args = process.argv.slice(2);
if (!args.some((arg) => arg === "--config" || arg.startsWith("--config="))) {
  args.unshift("--config", "e2e/building/vitest.config.mts");
}
run(process.execPath, ["node_modules/vitest/vitest.mjs", "run", ...args], packageRoot);
