import assert from "node:assert/strict";
import test from "node:test";

import {
  ACCEPTED_PRODUCTS,
  DIRTY_CACHE,
  DIRTY_TYPEINFO_HELPER,
  STP9_MANDATORY_CASES,
  assertCompleteCachePolicy,
  assertRustCases,
  assertTypeFree,
  cratePathAllowed,
  cratePaths,
  cloneJson,
  evaluateStp9,
  loadStp9Product,
  productionPlanSource,
  validateStp9Products,
} from "./protocol.mjs";

test("STP9 products name the charter plan contracts", () => {
  const product = loadStp9Product();
  assert.equal(product.schema, "SourceBackedProjectionPlan");
  assert.deepEqual([...product.products].sort(), [...ACCEPTED_PRODUCTS].sort());
  const errors = validateStp9Products(product);
  assert.equal(errors.length, 0, JSON.stringify(errors, null, 2));
});

test("STP9-type-free: plan construction does not call TypeInfo or assignability", () => {
  const errors = assertTypeFree(productionPlanSource());
  assert.equal(errors.length, 0, JSON.stringify(errors, null, 2));
  const dirty = `${productionPlanSource()}\nuse verter_semantic::type_info::TypeInfoCore;\n`;
  assert.ok(
    assertTypeFree(dirty).some((error) => error.caseId === "STP9-type-free"),
    JSON.stringify(assertTypeFree(dirty)),
  );
  const helper = `${productionPlanSource()}\nfn forbidden() { ${DIRTY_TYPEINFO_HELPER}(); }\n`;
  assert.ok(
    assertTypeFree(helper).some((error) => error.caseId === "STP9-type-free"),
    JSON.stringify(assertTypeFree(helper)),
  );
  assert.equal(cratePathAllowed("crate::ide::get_directive_name"), true);
  assert.equal(cratePathAllowed("crate::ide::template::choose_answer"), false);
  assert.ok(cratePaths(helper).includes(DIRTY_TYPEINFO_HELPER));
});

test("STP9-complete-cache: malformed syntax cannot warm a complete plan cache", () => {
  const product = loadStp9Product();
  assert.equal(assertCompleteCachePolicy(product).length, 0);
  const dirty = cloneJson(product);
  Object.assign(dirty.completeCache, DIRTY_CACHE);
  assert.ok(
    assertCompleteCachePolicy(dirty).some((error) => error.caseId === "STP9-complete-cache"),
    JSON.stringify(assertCompleteCachePolicy(dirty)),
  );
});

test("STP9 evaluate joins rust identity/shadow/determinism cases", async () => {
  const result = await evaluateStp9();
  assert.equal(result.errors.length, 0, JSON.stringify(result.errors, null, 2));
  assert.deepEqual(
    [...STP9_MANDATORY_CASES],
    ["STP9-ids", "STP9-shadow", "STP9-type-free", "STP9-complete-cache", "STP9-determinism"],
  );
});

test("mandatory rust cases fail closed on zero-selection, ignored, and unrelated-only cargo output", () => {
  const zero = assertRustCases({
    status: 0,
    error: null,
    stdout: "test result: ok. 0 passed; 0 failed\n",
    ok: true,
  });
  assert.ok(zero.length > 0, "zero-selection cargo ok must not pass");
  const passedRows = [
    "test framework_common::projection_plan::tests::stp9_ids_comment_and_unrelated_sibling_preserve_use_identities ... ok",
    "test framework_common::projection_plan::tests::stp9_shadow_nested_slot_and_loop_origins_are_distinct ... ok",
    "test framework_common::projection_plan::tests::stp9_type_free_plan_module_does_not_call_typeinfo ... ok",
    "test framework_common::projection_plan::tests::stp9_determinism_fresh_matches_incremental ... ok",
  ];
  for (const remainingRows of [
    ["test result: ok. 4 passed; 0 failed; 0 ignored"],
    [
      "test framework_common::projection_plan::tests::stp9_complete_cache_rejects_malformed_and_unknown_syntax ... ignored",
      "test result: ok. 4 passed; 0 failed; 1 ignored",
    ],
  ]) {
    const stdout = [...passedRows, ...remainingRows].join("\n");
    const errors = assertRustCases({ status: 0, error: null, stdout, ok: true });
    assert.deepEqual(
      errors.map((row) => row.caseId),
      ["STP9-complete-cache"],
      stdout,
    );
  }
  const unrelated = assertRustCases({
    status: 0,
    error: null,
    stdout: "test some_other_filter ... ok\ntest result: ok. 1 passed; 0 failed\n",
    ok: true,
  });
  assert.equal(unrelated.length, STP9_MANDATORY_CASES.length, JSON.stringify(unrelated));
});
