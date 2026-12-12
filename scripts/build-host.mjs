#!/usr/bin/env node
// Build verter_napi and verter_lsp under the same explicit target and
// profile. Developer builds run the NAPI packaging command separately.
// In PR CI, --single-pass lets NAPI drive Cargo for both packages so
// packaging cannot trigger a second build with a narrower feature set.
//
// Usage: node scripts/build-host.mjs [--profile <name>] [--single-pass]
// Default profile: artifact-dev — the host developer artifact profile both
// NAPI and the LSP share (see Cargo.toml's `[profile.artifact-dev]`).

import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { resolveHostTarget } from "./host-target.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..");
const NATIVE_DIR = path.join(REPO_ROOT, "packages", "native");

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { stdio: "inherit", cwd: REPO_ROOT, ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
}

function parseArgs(argv) {
  let profile = "artifact-dev";
  let singlePass = false;
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--profile") {
      profile = argv[i + 1];
      i++;
    } else if (argv[i] === "--single-pass") {
      singlePass = true;
    }
  }
  if (!profile) {
    throw new Error("--profile requires a value");
  }
  return { profile, singlePass };
}

const { profile, singlePass } = parseArgs(process.argv.slice(2));
const target = resolveHostTarget();
const packages = ["-p", "verter_napi", "-p", "verter_lsp"];

process.stdout.write(`[build-host] target=${target} profile=${profile}\n`);

if (!singlePass) {
  run("cargo", ["build", ...packages, "--target", target, "--profile", profile]);
}

// NAPI sets up the type-definition output before invoking Cargo. In
// single-pass mode pnpm consumes the first "--" and NAPI consumes the
// second, forwarding both -p arguments to Cargo. Without the first "--",
// NAPI would interpret -p as its own addon selection.
run("node", [path.join(NATIVE_DIR, "scripts", "clean-dist.mjs")]);
// `shell: true` — on Windows `pnpm` resolves to the `pnpm.cmd` shim, and
// Node's `spawn(..., { shell: false })` (the default) cannot launch a
// `.cmd`/`.bat` shim directly; see scripts/run-cached.mjs's identical
// rationale. POSIX dispatches through `/bin/sh -c` unaffected.
run(
  "pnpm",
  [
    "exec",
    ...(singlePass ? ["--"] : []),
    "napi",
    "build",
    "-o",
    "dist",
    "--dts",
    "napi.generated.d.ts",
    "--platform",
    "--target",
    target,
    "--profile",
    profile,
    "--manifest-path",
    path.join("..", "..", "crates", "verter_napi", "Cargo.toml"),
    ...(singlePass ? ["--", ...packages] : []),
  ],
  { cwd: NATIVE_DIR, shell: true },
);
run("pnpm", ["--filter", "@verter/native", "run", "build:types"], { shell: true });
run("node", [path.join(NATIVE_DIR, "scripts", "copy-windows-artefact.mjs")]);

process.stdout.write(
  `[build-host] LSP binary: target/${target}/${profile}/verter-lsp${
    process.platform === "win32" ? ".exe" : ""
  }\n`,
);
