/**
 * STP16 Vue public constructor and instance contract protocol.
 *
 * Structural inventory (files, manifest rows) plus fresh physical proof:
 * the owning Rust suites compile the crate and execute over real setup
 * bytes and admitted carrier blocks per mandatory case — one generic
 * construct signature with required props, typed public members, private
 * setup bindings kept off the instance, constraints on the single signature,
 * no call signature, authored field precision, and binder specialization of
 * every public surface. The rendered declaration is pinned byte for byte by
 * the probe fixture the harness type-checks through both engines.
 */

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { NODE_MANDATORY_CASES } from "../../../scripts/sfc-projection/node-mandatory-cases.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "../../..");
const PUBLIC_CONSTRUCTOR_RS = "crates/verter_compiler/src/ide/vue_projection/public_constructor.rs";
const BACKEND_RS = "crates/verter_compiler/src/framework_common/vue_projection_backend.rs";
const CARRIER_TEST = "public_constructor_reads_admitted_carrier_blocks";
const FIXTURE_TEST = "picker_probe_fixture_is_the_rendered_declaration";

export const STP16_MANDATORY_CASES = Object.freeze([
  "STP16-required-api",
  "STP16-public-members",
  "STP16-private-leak",
  "STP16-generic-constraint",
  "STP16-public-callable",
  "STP16-type-precision",
  "STP16-public-specialization",
]);

export const ACCEPTED_PRODUCTS = Object.freeze([
  "VuePublicConstructorContract",
  "PublicInstanceProjection",
  "ConstructorCompatibilityReceipt",
]);

const RUST_CASES = Object.freeze({
  "STP16-required-api": [
    "required_props_keep_one_constructor_with_a_required_argument",
    FIXTURE_TEST,
    "requirement_probe_fixtures_are_the_rendered_declarations",
    "with_defaults_makes_defaulted_props_omissible",
    "required_flags_read_through_const_assertions",
    "merged_interfaces_join_their_requirements",
  ],
  "STP16-public-members": [
    "instance_publishes_typed_framework_and_exposed_members",
    "expose_provider_is_rendered_from_the_setup_statements",
  ],
  "STP16-private-leak": ["private_setup_bindings_stay_off_the_instance"],
  "STP16-generic-constraint": [
    "generic_constraints_stay_on_the_single_construct_signature",
    "refuses_what_the_setup_projection_refuses",
  ],
  "STP16-public-callable": ["default_export_is_never_callable"],
  "STP16-type-precision": ["rendered_fields_keep_authored_types"],
  "STP16-public-specialization": [
    "binder_arguments_reach_every_public_surface",
    "binder_dependent_runtime_options_are_rendered_over_the_binder",
  ],
});

function err(caseId, code, message) {
  return { caseId, code, message };
}

export function validateStp16Products({ repoRoot = REPO_ROOT } = {}) {
  // Structural inventory only: every behavior claim is proven by the fresh
  // `cargo test` runs in assertRustCases, never by matching source text.
  const errors = [];
  for (const rel of [
    PUBLIC_CONSTRUCTOR_RS,
    BACKEND_RS,
    "tests/sfc-projection/STP16/manifest.json",
    "tests/sfc-projection/STP16/probes/positive.ts",
    "tests/sfc-projection/STP16/probes/negative.ts",
    "tests/sfc-projection/STP16/probes/components/Picker.vue.ts",
  ]) {
    if (!fs.existsSync(path.join(repoRoot, rel))) {
      errors.push(err("STP16-required-api", "removed-fixture", `missing ${rel}`));
    }
  }
  const manifestAbs = path.join(repoRoot, "tests/sfc-projection/STP16/manifest.json");
  if (fs.existsSync(manifestAbs)) {
    let manifest = null;
    try {
      manifest = JSON.parse(fs.readFileSync(manifestAbs, "utf8"));
    } catch {
      errors.push(err("STP16-required-api", "removed-fixture", "manifest.json is not valid JSON"));
    }
    if (manifest !== null) {
      const mandatoryCases = Array.isArray(manifest.mandatoryCases) ? manifest.mandatoryCases : [];
      const products = Array.isArray(manifest.products) ? manifest.products : [];
      for (const id of STP16_MANDATORY_CASES) {
        if (!mandatoryCases.includes(id)) {
          errors.push(err(id, "unknown-row", `manifest is missing mandatory case ${id}`));
        }
      }
      for (const product of ACCEPTED_PRODUCTS) {
        if (!products.includes(product)) {
          errors.push(
            err("STP16-required-api", "removed-fixture", `manifest is missing product ${product}`),
          );
        }
      }
    }
  }
  return errors;
}

function cargo(repoRoot, args) {
  const result = spawnSync("cargo", args, {
    cwd: repoRoot,
    encoding: "utf8",
    windowsHide: true,
    timeout: 600000,
    env: process.env,
  });
  return {
    status: result.status,
    error: result.error,
    stdout: `${result.stdout || ""}${result.stderr || ""}`,
  };
}

const LIB_LANE = [
  "test",
  "-p",
  "verter_compiler",
  "--lib",
  "ide::vue_projection::public_constructor",
];
const CARRIER_LANE = ["test", "-p", "verter_compiler", "--test", "main"];

export function runRustCases(repoRoot = REPO_ROOT) {
  // Both lanes compile the owning crate and execute the public-constructor
  // suites: unit facts plus the production `public_constructor` path over
  // real admitted `.vue` carrier bytes. Each lane keeps its own result so a
  // zero-test lane cannot hide behind the other lane's passes.
  const lanes = [
    cargo(repoRoot, [...LIB_LANE, "--", "--test-threads=1"]),
    cargo(repoRoot, [...CARRIER_LANE, CARRIER_TEST, "--", "--test-threads=1"]),
  ];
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
    return STP16_MANDATORY_CASES.map((id) => err(id, "missing-check", run.error.message));
  }
  const output = String(run.stdout || "");
  const lanes = Array.isArray(run.lanes) ? run.lanes : [{ status: run.status, stdout: output }];
  for (const [index, lane] of lanes.entries()) {
    const laneOutput = String(lane.stdout || "");
    if (lane.status !== 0 || !/test result: ok\. [1-9]\d* passed; 0 failed/.test(laneOutput)) {
      return STP16_MANDATORY_CASES.map((id) =>
        err(
          id,
          "rust-case",
          `cargo lane ${index} did not execute its public-constructor cases (status=${lane.status})`,
        ),
      );
    }
  }
  if (!testPassed(output, CARRIER_TEST)) {
    errors.push(
      err(
        "STP16-required-api",
        "rust-case",
        `the production carrier lane did not execute ${CARRIER_TEST}`,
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

export async function evaluateStp16({ repoRoot = REPO_ROOT } = {}) {
  const errors = [];
  errors.push(...validateStp16Products({ repoRoot }));
  for (const id of NODE_MANDATORY_CASES.STP16 || []) {
    if (!STP16_MANDATORY_CASES.includes(id)) {
      errors.push(err("STP16-required-api", "unknown-row", `unowned mandatory case ${id}`));
    }
  }
  errors.push(...assertRustCases(runRustCases(repoRoot)));
  return { errors };
}
