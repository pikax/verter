/**
 * STP17 Ordered Vue attribute operations and runtime-key interpretation protocol.
 *
 * Structural inventory (files, manifest rows) plus fresh physical proof:
 * the owning Rust suites compile the crate and execute over real template
 * bytes and admitted carrier blocks per mandatory case — raw spellings
 * with distinct runtime keys and consumer channels, listeners accumulating
 * across an interleaved spread, later definite overwrites, opaque spreads
 * kept as possible writers, and prop/event collisions validating every
 * reachable channel.
 */

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { NODE_MANDATORY_CASES } from "../../../scripts/sfc-projection/node-mandatory-cases.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "../../..");
const PRODUCT_RS = "crates/verter_compiler/src/ide/vue_projection/attribute_operations.rs";
const BACKEND_RS = "crates/verter_compiler/src/framework_common/vue_projection_backend.rs";
const LIB_FILTER = "ide::vue_projection::attribute_operations";

export const STP17_MANDATORY_CASES = Object.freeze([
  "STP17-spellings",
  "STP17-merge",
  "STP17-overwrite",
  "STP17-optional-spread",
  "STP17-collision",
]);

export const ACCEPTED_PRODUCTS = Object.freeze([
  "VueAttributeSequence",
  "RuntimePropertyKeyPlan",
  "AttributeConsumerRelation",
]);

const CARRIER_TEST = "attribute_operations_reads_admitted_carrier_blocks";

const RUST_CASES = Object.freeze({
  "STP17-spellings": [
    "attribute_ops_spellings_keep_raw_runtime_prop_and_event_lookup_distinct",
    "attribute_ops_sequence_keeps_models_directives_and_modifiers_ordered",
    "attribute_ops_dynamic_component_is_selects_instead_of_writing",
  ],
  "STP17-merge": ["attribute_ops_merge_listeners_accumulate_across_interleaved_v_bind"],
  "STP17-overwrite": [
    "attribute_ops_overwrite_later_definite_prop_wins",
    "attribute_ops_products_are_deterministic_and_incomplete_plans_stay_incomplete",
  ],
  "STP17-optional-spread": ["attribute_ops_optional_spread_keeps_earlier_key_possible"],
  "STP17-collision": ["attribute_ops_collision_validates_every_reachable_channel"],
});

function err(caseId, code, message) {
  return { caseId, code, message };
}

export function validateStp17Products({ repoRoot = REPO_ROOT } = {}) {
  // Structural inventory only: every behavior claim below is proven by
  // the fresh `cargo test` run in assertRustCases, never by matching
  // source text.
  const errors = [];
  for (const rel of [
    PRODUCT_RS,
    BACKEND_RS,
    "tests/sfc-projection/STP17/manifest.json",
    "tests/sfc-projection/STP17/probes/positive.ts",
    "tests/sfc-projection/STP17/probes/negative.ts",
    "tests/sfc-projection/STP17/probes/components/Saver.vue.d.ts",
  ]) {
    if (!fs.existsSync(path.join(repoRoot, rel))) {
      errors.push(err("STP17-spellings", "removed-fixture", `missing ${rel}`));
    }
  }
  const manifestAbs = path.join(repoRoot, "tests/sfc-projection/STP17/manifest.json");
  if (fs.existsSync(manifestAbs)) {
    let manifest = null;
    try {
      manifest = JSON.parse(fs.readFileSync(manifestAbs, "utf8"));
    } catch {
      errors.push(err("STP17-spellings", "removed-fixture", "manifest.json is not valid JSON"));
    }
    if (manifest !== null) {
      const mandatoryCases = Array.isArray(manifest.mandatoryCases) ? manifest.mandatoryCases : [];
      const products = Array.isArray(manifest.products) ? manifest.products : [];
      for (const id of STP17_MANDATORY_CASES) {
        if (!mandatoryCases.includes(id)) {
          errors.push(err(id, "unknown-row", `manifest is missing mandatory case ${id}`));
        }
      }
      for (const product of ACCEPTED_PRODUCTS) {
        if (!products.includes(product)) {
          errors.push(
            err("STP17-spellings", "removed-fixture", `manifest is missing product ${product}`),
          );
        }
      }
    }
  }
  return errors;
}

function runCargo(repoRoot, args) {
  const result = spawnSync("cargo", args, {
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
}

export function runRustCases(repoRoot = REPO_ROOT) {
  // Both runs compile the owning crate (physical syntactic proof) and
  // execute the attribute-operations suites: unit facts over real template
  // bytes plus the production `attribute_operations` path over admitted
  // `.vue` carrier bytes. Each lane keeps its own result so a zero-test
  // lane cannot hide behind the other lane's passes.
  const lanes = [
    ["test", "-p", "verter_compiler", "--lib", LIB_FILTER, "--", "--test-threads=1"],
    ["test", "-p", "verter_compiler", "--test", "main", CARRIER_TEST, "--", "--test-threads=1"],
  ].map((args) => runCargo(repoRoot, args));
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
    return STP17_MANDATORY_CASES.map((id) => err(id, "missing-check", run.error.message));
  }
  const output = String(run.stdout || "");
  // Per-lane evidence: each cargo lane must report its own passing
  // `test result` line, so a zero-test lane fails instead of hiding.
  const lanes = Array.isArray(run.lanes) ? run.lanes : [{ status: run.status, stdout: output }];
  for (const [index, lane] of lanes.entries()) {
    const laneOutput = String(lane.stdout || "");
    if (lane.status !== 0 || !/test result: ok\. [1-9]\d* passed; 0 failed/.test(laneOutput)) {
      return STP17_MANDATORY_CASES.map((id) =>
        err(
          id,
          "rust-case",
          `cargo lane ${index} did not execute its attribute-operations cases (status=${lane.status})`,
        ),
      );
    }
  }
  if (!testPassed(output, CARRIER_TEST)) {
    errors.push(
      err(
        "STP17-spellings",
        "rust-case",
        `the production carrier lane did not pass ${CARRIER_TEST}`,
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

export async function evaluateStp17({ repoRoot = REPO_ROOT } = {}) {
  const errors = [];
  errors.push(...validateStp17Products({ repoRoot }));
  for (const id of NODE_MANDATORY_CASES.STP17 || []) {
    if (!STP17_MANDATORY_CASES.includes(id)) {
      errors.push(err("STP17-spellings", "unknown-row", `unowned mandatory case ${id}`));
    }
  }
  errors.push(...assertRustCases(runRustCases(repoRoot)));
  return { errors };
}
