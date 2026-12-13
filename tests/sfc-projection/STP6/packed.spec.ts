import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import {
  assertDeclMaps,
  evaluateStp6Static,
  importSpecifiers,
  scanDeclarationText,
} from "./protocol.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));

test("STP6-closure rejects virtual dependencies in all three import forms", () => {
  for (const text of [
    'import type { Hidden } from "./__virtual_sfc/script";\nexport declare class Comp {}\n',
    'export type Leak = import("./__virtual_sfc/script").Hidden;\n',
    'import Hidden = require("./__virtual_sfc/script");\nexport { Hidden };\n',
  ]) {
    assert.deepEqual(importSpecifiers(text), ["./__virtual_sfc/script"], text);
    const errors = scanDeclarationText(text, "types/index.d.ts");
    assert.ok(
      errors.some((error) => error.caseId === "STP6-closure" && error.code === "virtual-import"),
      `${text}: ${JSON.stringify(errors)}`,
    );
  }
});

test("STP6-closure: published ESM declarations use explicit .js relative specifiers", () => {
  for (const rel of ["types/index.d.ts", "types/generic.d.ts"]) {
    const text = fs.readFileSync(path.join(HERE, "packed", rel), "utf8");
    const relatives = importSpecifiers(text).filter((spec) => spec.startsWith("."));
    assert.ok(relatives.length > 0, `${rel} has no relative specifiers`);
    for (const spec of relatives) {
      assert.match(spec, /\.js$/, `${rel} imports extensionless ${spec}`);
    }
  }
});

test("STP6-decl-map identifies why each inaccessible map source is rejected", () => {
  for (const [source, code] of [
    ["../__virtual_sfc/script.ts", "virtual-map-source"],
    ["../types/leaky.d.ts", "unpublished-map-source"],
    ["../package.json", "non-authored-map-source"],
  ]) {
    const errors = assertDeclMaps({
      maps: {
        "types/concrete.d.ts.map": JSON.stringify({
          version: 3,
          file: "concrete.d.ts",
          sources: [source],
          mappings: "AAAA",
        }),
      },
    });
    assert.ok(
      errors.some((error) => error.caseId === "STP6-decl-map" && error.code === code),
      `${source}: ${JSON.stringify(errors)}`,
    );
  }
});

test("STP6 static protocol covers every mandatory case", () => {
  const errors = evaluateStp6Static();
  assert.equal(errors.length, 0, JSON.stringify(errors));
});
