/**
 * STP18 One component-use inference transaction and specialized observations protocol.
 *
 * Structural inventory (files, manifest rows) plus fresh physical proof:
 * the owning Rust suites compile the crate and execute over real template
 * bytes and admitted carrier blocks per mandatory case — one construction
 * per use carrying every channel, observations read from the use's own
 * witness, contextual callbacks kept inside the construction, static
 * discriminants kept literal, collected listeners validated against the
 * specialized contract, per-use offset-free specialization keys and
 * independent sibling witnesses.
 */

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { NODE_MANDATORY_CASES } from "../../../scripts/sfc-projection/node-mandatory-cases.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "../../..");
const PRODUCT_RS = "crates/verter_compiler/src/ide/vue_projection/component_use.rs";
const BACKEND_RS = "crates/verter_compiler/src/framework_common/vue_projection_backend.rs";
const LIB_FILTER = "ide::vue_projection::component_use";

export const STP18_MANDATORY_CASES = Object.freeze([
  "STP18-single-witness",
  "STP18-uncoupled",
  "STP18-contextual",
  "STP18-literal",
  "STP18-handler-check",
  "STP18-fresh-id",
  "STP18-script-template-parity",
]);

export const ACCEPTED_PRODUCTS = Object.freeze([
  "ComponentUseWitness",
  "SpecializedUseObservation",
  "InferenceTransaction",
]);

const CARRIER_TEST = "component_uses_reads_admitted_carrier_blocks";

const RUST_CASES = Object.freeze({
  "STP18-single-witness": [
    "component_use_single_witness_carries_every_channel_once",
    "probe_fixtures_are_the_rendered_products",
    "table_probe_fixture_is_the_rendered_declaration",
  ],
  "STP18-uncoupled": ["component_use_observations_read_the_specialized_witness"],
  "STP18-contextual": ["component_use_contextual_callbacks_stay_in_the_construction"],
  "STP18-literal": ["component_use_static_discriminant_stays_a_literal"],
  "STP18-handler-check": [
    "component_use_collected_listeners_validate_against_the_specialized_contract",
    "component_use_listener_contracts_follow_the_runtime_listener_key",
    "component_use_non_contributors_are_excluded_with_reasons",
  ],
  "STP18-fresh-id": [
    "component_use_specialization_is_per_use_and_offset_free",
    "component_use_products_are_deterministic_and_incomplete_plans_stay_incomplete",
  ],
  "STP18-script-template-parity": ["component_use_sibling_uses_keep_independent_witnesses"],
});

function err(caseId, code, message) {
  return { caseId, code, message };
}

export function validateStp18Products({ repoRoot = REPO_ROOT } = {}) {
  // Structural inventory only: every behavior claim below is proven by
  // the fresh `cargo test` run in assertRustCases, never by matching
  // source text.
  const errors = [];
  for (const rel of [
    PRODUCT_RS,
    BACKEND_RS,
    "tests/sfc-projection/STP18/manifest.json",
    "tests/sfc-projection/STP18/probes/positive.ts",
    "tests/sfc-projection/STP18/probes/negative.ts",
    "tests/sfc-projection/STP18/probes/components/Table.vue.ts",
  ]) {
    if (!fs.existsSync(path.join(repoRoot, rel))) {
      errors.push(err("STP18-single-witness", "removed-fixture", `missing ${rel}`));
    }
  }
  const manifestAbs = path.join(repoRoot, "tests/sfc-projection/STP18/manifest.json");
  if (fs.existsSync(manifestAbs)) {
    let manifest = null;
    try {
      manifest = JSON.parse(fs.readFileSync(manifestAbs, "utf8"));
    } catch {
      errors.push(
        err("STP18-single-witness", "removed-fixture", "manifest.json is not valid JSON"),
      );
    }
    if (manifest !== null) {
      const mandatoryCases = Array.isArray(manifest.mandatoryCases) ? manifest.mandatoryCases : [];
      const products = Array.isArray(manifest.products) ? manifest.products : [];
      for (const id of STP18_MANDATORY_CASES) {
        if (!mandatoryCases.includes(id)) {
          errors.push(err(id, "unknown-row", `manifest is missing mandatory case ${id}`));
        }
      }
      for (const product of ACCEPTED_PRODUCTS) {
        if (!products.includes(product)) {
          errors.push(
            err(
              "STP18-single-witness",
              "removed-fixture",
              `manifest is missing product ${product}`,
            ),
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
  // execute the component-use suites: unit facts over real template bytes
  // plus the production `component_uses` path over admitted `.vue`
  // carrier bytes. Each lane keeps its own result so a zero-test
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
    return STP18_MANDATORY_CASES.map((id) => err(id, "missing-check", run.error.message));
  }
  const output = String(run.stdout || "");
  // Per-lane evidence: each cargo lane must report its own passing
  // `test result` line, so a zero-test lane fails instead of hiding.
  const lanes = Array.isArray(run.lanes) ? run.lanes : [{ status: run.status, stdout: output }];
  for (const [index, lane] of lanes.entries()) {
    const laneOutput = String(lane.stdout || "");
    if (lane.status !== 0 || !/test result: ok\. [1-9]\d* passed; 0 failed/.test(laneOutput)) {
      return STP18_MANDATORY_CASES.map((id) =>
        err(
          id,
          "rust-case",
          `cargo lane ${index} did not execute its component-use cases (status=${lane.status})`,
        ),
      );
    }
  }
  if (!testPassed(output, CARRIER_TEST)) {
    errors.push(
      err(
        "STP18-single-witness",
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

export async function evaluateStp18({ repoRoot = REPO_ROOT } = {}) {
  const errors = [];
  errors.push(...validateStp18Products({ repoRoot }));
  for (const id of NODE_MANDATORY_CASES.STP18 || []) {
    if (!STP18_MANDATORY_CASES.includes(id)) {
      errors.push(err("STP18-single-witness", "unknown-row", `unowned mandatory case ${id}`));
    }
  }
  errors.push(...assertRustCases(runRustCases(repoRoot)));
  return { errors };
}
