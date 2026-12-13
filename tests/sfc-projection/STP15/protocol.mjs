/**
 * STP15 Live template read/write views and actual usage accounting protocol.
 *
 * Structural inventory (files, manifest rows) plus fresh physical proof:
 * the owning Rust suites compile the crate and execute over real setup
 * bytes and admitted carrier blocks per mandatory case — unwrapped
 * top-level ref reads, getter-only/readonly write refusals,
 * setter-domain writes, real usage accounting without synthetic reads,
 * and live views without immutable snapshots.
 */

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { NODE_MANDATORY_CASES } from "../../../scripts/sfc-projection/node-mandatory-cases.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "../../..");
const BINDING_VIEWS_RS = "crates/verter_compiler/src/ide/vue_projection/binding_views.rs";
const BACKEND_RS = "crates/verter_compiler/src/framework_common/vue_projection_backend.rs";

export const STP15_MANDATORY_CASES = Object.freeze([
  "STP15-read-ref",
  "STP15-readonly-write",
  "STP15-setter-domain",
  "STP15-unused",
  "STP15-mutation",
]);

export const ACCEPTED_PRODUCTS = Object.freeze([
  "TemplateReadView",
  "TemplateWriteTarget",
  "BindingUsageSet",
]);

const RUST_CASES = Object.freeze({
  "STP15-read-ref": [
    "stp15_read_ref_unwraps_top_level_ref_only",
    "stp15_whole_torefs_result_reads_directly",
  ],
  "STP15-readonly-write": [
    "stp15_readonly_write_rejects_getter_computed_and_readonly_prop",
    "stp15_const_plain_bindings_refuse_template_writes",
  ],
  "STP15-setter-domain": ["stp15_setter_domain_uses_declared_setter_type"],
  "STP15-unused": [
    "stp15_unused_reports_only_authored_references",
    "stp15_usage_collects_authored_region_references",
  ],
  "STP15-mutation": ["stp15_mutation_uses_live_views_without_snapshots"],
});

function err(caseId, code, message) {
  return { caseId, code, message };
}

export function validateStp15Products({ repoRoot = REPO_ROOT } = {}) {
  // Structural inventory only: every behavior claim below is proven by
  // the fresh `cargo test` run in assertRustCases, never by matching
  // source text.
  const errors = [];
  for (const rel of [
    BINDING_VIEWS_RS,
    BACKEND_RS,
    "tests/sfc-projection/STP15/manifest.json",
    "tests/sfc-projection/STP15/probes/positive.ts",
    "tests/sfc-projection/STP15/probes/negative.ts",
    "tests/sfc-projection/STP15/probes/components/Counter.vue.d.ts",
  ]) {
    if (!fs.existsSync(path.join(repoRoot, rel))) {
      errors.push(err("STP15-read-ref", "removed-fixture", `missing ${rel}`));
    }
  }
  const manifestAbs = path.join(repoRoot, "tests/sfc-projection/STP15/manifest.json");
  if (fs.existsSync(manifestAbs)) {
    let manifest = null;
    try {
      manifest = JSON.parse(fs.readFileSync(manifestAbs, "utf8"));
    } catch {
      errors.push(err("STP15-read-ref", "removed-fixture", "manifest.json is not valid JSON"));
    }
    if (manifest !== null) {
      const mandatoryCases = Array.isArray(manifest.mandatoryCases) ? manifest.mandatoryCases : [];
      const products = Array.isArray(manifest.products) ? manifest.products : [];
      for (const id of STP15_MANDATORY_CASES) {
        if (!mandatoryCases.includes(id)) {
          errors.push(err(id, "unknown-row", `manifest is missing mandatory case ${id}`));
        }
      }
      for (const product of ACCEPTED_PRODUCTS) {
        if (!products.includes(product)) {
          errors.push(
            err("STP15-read-ref", "removed-fixture", `manifest is missing product ${product}`),
          );
        }
      }
    }
  }
  return errors;
}

export function runRustCases(repoRoot = REPO_ROOT) {
  // Both runs compile the owning crate (physical syntactic proof) and
  // execute the binding-views suites: unit facts plus the production
  // `binding_views` path over real admitted `.vue` carrier bytes. Each
  // lane keeps its own result so a zero-test lane cannot hide behind the
  // other lane's passes.
  const invocations = [
    ["test", "-p", "verter_compiler", "--lib", "ide::vue_projection::binding_views"],
    [
      "test",
      "-p",
      "verter_compiler",
      "--test",
      "main",
      "binding_views_reads_admitted_carrier_blocks",
    ],
  ];
  const lanes = invocations.map((args) => {
    const result = spawnSync("cargo", [...args, "--", "--test-threads=1"], {
      cwd: repoRoot,
      encoding: "utf8",
      windowsHide: true,
      timeout: 300000,
      env: process.env,
    });
    return {
      status: result.status,
      error: result.error,
      stdout: `${result.stdout || ""}${result.stderr || ""}`,
    };
  });
  return {
    status: lanes.every((lane) => lane.status === 0) ? 0 : 1,
    error: lanes.find((lane) => lane.error)?.error,
    stdout: lanes.map((lane) => lane.stdout).join("\n"),
    lanes,
  };
}

function testPassed(output, name) {
  return output.includes(`${name} ... ok`) && !output.includes(`${name} ... FAILED`);
}

export function assertRustCases(run) {
  const errors = [];
  if (run.error) {
    return STP15_MANDATORY_CASES.map((id) => err(id, "missing-check", run.error.message));
  }
  const output = String(run.stdout || "");
  // Per-lane evidence: each cargo lane must report its own passing
  // `test result` line, so a zero-test carrier lane fails instead of
  // hiding behind the lib lane's passes.
  const lanes = Array.isArray(run.lanes) ? run.lanes : [{ status: run.status, stdout: output }];
  for (const [index, lane] of lanes.entries()) {
    const laneOutput = String(lane.stdout || "");
    if (lane.status !== 0 || !/test result: ok\. [1-9]\d* passed; 0 failed/.test(laneOutput)) {
      return STP15_MANDATORY_CASES.map((id) =>
        err(
          id,
          "rust-case",
          `cargo lane ${index} did not execute its binding-views cases (status=${lane.status})`,
        ),
      );
    }
  }
  if (!testPassed(output, "binding_views_reads_admitted_carrier_blocks")) {
    errors.push(
      err(
        "STP15-read-ref",
        "rust-case",
        "the production carrier lane did not execute binding_views_reads_admitted_carrier_blocks",
      ),
    );
  }
  for (const [id, names] of Object.entries(RUST_CASES)) {
    for (const name of names) {
      if (!testPassed(output, name)) {
        errors.push(err(id, "rust-case", `cargo test did not pass ${name}`));
      }
    }
  }
  return errors;
}

export async function evaluateStp15({ repoRoot = REPO_ROOT } = {}) {
  const errors = [];
  errors.push(...validateStp15Products({ repoRoot }));
  for (const id of NODE_MANDATORY_CASES.STP15 || []) {
    if (!STP15_MANDATORY_CASES.includes(id)) {
      errors.push(err("STP15-read-ref", "unknown-row", `unowned mandatory case ${id}`));
    }
  }
  errors.push(...assertRustCases(runRustCases(repoRoot)));
  return { errors };
}
