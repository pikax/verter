/**
 * @ai-generated - Tests for @verter/native exports.
 * Verifies that VerterHost and the three-way CSS style API
 * (transformVueStyle / prepareStyleForPreprocessor / analyzeStyle)
 * work correctly with both string and Buffer inputs.
 */
import { basename, sep } from "node:path";
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { describe, it, expect } from "vitest";
import { compileStyle } from "@vue/compiler-sfc";
import {
  VerterHost,
  canonicalizeId,
  parseRequestId,
  hashBlockContent,
  collectModuleSpecifiers,
  transformVueStyle,
  prepareStyleForPreprocessor,
  analyzeStyle,
  parseSelectorThreadInvocations,
  captureAvailability,
  type HostPublicApiProjectionError,
  type HostTscDeclarationShapeReason,
} from "./index.js";

const require = createRequire(import.meta.url);
const VUE_SFC_VERSION = require("@vue/compiler-sfc/package.json").version as string;

// Audit records exist only in a binding built with `semantic-observe`; the
// default build reports unavailable capture from every audit method.
const captured = captureAvailability() === "Available";
const CAPTURE_UNAVAILABLE = /audit capture is unavailable/;

function cssTokens(css: string): string[] {
  return css
    .replace(/\/\*[\s\S]*?\*\//g, " ")
    .split(/(\s+|[{}();:,\[\]])/)
    .map((token) => token.trim())
    .filter(Boolean);
}

function vueOracle(source: string, scopeId: string, scoped: boolean): string {
  expect(VUE_SFC_VERSION).toBe("3.6.0-rc.15");
  const result = compileStyle({
    source,
    filename: "Oracle.vue",
    id: `data-v-${scopeId}`,
    scoped,
    isProd: false,
    trim: false,
  });
  if (result.errors.length) {
    throw new Error(result.errors.map(String).join("\n"));
  }
  return result.code;
}

const DECLARATION_SHAPE_REASONS = [
  "semantic-inference-depth-budget-exceeded",
  "semantic-inference-work-budget-exceeded",
  "semantic-inference-unsupported-macro-kind",
  "semantic-inference-unsupported-construct",
  "semantic-inference-missing-type-argument",
  "semantic-inference-missing-declaration",
  "semantic-inference-ambiguous-reference",
  "semantic-inference-missing-dependency",
  "owner-value-dependency-unavailable",
  "class-decorator",
  "complex-class-heritage",
  "decorated-class-member",
  "computed-class-member",
  "private-class-member",
  "rest-class-parameter",
  "destructured-class-parameter",
  "decorated-class-parameter",
  "constructor-overload",
  "unsupported-class-shape",
  "unsupported-enum-shape",
  "inconsistent-class-inference",
] as const satisfies readonly HostTscDeclarationShapeReason[];

type SameUnion<Left, Right> = [Exclude<Left, Right>, Exclude<Right, Left>] extends [never, never]
  ? true
  : false;

const DECLARATION_SHAPE_REASON_UNION_IS_EXHAUSTIVE: SameUnion<
  HostTscDeclarationShapeReason,
  (typeof DECLARATION_SHAPE_REASONS)[number]
> = true;

const SFC_INPUT =
  '<script setup>\nconst msg = "hello"\n</script>\n<template><div>{{ msg }}</div></template>';

describe("TSC public-API error wire contract", () => {
  it("keeps every declaration-shape code exact and rejects the retired umbrella", () => {
    expect(DECLARATION_SHAPE_REASON_UNION_IS_EXHAUSTIVE).toBe(true);
    expect(new Set(DECLARATION_SHAPE_REASONS).size).toBe(DECLARATION_SHAPE_REASONS.length);
    expect(DECLARATION_SHAPE_REASONS).toHaveLength(21);
    expect(DECLARATION_SHAPE_REASONS).not.toContain("semantic-inference-unavailable");

    // @ts-expect-error — Rust never emits the retired, lossy umbrella code.
    const retired: HostTscDeclarationShapeReason = "semantic-inference-unavailable";
    expect(retired).toBe("semantic-inference-unavailable");
  });

  it("correlates invalid outcome reasons with their exact subjects", () => {
    const attrsNonObjectRoot: HostPublicApiProjectionError = {
      code: "tsc-generation",
      detailCode: "unavailable-outcome",
      subject: {
        kind: "scriptSetupAttrs",
        // @ts-expect-error — non-object-root requires a macro subject.
        sourceRange: { start: 1, end: 2 },
      },
      declarationShapeReason: null,
      memberOrdinal: null,
      outcomeKind: "invalid",
      outcomeReason: "non-object-root",
      outcomeDiagnostic: null,
    };
    const macroMalformedSyntax: HostPublicApiProjectionError = {
      code: "tsc-generation",
      detailCode: "unavailable-outcome",
      subject: {
        kind: "macro",
        // @ts-expect-error — malformed authored syntax requires an attrs subject.
        syntaxIndex: 0,
      },
      declarationShapeReason: null,
      memberOrdinal: null,
      outcomeKind: "invalid",
      outcomeReason: "malformed-or-recovered-type-syntax",
      outcomeDiagnostic: null,
    };
    expect([attrsNonObjectRoot.outcomeReason, macroMalformedSyntax.outcomeReason]).toEqual([
      "non-object-root",
      "malformed-or-recovered-type-syntax",
    ]);
  });

  it("types a stack refusal by the whole source, and only a stack refusal", () => {
    const refused: HostPublicApiProjectionError = {
      code: "tsc-generation",
      detailCode: "stack-unavailable",
      subject: { kind: "source" },
      declarationShapeReason: null,
      memberOrdinal: null,
      outcomeKind: null,
      outcomeReason: null,
      outcomeDiagnostic: null,
    };
    const refusedAtAMacro: HostPublicApiProjectionError = {
      code: "tsc-generation",
      detailCode: "stack-unavailable",
      subject: {
        kind: "macro",
        // @ts-expect-error — a stack refusal is the whole source's, no slot's.
        syntaxIndex: 0,
      },
      declarationShapeReason: null,
      memberOrdinal: null,
      outcomeKind: null,
      outcomeReason: null,
      outcomeDiagnostic: null,
    };
    // @ts-expect-error — every other failure names its syntax slot.
    const sourceMissingEntry: HostPublicApiProjectionError = {
      code: "tsc-generation",
      detailCode: "missing-entry",
      subject: { kind: "source" },
      declarationShapeReason: null,
      memberOrdinal: null,
      outcomeKind: null,
      outcomeReason: null,
      outcomeDiagnostic: null,
    };
    expect([refused.subject, refusedAtAMacro.detailCode, sourceMissingEntry.detailCode]).toEqual([
      { kind: "source" },
      "stack-unavailable",
      "missing-entry",
    ]);
  });
});

describe("VerterHost", () => {
  it("should compile a simple SFC via upsert + getVirtualFile (string source)", () => {
    const host = new VerterHost();
    const result = host.upsert({
      inputId: "Test.vue",
      source: SFC_INPUT,
    });

    expect(result.canonicalId).toBeTruthy();
    expect(result.changed).toBe(true);

    const mainFile = host.getVirtualFile({
      canonicalId: result.canonicalId,
      nodeKind: { kind: "main" },
    });

    expect(mainFile.code).toBeTruthy();
    expect(mainFile.code).toContain("_sfc_main");
  });

  it("ensureIdeCompiled normalizes the host-default compile shape to the IDE surface (returns true + populates CachedTsx)", () => {
    // The IDE-ensure path takes NO caller compile shape: it normalizes the
    // host default (the bundler target, no TSX bit) to an IDE/TSX-bearing
    // target INTERNALLY, so it returns `true` and populates `CachedTsx`
    // whenever the carrier HAS an IDE surface. `getIde` then reads that SAME
    // normalized slot — WITHOUT a prior `getVirtualFile(Main)`.
    // DISCRIMINATING: without that normalization the bundler default produces
    // no TSX, `ensureIdeCompiled` returns `false` for a file that DOES have an
    // IDE surface, and `getIde` peeks the empty bundler slot.
    const host = new VerterHost();
    host.upsert({ inputId: "Bundler.vue", source: SFC_INPUT, fileKind: "vue" });

    const ensured = host.ensureIdeCompiled("Bundler.vue");
    expect(ensured).toBe(true);

    const ide = host.getIde("Bundler.vue");
    expect(ide).not.toBeNull();
    expect(ide!.code).toBeTruthy();
  });

  it("routes a TypeScript Svelte carrier to both IDE and runtime surfaces", () => {
    // T4 made TypeScript + legacy script lowering a supported runtime surface.
    // This public NAPI assertion proves both carrier outputs survive the FFI;
    // a Vue-only route would expose `_sfc_main`, while the former pre-T4 route
    // would refuse with `svelte-runtime-unsupported-typescript`.
    const host = new VerterHost();
    host.upsert({
      inputId: "Counter.svelte",
      source:
        '<script lang="ts">let count = 0;</script>\n<button onclick={() => count++}>{count}</button>\n',
      fileKind: "svelte",
    });

    // The IDE and runtime surfaces are two separate cached reads under the
    // host default: `ensureIdeCompiled` normalizes to the IDE/TSX target,
    // while `getVirtualFile(main)` reads the runtime bundler product.
    const ensured = host.ensureIdeCompiled("Counter.svelte");
    expect(ensured).toBe(true);

    const ide = host.getIde("Counter.svelte");
    expect(ide).not.toBeNull();
    // Svelte-specific IDE output — the @verter/svelte-jsx pragma, NOT Vue TSX.
    expect(ide!.code).toContain("@jsxImportSource @verter/svelte-jsx");
    expect(ide!.code).not.toContain("_sfc_main");

    const main = host.getVirtualFile({
      canonicalId: "Counter.svelte",
      nodeKind: { kind: "main" },
    });
    expect(main.code).toContain("import * as $ from 'svelte/internal/client';");
    expect(main.code).toContain("import 'svelte/internal/flags/legacy';");
    expect(main.code).not.toContain("_sfc_main");
    expect(main.diagnostics.diagnostics).toEqual([]);
  });

  it("should accept Buffer as source in upsert", () => {
    const host = new VerterHost();
    const result = host.upsert({
      inputId: "BufferTest.vue",
      source: Buffer.from(SFC_INPUT, "utf-8"),
    });

    expect(result.canonicalId).toBeTruthy();
    expect(result.changed).toBe(true);

    const mainFile = host.getVirtualFile({
      canonicalId: result.canonicalId,
      nodeKind: { kind: "main" },
    });
    expect(mainFile.code).toContain("_sfc_main");
  });

  it("should expose moduleReferences in upsert results", () => {
    const host = new VerterHost();
    const result = host.upsert({
      inputId: "Deps.vue",
      source: `<script setup lang="ts">
const view = import('./Foo.vue')
</script>
<template><div>{{ view }}</div></template>`,
    });

    expect(result.moduleReferences).toHaveLength(1);
    expect(result.moduleReferences[0].syntax).toBe("dynamicImport");
    expect(result.moduleReferences[0].analyzability).toBe("exact");
    expect(result.moduleReferences[0].literalSpecifier).toBe("./Foo.vue");
  });

  it("should strip TypeScript when the typed request states forceJs", () => {
    // `forceJs` is an identity axis of the typed compile request — the cached
    // read routes carry no caller-stated compile shape.
    const host = new VerterHost();
    host.upsert({
      inputId: "TypedComponent.vue",
      source:
        '<script setup lang="ts">\nconst x: number = 1;\n</script>\n<template><div>{{ x }}</div></template>',
    });

    const response = host.compileRequest("TypedComponent.vue", {
      framework: "vue",
      identity: { isProduction: false, forceJs: true },
      products: [{ kind: "runtimeClient", runtimeSourceMap: false }],
      options: { backend: "inferred", ssr: false, isCustomElement: [], babelParserPlugins: [] },
    });

    const main = response.products
      .flatMap((product: any) => product.nodes ?? [])
      .find((node: any) => node.node.kind === "main");
    expect(main).not.toBeUndefined();
    expect(main.code).toContain("const x");
    expect(main.code).not.toContain(": number");
  });

  // The assembled runtime-client map survives the public typed transport
  // with real authored coordinates — a script anchor after a non-BMP
  // character (2 UTF-16 units) maps back to its exact authored
  // line/column, and the same request with the map off returns no map and
  // identical code. JS string indexes are UTF-16 code units, so every
  // column computed below is in the map's own coordinate space.
  it("carries authored anchors through the assembled runtime-client source map", () => {
    const host = new VerterHost();
    const source =
      '<script setup lang="ts">\nconst label = "\u{1F389}"; const count = 1\n</script>\n<template>\n  <div>\u{1F389}{{ count }}</div>\n</template>\n';
    host.upsert({ inputId: "AssemblyMap.vue", fileKind: "vue", source });

    const compile = (runtimeSourceMap: boolean) =>
      host.compileRequest("AssemblyMap.vue", {
        framework: "vue",
        identity: { isProduction: false, forceJs: false },
        products: [{ kind: "runtimeClient", runtimeSourceMap }],
        options: { backend: "inferred", ssr: false, isCustomElement: [], babelParserPlugins: [] },
      });
    const mainOf = (response: any) =>
      response.products
        .flatMap((product: any) => product.nodes ?? [])
        .find((node: any) => node.node.kind === "main");

    const mapped = mainOf(compile(true));
    expect(mapped).not.toBeUndefined();
    const unmapped = mainOf(compile(false));
    expect(unmapped.sourceMap).toBeUndefined();
    expect(unmapped.code).toBe(mapped.code);

    const map = JSON.parse(mapped.sourceMap as string);
    expect(map.sources.every((name: string) => name === "AssemblyMap.vue")).toBe(true);
    expect(map.sourcesContent).toContain(source);

    // Generated side: `count` inside the verbatim `const count = 1` line.
    const anchorIndex = mapped.code.indexOf("const count = 1") + "const ".length;
    const generatedPrefix = mapped.code.slice(0, anchorIndex);
    const generatedLine = generatedPrefix.split("\n").length - 1;
    const generatedColumn = generatedPrefix.length - generatedPrefix.lastIndexOf("\n") - 1;
    // Authored side: line 1, and the column after `🎉` counted as 2 units.
    const authoredLine = 1;
    const authoredColumn = source.split("\n")[1].indexOf("count");

    expect(mappingAt(map.mappings as string, generatedLine, generatedColumn)).toEqual([
      authoredLine,
      authoredColumn,
    ]);
  });

  it("collects exact and finite module reference candidates in encounter order", () => {
    const host = new VerterHost() as any;
    const specifiers = host.collectResolvableModuleReferenceSpecifiers([
      {
        syntax: "staticImport",
        semantics: "import",
        isTypeOnly: false,
        rawText: "'./exact'",
        literalSpecifier: "./exact",
        finiteSpecifiers: [],
        analyzability: "exact",
        spanStart: 0,
        spanEnd: 8,
        exprSpanStart: 0,
        exprSpanEnd: 8,
        spanEncoding: "utf16.v1",
      },
      {
        syntax: "dynamicImport",
        semantics: "import",
        isTypeOnly: false,
        rawText: "`./${name}`",
        finiteSpecifiers: ["./components/Foo.vue", "./utils", "./exact"],
        analyzability: "finiteSet",
        spanStart: 10,
        spanEnd: 24,
        exprSpanStart: 10,
        exprSpanEnd: 24,
        spanEncoding: "utf16.v1",
      },
      {
        syntax: "dynamicImport",
        semantics: "import",
        isTypeOnly: false,
        rawText: "`./${name}.vue`",
        finiteSpecifiers: [],
        staticPrefix: "./",
        analyzability: "unknownDynamic",
        spanStart: 26,
        spanEnd: 42,
        exprSpanStart: 26,
        exprSpanEnd: 42,
        spanEncoding: "utf16.v1",
      },
    ]);

    expect(specifiers).toEqual(["./exact", "./components/Foo.vue", "./utils"]);
  });

  it("refuses a module reference read-back with no or an unknown span encoding tag", () => {
    const host = new VerterHost() as any;
    const reference = {
      syntax: "staticImport",
      semantics: "import",
      isTypeOnly: false,
      rawText: "'./exact'",
      literalSpecifier: "./exact",
      finiteSpecifiers: [],
      analyzability: "exact",
      spanStart: 0,
      spanEnd: 8,
      exprSpanStart: 0,
      exprSpanEnd: 8,
    };
    // Untagged positions fail schema validation instead of being read in a guessed unit.
    expect(() => host.collectResolvableModuleReferenceSpecifiers([reference])).toThrow(
      /spanEncoding/,
    );
    // A tag from another contract version is refused, not reinterpreted.
    expect(() =>
      host.collectResolvableModuleReferenceSpecifiers([{ ...reference, spanEncoding: "utf16.v2" }]),
    ).toThrow(/spanEncoding/);
    // An inverted range is refused for any known tag.
    expect(() =>
      host.collectResolvableModuleReferenceSpecifiers([
        { ...reference, spanStart: 9, spanEnd: 1, spanEncoding: "utf16.v1" },
      ]),
    ).toThrow(/inverted/);
    expect(
      host.collectResolvableModuleReferenceSpecifiers([{ ...reference, spanEncoding: "utf16.v1" }]),
    ).toEqual(["./exact"]);
  });

  it("getCodeActions requires a versioned offset tag and refuses an in-pair or past-end offset", () => {
    const host = new VerterHost() as any;
    // `😀` is two UTF-16 units (offsets 12 and 13 inside `<p>`), four UTF-8 bytes.
    const source = "<template><p>\u{1F600}x</p></template>";
    host.upsert({ inputId: "Pair.vue", source, fileKind: "vue" });
    const emojiStart = source.indexOf("\u{1F600}");

    expect(Array.isArray(host.getCodeActions("Pair.vue", emojiStart, "utf16.v1"))).toBe(true);
    // The second unit of the surrogate pair is not a boundary: refused, never snapped.
    expect(() => host.getCodeActions("Pair.vue", emojiStart + 1, "utf16.v1")).toThrow(
      /NotCharBoundary/,
    );
    // Past the end of the source: refused, never clamped to end-of-file.
    expect(() => host.getCodeActions("Pair.vue", source.length + 1, "utf16.v1")).toThrow(
      /InvalidBoundary/,
    );
    // The same number is a different position under another declared encoding.
    expect(Array.isArray(host.getCodeActions("Pair.vue", 13 + 4, "utf8.v1"))).toBe(true);
    // An untagged request or an unversioned / unknown tag is refused.
    expect(() => host.getCodeActions("Pair.vue", emojiStart)).toThrow();
    for (const tag of ["", "utf16", "utf-16", "utf16.v2"]) {
      expect(() => host.getCodeActions("Pair.vue", emojiStart, tag)).toThrow(/encoding tag/);
    }
  });

  it("resolves known module reference dependencies with caller-supplied extension order", () => {
    const host = new VerterHost() as any;
    const moduleReferences = [
      {
        syntax: "staticImport",
        semantics: "import",
        isTypeOnly: false,
        rawText: "'./widget'",
        literalSpecifier: "./widget",
        finiteSpecifiers: [],
        analyzability: "exact",
        spanStart: 0,
        spanEnd: 9,
        exprSpanStart: 0,
        exprSpanEnd: 9,
        spanEncoding: "utf16.v1",
      },
    ];
    const knownIds = ["src/widget.ts", "src/widget.vue"];

    expect(
      host.resolveKnownModuleReferenceDependencies("src/App.vue", moduleReferences, knownIds, [
        ".vue",
        ".ts",
      ]),
    ).toEqual(["src/widget.vue"]);
    expect(
      host.resolveKnownModuleReferenceDependencies("src/App.vue", moduleReferences, knownIds, [
        ".ts",
        ".vue",
      ]),
    ).toEqual(["src/widget.ts"]);
  });

  it("should not produce DuplicateAttribute for style + :style and same-name shorthand", () => {
    const source = `<script setup lang="ts">
// Verter — UTF-8 multibyte: «»
import { ref } from 'vue'
const stickyTop = ref(true)
const height = ref('100px')
</script>
<template>
  <div
    style="overflow: auto"
    :style="{ height }"
    :sticky-top
  >
    content
  </div>
</template>`;

    for (const input of [source, Buffer.from(source, "utf-8")]) {
      const host = new VerterHost();
      const result = host.upsert({
        inputId: "DupAttrRegression.vue",
        source: input,
      });

      const parseDup = (result.diagnostics?.diagnostics ?? []).filter(
        (d: any) => d.code === "DuplicateAttribute",
      );
      expect(parseDup, "upsert should not produce DuplicateAttribute").toEqual([]);

      // The cached per-node read compiles under the host default (the
      // bundler target), which is exactly the runtime product this test
      // exercises.
      const mainFile = host.getVirtualFile({
        canonicalId: result.canonicalId,
        nodeKind: { kind: "main" },
      });

      expect(mainFile.code).toBeTruthy();
      const compileDup = (mainFile.diagnostics?.diagnostics ?? []).filter(
        (d: any) => d.code === "DuplicateAttribute",
      );
      expect(compileDup, "compile should not produce DuplicateAttribute").toEqual([]);
      expect(mainFile.diagnostics?.hasErrors).toBe(false);
    }
  });

  it("selects lint rules by registered carrier framework, not by a shared Vue rule set", () => {
    // `valid-template-root` states a Vue requirement: an SFC's `<template>`
    // block must contain at least one root element. A Svelte component has no
    // `<template>` host at all, so its element list is legitimately empty and
    // the Vue rule fires on every Svelte file. The public host must select
    // rules by the REGISTERED carrier identity behind the file, so Vue-only
    // rules never reach a Svelte carrier while Vue carriers are untouched.
    const VUE_ONLY = "valid-template-root";
    const host = new VerterHost();

    // Svelte inputs: explicit `{@html}` content, text-only, and empty.
    const svelteCases: Array<[string, string]> = [
      ["HtmlBlock.svelte", '<script>let raw = "<b>x</b>";</script>\n{@html raw}\n'],
      ["TextOnly.svelte", "just text\n"],
      ["EmptyComponent.svelte", ""],
    ];
    for (const [inputId, source] of svelteCases) {
      const upserted = host.upsert({ inputId, source, fileKind: "svelte" });
      const rules = host.lint(upserted.canonicalId, null).map((d) => d.rule);
      expect(rules, `${inputId} must not receive the Vue-only ${VUE_ONLY}`).not.toContain(VUE_ONLY);
    }

    // Vue dirty control: an empty `<template>` still reports the same rule,
    // so the Svelte results above are carrier selection, not suppression.
    const vueEmpty = host.upsert({
      inputId: "EmptyTemplate.vue",
      source: "<template></template>\n",
      fileKind: "vue",
    });
    expect(host.lint(vueEmpty.canonicalId, null).map((d) => d.rule)).toContain(VUE_ONLY);

    // Vue clean control: an element root does not report it.
    const vueRoot = host.upsert({
      inputId: "ElementRoot.vue",
      source: "<template><div/></template>\n",
      fileKind: "vue",
    });
    expect(host.lint(vueRoot.canonicalId, null).map((d) => d.rule)).not.toContain(VUE_ONLY);

    // Real applicable lint work survives on BOTH carriers: `block-lang` reads
    // a `<script>` section's `lang` attribute, which Vue and Svelte spell and
    // mean identically, so it is carrier-neutral and still fires.
    const svelteScript = host.upsert({
      inputId: "PlainScript.svelte",
      source: "<script>let a = 1;</script>\n<div>{a}</div>\n",
      fileKind: "svelte",
    });
    expect(host.lint(svelteScript.canonicalId, null).map((d) => d.rule)).toContain("block-lang");
    const vueScript = host.upsert({
      inputId: "PlainScript.vue",
      source: "<script setup>const a = 1;</script>\n<template><div>{{ a }}</div></template>\n",
      fileKind: "vue",
    });
    expect(host.lint(vueScript.canonicalId, null).map((d) => d.rule)).toContain("block-lang");

    // Alternating frameworks in ONE host must not leak a prior selection, and
    // an update must re-select against the updated file's carrier.
    const alternating = [
      vueEmpty.canonicalId,
      svelteScript.canonicalId,
      vueEmpty.canonicalId,
      vueRoot.canonicalId,
      svelteScript.canonicalId,
    ];
    const expectVueOnly = [true, false, true, false, false];
    alternating.forEach((canonicalId, index) => {
      expect(
        host
          .lint(canonicalId, null)
          .map((d) => d.rule)
          .includes(VUE_ONLY),
        `alternating read ${index} (${canonicalId}) must keep its own applicability`,
      ).toBe(expectVueOnly[index]);
    });

    // Updating the Svelte file in place keeps Svelte applicability; updating
    // the Vue file from clean to empty template re-reports the Vue rule.
    const svelteUpdated = host.upsert({
      inputId: "PlainScript.svelte",
      source: '<script lang="ts">let a: number = 1;</script>\n<div>{a}</div>\n',
      fileKind: "svelte",
    });
    expect(svelteUpdated.changed).toBe(true);
    const svelteUpdatedRules = host.lint(svelteUpdated.canonicalId, null).map((d) => d.rule);
    expect(svelteUpdatedRules).not.toContain(VUE_ONLY);
    // `lang="ts"` satisfies the carrier-neutral rule, so it stops reporting —
    // the rule really ran against the updated content.
    expect(svelteUpdatedRules).not.toContain("block-lang");

    const vueUpdated = host.upsert({
      inputId: "ElementRoot.vue",
      source: "<template></template>\n",
      fileKind: "vue",
    });
    expect(vueUpdated.changed).toBe(true);
    expect(host.lint(vueUpdated.canonicalId, null).map((d) => d.rule)).toContain(VUE_ONLY);

    // Selection narrows which rules RUN; it never narrows what the host
    // advertises. The Vue-only rule stays in the public metadata surface.
    expect(host.getLintRuleMetadata().map((m) => m.name)).toContain(VUE_ONLY);

    host.close();
  });

  it("keeps the script-rule selection for non-SFC script modules on the public lint route", () => {
    // A non-SFC module (`.ts`/`.js` registered as `non_sfc`) owns no carrier
    // structure, but its analysis snapshot carries the script facts —
    // imports with their sources, Vue API calls, macros — that script rules
    // read. Missing carrier structure is not another framework's carrier:
    // such a module keeps the script-rule selection it has always had, so
    // `prefer-import-from-vue` still reports an `@vue/reactivity` import in
    // a composable/store module. Only a REGISTERED non-Vue carrier (Svelte)
    // drops adapter-owned Vue rules.
    const RULE = "prefer-import-from-vue";
    const CONFIG = JSON.stringify({ preset: "all" });
    const STORE_SOURCE = "import { ref } from '@vue/reactivity'\nexport const n = ref(1)\n";
    const host = new VerterHost();

    const store = host.upsert({
      inputId: "store.ts",
      fileKind: "non_sfc",
      source: STORE_SOURCE,
    });
    expect(
      host.lint(store.canonicalId, CONFIG).map((d) => d.rule),
      "a non-SFC script module must keep its script rules",
    ).toContain(RULE);

    // Vue carrier control: the identical import inside a `.vue` SFC reports
    // the same rule, so the non-SFC result is selection parity, not a leak.
    const sfc = host.upsert({
      inputId: "Store.vue",
      fileKind: "vue",
      source: `<script setup>\n${STORE_SOURCE}</script>\n<template><div>{{ n }}</div></template>\n`,
    });
    expect(
      host.lint(sfc.canonicalId, CONFIG).map((d) => d.rule),
      "the .vue control must report the same script rule",
    ).toContain(RULE);

    host.close();
  });

  it("duplicate-attribute public lint-route proof: parse-attributed dirty case, clean control, update and fresh-host agreement", () => {
    // Public input-to-result proof for the advertised
    // `no-duplicate-attributes` rule. Verified against the native binary:
    // a static duplicate attribute is error-severity at parse (Vue parity)
    // and is publicly attributed to the SECOND occurrence's authored name
    // range, but the shared semantic fact extraction fail-closes template
    // facts for ANY error parse (`compile_inner`'s `has_parse_errors` gate
    // drops TEMPLATE_DATA extraction), so `lint` receives no template
    // snapshot for exactly the rule's target input and the rule identity
    // cannot fire through the public host. Repairing that extraction gap
    // belongs to the semantic fact-extraction pipeline in verter_compiler,
    // not to the lint route: when TEMPLATE_DATA extraction serves error
    // parses, flip the two gap assertions below to expect the
    // `no-duplicate-attributes` diagnostic at the second `id`.
    const RULE = "no-duplicate-attributes";
    const RULE_CONFIG = JSON.stringify({ rules: { [RULE]: "error" } });
    const DIRTY = [
      '<script setup lang="ts">',
      "const label = 'row'",
      "</script>",
      "<template>",
      '  <div id="unique" class="first"></div>',
      '  <span id="dup" id="other" :data-label="label"></span>',
      "</template>",
    ].join("\n");
    const CLEAN = DIRTY.replace(' id="other"', "");

    const host = new VerterHost();

    // The rule is advertised through the public metadata route.
    const metadata = host.getLintRuleMetadata();
    expect(
      metadata.some((m) => m.name === RULE && m.category === "vue-essential"),
      "rule must be advertised through getLintRuleMetadata",
    ).toBe(true);

    // Dirty case: the duplicate is publicly detected at parse level and
    // attributed to the second occurrence's authored name range.
    const dirty = host.upsert({ inputId: "DupAttrLintRoute.vue", source: DIRTY, fileKind: "vue" });
    const parseDup = (dirty.diagnostics?.diagnostics ?? []).filter(
      (d) => d.code === "DuplicateAttribute",
    );
    expect(parseDup).toHaveLength(1);
    expect(parseDup[0].severity).toBe("error");
    const secondId = DIRTY.indexOf('id="other"');
    expect(DIRTY.slice(parseDup[0].spanStart, parseDup[0].spanEnd)).toBe("id");
    expect([parseDup[0].spanStart, parseDup[0].spanEnd]).toEqual([secondId, secondId + 2]);

    // Known gap (see comment above): the advertised rule identity does not
    // fire through `lint`, and the public analysis carries no template facts
    // for the error parse that a duplicate attribute necessarily is.
    const dirtyLint = host.lint(dirty.canonicalId, RULE_CONFIG).filter((d) => d.rule === RULE);
    expect(
      dirtyLint,
      "known gap: no no-duplicate-attributes diagnostic until semantic fact extraction serves error parses",
    ).toEqual([]);
    expect(JSON.parse(host.getAnalysis(dirty.canonicalId) ?? "{}").template).toBe(null);

    // Update removing the duplicate in the same host clears the parse error
    // and the lint route agrees (unique-attribute control).
    const updated = host.upsert({
      inputId: "DupAttrLintRoute.vue",
      source: CLEAN,
      fileKind: "vue",
    });
    expect(updated.changed).toBe(true);
    expect(
      (updated.diagnostics?.diagnostics ?? []).filter((d) => d.code === "DuplicateAttribute"),
    ).toEqual([]);
    expect(host.lint(updated.canonicalId, RULE_CONFIG).filter((d) => d.rule === RULE)).toEqual([]);

    // Liveness control for the gap above: the same host's public analysis
    // DOES carry template facts for the clean parse of this very file, and
    // an unrelated template-fact rule (require-v-for-key) fires through
    // `lint` with default config on a clean parse — so the gap is the
    // error-parse fail-close in semantic fact extraction, not a route that
    // never serves template facts or rules.
    expect(JSON.parse(host.getAnalysis(updated.canonicalId) ?? "{}").template).not.toBeNull();
    const vfor = host.upsert({
      inputId: "VForKeyLintLiveness.vue",
      source: ["<template>", '  <ul><li v-for="i in 3">{{ i }}</li></ul>', "</template>"].join(
        "\n",
      ),
      fileKind: "vue",
    });
    expect(host.lint(vfor.canonicalId, null).map((d) => d.rule)).toContain("require-v-for-key");

    // A fresh host fed the clean source agrees — no stale facts or diagnostics.
    const fresh = new VerterHost();
    const cleanResult = fresh.upsert({
      inputId: "DupAttrLintRoute.vue",
      source: CLEAN,
      fileKind: "vue",
    });
    expect(
      (cleanResult.diagnostics?.diagnostics ?? []).filter((d) => d.code === "DuplicateAttribute"),
    ).toEqual([]);
    expect(fresh.lint(cleanResult.canonicalId, RULE_CONFIG).filter((d) => d.rule === RULE)).toEqual(
      [],
    );

    fresh.close();
    host.close();
  });

  it("returns a testing-mode public API that exposes script setup bindings", () => {
    const host = new VerterHost();
    host.upsert({
      inputId: "DebugBindings.vue",
      source: `<script setup lang="ts">
import { ref } from 'vue'
const count = ref(1)
const hidden = ref('secret')
defineExpose({ count })
</script>
<template><div>{{ count }}</div></template>`,
    });

    const publicApi = host.getPublicApi("DebugBindings.vue");
    const testingApi = host.getPublicApi("DebugBindings.vue", "testing");

    expect(publicApi.error).toBeNull();
    expect(testingApi.error).toBeNull();
    expect(publicApi.value?.code).toBeTruthy();
    expect(testingApi.value?.code).toContain("count: typeof count");
    expect(testingApi.value?.code).toContain("hidden: typeof hidden");
    expect(testingApi.value?.code).not.toContain("ref: typeof ref");
    expect(publicApi.value?.code).not.toContain("hidden: typeof hidden");
  });

  it("returns the exact unsafe-enum error and null/null absence controls", () => {
    const host = new VerterHost();
    host.upsert({
      inputId: "UnsafeEnum.vue",
      fileKind: "vue",
      source: `<script setup lang="ts">
enum Unsafe { Value = Math.random() }
defineProps<{ value: Unsafe }>()
</script>`,
    });
    host.upsert({
      inputId: "plain.ts",
      fileKind: "non_sfc",
      source: "export const value = 1",
    });
    const malformedAttrsSource = `<script setup lang="ts" attrs="Attrs.">
import type { Attrs } from './types'
</script><template/>`;
    host.upsert({
      inputId: "MalformedAttrs.vue",
      fileKind: "vue",
      source: malformedAttrsSource,
    });

    expect(host.getPublicApi("UnsafeEnum.vue", "declaration")).toEqual({
      value: null,
      error: {
        code: "tsc-generation",
        detailCode: "unsupported-declaration-shape",
        subject: { kind: "macro", syntaxIndex: 0 },
        declarationShapeReason: "unsupported-enum-shape",
        memberOrdinal: null,
        outcomeKind: null,
        outcomeReason: null,
        outcomeDiagnostic: null,
      },
    });
    expect(host.getPublicApi("Missing.vue", "declaration")).toEqual({
      value: null,
      error: null,
    });
    expect(host.getPublicApi("plain.ts", "declaration")).toEqual({
      value: null,
      error: null,
    });
    const attrsStart = malformedAttrsSource.indexOf("Attrs.");
    expect(host.getPublicApi("MalformedAttrs.vue", "declaration")).toEqual({
      value: null,
      error: {
        code: "tsc-generation",
        detailCode: "unavailable-outcome",
        subject: {
          kind: "scriptSetupAttrs",
          sourceRange: {
            start: attrsStart,
            end: attrsStart + "Attrs.".length,
            encoding: "utf8.v1",
          },
        },
        declarationShapeReason: null,
        memberOrdinal: null,
        outcomeKind: "invalid",
        outcomeReason: "malformed-or-recovered-type-syntax",
        outcomeDiagnostic: null,
      },
    });
  });

  it("returns a source map for a simple Svelte public API", () => {
    const host = new VerterHost();
    host.upsert({
      inputId: "Simple.svelte",
      fileKind: "svelte",
      source: `<script lang="ts">
export let count: number
</script>
<div>{count}</div>`,
    });

    const result = host.getPublicApi("Simple.svelte", "public");
    expect(result).toEqual({
      value: {
        code: expect.any(String),
        sourceMap: expect.any(String),
      },
      error: null,
    });
    const sourceMap = JSON.parse(result.value!.sourceMap!);
    expect(sourceMap.sources).toEqual(["Simple.svelte"]);
    expect(sourceMap.sourcesContent).toEqual([
      `<script lang="ts">
export let count: number
</script>
<div>{count}</div>`,
    ]);
    const code = result.value!.code!;
    const generatedOffset = code.indexOf("count");
    const generatedPrefix = code.slice(0, generatedOffset);
    const generatedLine = generatedPrefix.split("\n").length - 1;
    const generatedColumn = generatedPrefix.length - generatedPrefix.lastIndexOf("\n") - 1;
    const authoredPrefix = sourceMap.sourcesContent[0].slice(
      0,
      sourceMap.sourcesContent[0].indexOf("count: number"),
    );
    const authoredLine = authoredPrefix.split("\n").length - 1;
    const authoredColumn = authoredPrefix.length - authoredPrefix.lastIndexOf("\n") - 1;

    const firstSegment = sourceMap.mappings.split(";")[generatedLine].split(",")[0];
    const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const decoded: number[] = [];
    for (let index = 0; index < firstSegment.length; ) {
      let value = 0;
      let shift = 0;
      let digit: number;
      do {
        digit = alphabet.indexOf(firstSegment[index++]);
        value += (digit & 31) << shift;
        shift += 5;
      } while ((digit & 32) !== 0);
      decoded.push((value & 1) !== 0 ? -(value >> 1) : value >> 1);
    }
    expect(decoded).toEqual([generatedColumn, 0, authoredLine, authoredColumn]);
  });
});

// Tier 6 §8.2 / T9.5 — close-host repeated-spawn lifecycle test.
//
// The suite runs with `concurrent: false` so it does not race with
// other native-host-creating tests in this file (and other files in
// the package) when vitest schedules them in parallel. The
// repeated-close cycle is sensitive to CPU pressure: on Windows,
// each `host.close()` joins and respawns the scheduler driver
// thread, and OS-thread spawn/teardown latency compounds quickly
// when other tests are simultaneously instantiating hosts.
//
// Root-cause investigation (per the brief). The 4-second budget is
// the discriminator. Profiling on Windows showed `host.close()` in
// `verter_session::host_lifecycle::close` calls
// `scheduler.reset()` → `restart_driver()`, which:
//
//   1. Joins the existing scheduler driver thread (~5-50ms).
//   2. Spawns a NEW driver thread (~50-200ms on Windows).
//
// For a host being thrown away the restart is wasted work, but the
// fix lives at the verter_napi/verter_session API boundary: a new
// `dispose()` method that performs cleanup without restarting, OR
// an `is_terminal_close: bool` parameter to `close()`. Both expand
// scope beyond Tier 6 dev-experience. A `TODO(follow-up)` comment
// in `crates/verter_session/src/host_lifecycle.rs::close` documents
// the architectural fix; this test sequencing is the immediate
// hardening that prevents flakes when the package's other tests
// pressure the Windows OS-thread scheduler in parallel.
const isWindowsHost = process.platform === "win32";

describe("VerterHost close lifecycle (Tier 6 §8.2 / T9.5)", { concurrent: false }, () => {
  // The brief's named discriminating test:
  // `windows_close_native_hosts_promptly_serial`. Skipped on
  // non-Windows hosts (NOT vacuously passing — the brief gates the
  // discriminator on `cfg(target_os = "windows")` equivalent).
  it.runIf(isWindowsHost)("windows_close_native_hosts_promptly_serial", { timeout: 10000 }, () => {
    const nativeEntry = require.resolve("./index.js");
    const script = `
      const { VerterHost } = require(${JSON.stringify(nativeEntry)});
      const source = ${JSON.stringify(SFC_INPUT)};
      for (let i = 0; i < 8; i++) {
        const host = new VerterHost();
        host.upsert({ inputId: \`Timed-\${i}.vue\`, source });
        host.close();
      }
      process.stdout.write("closed");
    `;

    const started = Date.now();
    const output = execFileSync(process.execPath, ["-e", script], {
      encoding: "utf8",
      timeout: 4000,
    });
    const elapsedMs = Date.now() - started;

    expect(output).toBe("closed");
    expect(elapsedMs).toBeLessThan(4000);
    expect(elapsedMs).not.toBeGreaterThanOrEqual(4000);
  });

  // Cross-platform companion: even on macOS / Linux the close
  // cycle should complete promptly. This characterizes the
  // baseline behavior so the fix never silently regresses on
  // non-Windows runners. Same script, looser budget (12s) because
  // CI on slow Linux runners (qemu-emulated arm64) needs headroom.
  it("close lets repeated native hosts exit promptly", { timeout: 20000 }, () => {
    const nativeEntry = require.resolve("./index.js");
    const script = `
      const { VerterHost } = require(${JSON.stringify(nativeEntry)});
      const source = ${JSON.stringify(SFC_INPUT)};
      for (let i = 0; i < 8; i++) {
        const host = new VerterHost();
        host.upsert({ inputId: \`Timed-\${i}.vue\`, source });
        host.close();
      }
      process.stdout.write("closed");
    `;

    const started = Date.now();
    const output = execFileSync(process.execPath, ["-e", script], {
      encoding: "utf8",
      timeout: 12000,
    });
    const elapsedMs = Date.now() - started;

    expect(output).toBe("closed");
    expect(elapsedMs).toBeLessThan(12000);
  });
});

describe("component-meta native aliases", () => {
  it("exposes ComponentMetaHost and ComponentMetaSession aliases", () => {
    const native = require("./index.js");

    expect(native.ComponentMetaHost).toBeTypeOf("function");
    expect(native.ComponentMetaSession).toBeTypeOf("function");
    expect(native.ComponentMetaHost).toBe(native.MetaProject);
    expect(native.ComponentMetaSession).toBe(native.MetaSession);
  });

  it("does not expose removed transport benchmark methods on ComponentMetaSession", () => {
    const native = require("./index.js");
    const methods = Object.getOwnPropertyNames(native.ComponentMetaSession.prototype).sort();

    expect(methods).toContain("getComponentMeta");
    expect(methods).not.toContain("getComponentMetaBenchmarkPayloads");
    expect(methods).not.toContain("getComponentMetaFlatbuffersBenchmark");
    expect(methods).not.toContain("getComponentMetaProtobufBenchmark");
    expect(methods).not.toContain("getComponentMetaJsonBenchmark");
  });

  it("exposes synchronous audit binding methods on ComponentMetaSession", () => {
    // The three audit bindings must all be
    // synchronous (no async fn, no Promise-returning NAPI surface).
    const native = require("./index.js");
    const methods = Object.getOwnPropertyNames(native.ComponentMetaSession.prototype).sort();

    expect(methods).toContain("getComponentMetaWithAudit");
    expect(methods).toContain("whyLoadedFromAuditJson");
    expect(methods).toContain("whyInstantiatedFromAuditJson");
  });

  it("accepts scheduler pool sizes on the shared component-meta host config", () => {
    const native = require("./index.js");
    const host = new native.ComponentMetaHost({ schedulerCpuThreads: 1, schedulerIoThreads: 1 });
    host.upsertBase(
      "/scheduler-meta.vue",
      '<script setup lang="ts">defineProps<{ x: string }>()</script>',
    );
    const session = host.openSession();
    expect(session.getComponentMeta("/scheduler-meta.vue")).toBeDefined();
    session.close();
    host.shutdown();
  });

  it.runIf(captured)("getComponentMetaWithAudit throws when the host does not enable audit", () => {
    // Default HostConfig has audit_enabled = false. Calling the audit
    // binding must surface a clear error rather than returning an
    // empty-footprint bundle.
    const native = require("./index.js");
    const host = new native.ComponentMetaHost();
    const session = host.openSession();
    expect(() => session.getComponentMetaWithAudit("/Missing.vue")).toThrow(
      /audit is not enabled/i,
    );
    session.close();
    host.shutdown();
  });

  it.runIf(!captured)(
    "getComponentMetaWithAudit and the walkers report unavailable capture even on an audit-enabled host",
    () => {
      // A default build compiles capture out: an audit-enabled host
      // must say capture is unavailable rather than return a bundle
      // whose record carries no observation.
      const native = require("./index.js");
      const host = new native.ComponentMetaHost({
        auditEnabled: true,
        footprintCapture: true,
      });
      host.upsertBase(
        "/Widget.vue",
        '<script setup lang="ts">\nconst n: number = 1\n</script>\n<template><div>{{ n }}</div></template>',
      );
      const session = host.openSession();
      expect(() => session.getComponentMetaWithAudit("/Widget.vue")).toThrow(CAPTURE_UNAVAILABLE);
      // The plain query is unaffected by capture.
      expect(session.getComponentMeta("/Widget.vue")).toBeInstanceOf(Buffer);
      expect(() => session.whyLoadedFromAuditJson("{}", "/Widget.vue")).toThrow(
        CAPTURE_UNAVAILABLE,
      );
      expect(() =>
        session.whyInstantiatedFromAuditJson("{}", "/Widget.vue", "Widget", "0".repeat(32)),
      ).toThrow(CAPTURE_UNAVAILABLE);
      session.close();
      host.shutdown();
    },
  );

  it.runIf(captured)("napi_get_component_meta_with_audit_returns_populated_footprint", () => {
    // With audit_enabled +
    // footprint_capture on, the binding returns a Buffer containing
    // `{ analysis, record }` JSON with resolution at `analysis.resolution`.
    // The record's `footprint` field MUST be populated (non-null, with at least
    // the structural record-vectors present). A regression that
    // accidentally drops the footprint attach (e.g. miner call gets
    // gated behind a flag that defaults off) surfaces here.
    //
    // Discriminating: `bundle.record.footprint === null` fails the
    // final assertion; a footprint whose structural shape regresses
    // (missing a record-vector) fails the per-lane assertions.
    const native = require("./index.js");
    const host = new native.ComponentMetaHost({
      auditEnabled: true,
      footprintCapture: true,
    });
    host.upsertBase(
      "/Widget.vue",
      '<script setup lang="ts">\nconst n: number = 1\n</script>\n<template><div>{{ n }}</div></template>',
    );
    const session = host.openSession();
    const buffer = session.getComponentMetaWithAudit("/Widget.vue");
    expect(buffer).toBeTruthy();
    const bundle = JSON.parse((buffer as Buffer).toString("utf-8"));
    expect(bundle).toHaveProperty("analysis");
    expect(bundle).not.toHaveProperty("resolution");
    expect(bundle.analysis).toHaveProperty("resolution");
    expect(bundle).toHaveProperty("record");
    expect(bundle.record).toHaveProperty("request_id");
    // u64 fields must be decimal strings.
    expect(typeof bundle.record.request_id).toBe("string");
    expect(bundle.record.request_id).toMatch(/^[0-9]+$/);
    // i64 fields are likewise decimal strings.
    expect(typeof bundle.record.memory.process_rss_delta_bytes).toBe("string");

    // Footprint attach invariant — the plan-required test name
    // specifies "returns populated footprint". The footprint must
    // be non-null with every structural record-vector present as
    // an array (empty is fine for the minimal SFC; the invariant
    // pins the shape, not the content).
    expect(
      bundle.record.footprint,
      "footprint must be attached when audit_enabled + footprint_capture are both on",
    ).not.toBeNull();
    const fp = bundle.record.footprint;
    for (const lane of [
      "vfs_reads",
      "shared_load_reuses",
      "indexed_ready_builds",
      "instantiations",
      "projections",
      "conditional_decisions",
      "substitutions",
      "alias_resolutions",
      "materializations",
    ] as const) {
      expect(Array.isArray(fp[lane]), `footprint.${lane} must be an array`).toBe(true);
    }
    expect(fp).toHaveProperty("derivation_subgraph");
    expect(Array.isArray(fp.derivation_subgraph.nodes)).toBe(true);
    expect(Array.isArray(fp.derivation_subgraph.edges)).toBe(true);

    session.close();
    host.shutdown();
  });

  it.runIf(captured)(
    "whyLoadedFromAuditJson round-trips a provenance chain via the Rust walker",
    () => {
      const native = require("./index.js");
      const host = new native.ComponentMetaHost({
        auditEnabled: true,
        footprintCapture: true,
      });
      host.upsertBase(
        "/Widget.vue",
        '<script setup lang="ts">\nconst n: number = 1\n</script>\n<template><div>{{ n }}</div></template>',
      );
      const session = host.openSession();
      const buffer = session.getComponentMetaWithAudit("/Widget.vue");
      const auditJson = (buffer as Buffer).toString("utf-8");
      const chainJson = session.whyLoadedFromAuditJson(auditJson, "/Widget.vue");
      const chain = JSON.parse(chainJson);
      // Either a complete walk or NotFound — both are valid shapes; the
      // test asserts the walker binding produces a parseable
      // ProvenanceChain JSON regardless of fixture-specific structure.
      expect(chain).toHaveProperty("steps");
      expect(chain).toHaveProperty("terminated");
      expect(chain).toHaveProperty("shared_load_terminals");
      expect(Array.isArray(chain.steps)).toBe(true);
      session.close();
      host.shutdown();
    },
  );

  it.runIf(captured)("napi_audit_json_round_trips_through_typescript_json_parse_stringify", () => {
    // The audit JSON round-trip through
    // `JSON.parse`/`JSON.stringify` is the path the hover / playground
    // consumers take — they stringify, ship over a transport, parse,
    // re-stringify before handing to `whyLoadedFromAuditJson`. This
    // test simulates the round-trip and then exercises the walker.
    //
    // Discriminating: if any field in the audit record fails to
    // round-trip as valid JSON (e.g. a Rust-side change drops a
    // `#[serde(skip)]` onto a required field, or a `u64` is
    // accidentally serialized as a non-string JavaScript Number that
    // loses precision), the re-stringified payload handed to the
    // walker deserializes to a `RustAuditRecord` with missing / wrong
    // fields and the walker either throws or produces a surprise
    // chain shape.
    const native = require("./index.js");
    const host = new native.ComponentMetaHost({
      auditEnabled: true,
      footprintCapture: true,
    });
    host.upsertBase(
      "/Widget.vue",
      '<script setup lang="ts">\nconst n: number = 1\n</script>\n<template><div>{{ n }}</div></template>',
    );
    const session = host.openSession();
    const buffer = session.getComponentMetaWithAudit("/Widget.vue");
    expect(buffer, "audit binding must return a Buffer payload").toBeTruthy();
    const originalJson = (buffer as Buffer).toString("utf-8");

    // Round-trip: parse → stringify.
    const parsed = JSON.parse(originalJson);
    const reStringified = JSON.stringify(parsed);

    // Structural parity: re-parsing the re-stringified form must
    // produce a value deeply equal to the first parse. If the
    // serializer used any non-deterministic key ordering JSON.stringify
    // would collapse it — we still want to guarantee deep equality.
    const reParsed = JSON.parse(reStringified);
    expect(reParsed).toEqual(parsed);

    // The u64-as-string invariant must survive the round-trip.
    expect(typeof reParsed.record.request_id).toBe("string");
    expect(reParsed.record.request_id).toMatch(/^[0-9]+$/);

    // The walker must consume the re-stringified form and produce a
    // ProvenanceChain with the documented shape.
    const chainJson = session.whyLoadedFromAuditJson(reStringified, "/Widget.vue");
    const chain = JSON.parse(chainJson);
    expect(chain).toHaveProperty("steps");
    expect(chain).toHaveProperty("terminated");
    expect(chain).toHaveProperty("shared_load_terminals");
    expect(Array.isArray(chain.steps)).toBe(true);
    expect(Array.isArray(chain.shared_load_terminals)).toBe(true);

    session.close();
    host.shutdown();
  });

  it.runIf(captured)("napi_take_audit_record_called_synchronously_before_promise_resolves", () => {
    // Binding-shape rule: the audit NAPI
    // methods are SYNCHRONOUS. "Promise resolves
    // synchronously" means the binding hands the audit record
    // back on the same call that produced it — NOT that the binding
    // uses `async fn`. This test pins that decision: the Buffer must
    // be observable on the same microtask as the call that produced
    // it, with no Promise-resolution dance required.
    //
    // Discriminating: if someone ships a future refactor that wraps
    // the Rust side in `tokio::spawn` or replaces the sync NAPI
    // binding with an `#[napi(async)]` method, the return type
    // changes from `Buffer | null` to `Promise<Buffer | null>` and
    // the synchronous `instanceof Buffer` check below fails before
    // any `await` resolves.
    const native = require("./index.js");
    const host = new native.ComponentMetaHost({
      auditEnabled: true,
      footprintCapture: true,
    });
    host.upsertBase(
      "/Sync.vue",
      '<script setup lang="ts">\nconst m: number = 2\n</script>\n<template><div>{{ m }}</div></template>',
    );
    const session = host.openSession();

    const result = session.getComponentMetaWithAudit("/Sync.vue");

    // The return value MUST be a Buffer (or null), never a Promise.
    expect(result).not.toBeInstanceOf(Promise);
    expect(
      result === null || Buffer.isBuffer(result),
      "sync NAPI must return Buffer | null on the same tick",
    ).toBe(true);

    // The walker binding on the same session must also be sync.
    const auditJson = (result as Buffer).toString("utf-8");
    const walkerResult = session.whyLoadedFromAuditJson(auditJson, "/Sync.vue");
    expect(walkerResult).not.toBeInstanceOf(Promise);
    expect(typeof walkerResult).toBe("string");

    const walkerInst = session.whyInstantiatedFromAuditJson(
      auditJson,
      "/Sync.vue",
      "Sync",
      "0".repeat(32),
    );
    expect(walkerInst).not.toBeInstanceOf(Promise);
    expect(typeof walkerInst).toBe("string");

    session.close();
    host.shutdown();
  });
});

describe("VerterHost type declarations in sync with native binary", () => {
  // This test ensures that the TypeScript type declarations in index.ts
  // stay in sync with the actual methods exposed by the Rust NAPI binary.
  // It catches regressions like getPublicApi being removed from the TS types
  // but still existing in the native binary.

  // Methods that are intentionally not exposed in the public TS types.
  // They exist in the native binary but are internal / feature-gated.
  const INTERNAL_METHODS = new Set(["getMetrics"]);

  it("every native prototype method should have a TS type declaration", () => {
    const nativeMethods = Object.getOwnPropertyNames(VerterHost.prototype)
      .filter(
        (name) =>
          name !== "constructor" && typeof (VerterHost.prototype as any)[name] === "function",
      )
      .filter((name) => !INTERNAL_METHODS.has(name))
      .sort();

    // These are the methods declared in `export declare class VerterHost` in index.ts.
    // If a new method is added to the Rust NAPI impl, it must be added here AND
    // to the `export declare class VerterHost` block in index.ts.
    const declaredMethods = [
      "analyzeWithAudit",
      "applyBlockOverrides",
      "auditWorkspaceOp",
      "close",
      "computeCrossFileOptimizations",
      "collectResolvableModuleReferenceSpecifiers",
      "compileMany",
      "compileRequest",
      "compileRequests",
      "compileWithAudit",
      "configureProjects",
      "ensureIdeCompiled",
      "getAnalysis",
      "getAuditRecords",
      "getBundlerBatchSummary",
      "getCodeActions",
      "getDocumentStructure",
      "getDocumentSymbols",
      "getIde",
      "getLastAuditRecord",
      "getLintRuleMetadata",
      "getPublicApi",
      "getVirtualFile",
      "isCarrierSourcePath",
      "lint",
      "listVirtualFiles",
      "matchCssSelectors",
      "remove",
      "renderBundlerId",
      "resolve",
      "resolveExports",
      "resolveImport",
      "resolveKnownModuleReferenceDependencies",
      "resolveSymbolWithAudit",
      "resolveTypeWithAudit",
      "setImportDependencies",
      "typeInfoCapabilities",
      "typeInfoWithAudit",
      "upsert",
    ].sort();

    // Check for methods in native binary but missing from TS declarations
    const missingFromTs = nativeMethods.filter((m) => !declaredMethods.includes(m));
    expect(
      missingFromTs,
      `Native methods missing from TS type declarations (update index.ts): ${missingFromTs.join(", ")}`,
    ).toEqual([]);

    // Check for methods in TS declarations but missing from native binary
    const missingFromNative = declaredMethods.filter((m) => !nativeMethods.includes(m));
    expect(
      missingFromNative,
      `TS declarations reference non-existent native methods: ${missingFromNative.join(", ")}`,
    ).toEqual([]);
  });

  it("runtime native module does not export processStyle", () => {
    const native = require("./index.js");
    expect(native).not.toHaveProperty("processStyle");
    expect(native).not.toHaveProperty("ProcessStyleOptions");
    expect(native).not.toHaveProperty("ProcessStyleResult");
    expect(typeof native.processStyle).toBe("undefined");
    expect(typeof native.transformVueStyle).toBe("function");
  });

  it("top-level exports should include the three-way CSS style API and VerterHost", () => {
    const native = require("./index.js");
    expect(typeof native.processStyle).toBe("undefined");
    expect(typeof native.transformVueStyle).toBe("function");
    expect(typeof native.prepareStyleForPreprocessor).toBe("function");
    expect(typeof native.analyzeStyle).toBe("function");
    expect(typeof native.VerterHost).toBe("function");
    expect(typeof native.canonicalizeId).toBe("function");
    expect(typeof native.parseRequestId).toBe("function");
    expect(typeof native.hashBlockContent).toBe("function");
    expect(typeof native.Workspace.prototype.isPackageBacked).toBe("function");
    // The wrapper forwards the binding's capture probe; an omitted
    // forward would leave every capture-aware consumer unable to branch.
    expect(typeof native.captureAvailability).toBe("function");
    expect(["Available", "Unavailable"]).toContain(native.captureAvailability());
    // `compileBatch` does not exist; batch SFC compile is
    // the `host.compileMany` instance method. Negative assertion to
    // catch any future re-export attempt.
    expect((native as { compileBatch?: unknown }).compileBatch).toBeUndefined();
  });

  it("prefers the canonical verter-native binary when loading from dist", () => {
    const indexPath = require.resolve("./index.js");
    // The root wrapper delegates to the NAPI-generated loader at
    // `./dist/index.js`, which is what actually `require`s the `.node`.
    // Evict BOTH the wrapper and the loader from the module cache so the
    // re-require below re-runs the loader's binary resolution (otherwise
    // the cached loader short-circuits and no `.node` is re-loaded).
    const loaderPath = require.resolve("./dist/index.js");
    const nativeNodeModules = Object.keys(require.cache).filter(
      (entry) =>
        entry.includes(`${sep}packages${sep}native${sep}dist${sep}`) && entry.endsWith(".node"),
    );

    delete require.cache[indexPath];
    delete require.cache[loaderPath];
    for (const entry of nativeNodeModules) {
      delete require.cache[entry];
    }

    require("./index.js");

    const loadedNodeModules = Object.keys(require.cache).filter(
      (entry) =>
        entry.includes(`${sep}packages${sep}native${sep}dist${sep}`) && entry.endsWith(".node"),
    );

    expect(loadedNodeModules).toHaveLength(1);
    expect(basename(loadedNodeModules[0])).toMatch(/^verter-native\./);
  });
});

describe("transformVueStyle", () => {
  const SOURCE = ".foo { color: red }";
  // Minimal surgical edit: the scoped-selector rewrite inserts the scope
  // attribute right after the compound, touching NOTHING else — an exact
  // byte pin, not a substring search, so a stray reformat/normalization
  // (e.g. a re-introduced full AST reprint) fails this test.
  const EXPECTED = ".foo[data-v-abc123] { color: red }";

  it("should scope CSS selectors (string input)", () => {
    const result = transformVueStyle(SOURCE, {
      scopeId: "abc123",
      scoped: true,
    });

    expect(result.code).toBe(EXPECTED);
  });

  it("should scope CSS selectors (Buffer input)", () => {
    const result = transformVueStyle(Buffer.from(SOURCE), {
      scopeId: "abc123",
      scoped: true,
    });

    expect(result.code).toBe(EXPECTED);
  });

  it("leaves bytes a Vue-owned transform does not touch identical to the authored input", () => {
    const result = transformVueStyle(SOURCE, {
      scopeId: "abc123",
      scoped: false,
    });

    expect(result.code).toBe(SOURCE);
  });

  it("publishes a requested source map with real multi-point authored coordinates", () => {
    const result = transformVueStyle(SOURCE, {
      scopeId: "abc123",
      scoped: true,
      sourcemap: true,
    });

    expect(result.sourceMap).toBeTypeOf("string");
    const map = JSON.parse(result.sourceMap as string);
    // Not merely "valid JSON with one mapped token" — sourcesContent must
    // be the AUTHORED bytes (not an intermediate stage's), and there must
    // be more than one distinct authored-source column mapped, proving
    // real per-position data rather than a placeholder token.
    expect(map.sourcesContent).toEqual([SOURCE]);
    const decoded = decodeMappings(map.mappings as string);
    const authoredColumns = new Set(decoded.filter((seg) => seg.length >= 4).map((seg) => seg[3]));
    expect(authoredColumns.size).toBeGreaterThanOrEqual(2);
  });

  it("publishes no source map when none was requested", () => {
    const result = transformVueStyle(SOURCE, {
      scopeId: "abc123",
      scoped: true,
    });

    expect(result.sourceMap).toBeUndefined();
  });

  it("reports an empty refusals list on an ordinary successful transform", () => {
    const result = transformVueStyle(SOURCE, {
      scopeId: "abc123",
      scoped: true,
    });

    expect(result.refusals).toEqual([]);
  });

  it("surfaces a per-selector soft refusal instead of silently dropping content", () => {
    // The scoped-selector stage refuses `.bad { color red; }` (an untrusted,
    // malformed rule) but still publishes `.good` — the tolerant, per-rule
    // disposition `cascade_output_is_publishable` deliberately does not
    // refuse the whole call over. A caller that never inspects `refusals`
    // ships the dropped `.bad` rule with zero signal.
    const source = ".good { color: red } .bad { color red; }";
    const result = transformVueStyle(source, {
      scopeId: "abc123",
      scoped: true,
    });

    expect(result.code).toContain(".good[data-v-abc123]");
    expect(result.code).not.toContain(".bad");
    expect(result.refusals.length).toBeGreaterThan(0);
    expect(result.refusals[0]).toContain("UntrustedRewriteTarget");
  });

  it("binds NAPI transformVueStyle output to the pinned Vue compileStyle oracle", () => {
    const cases: Array<{ name: string; source: string; forbidden: string[] }> = [
      { name: "compound", source: ".foo { color: red }", forbidden: [] },
      { name: "deep", source: ".host :deep(.inner) { color: red; }", forbidden: [":deep("] },
      {
        name: "global",
        source: ".foo :global(.bar) { color: red; }",
        forbidden: [":global(", ".foo"],
      },
      {
        name: "keyframes",
        source:
          "@keyframes fade { from { opacity: 0; } to { opacity: 1; } } .x { animation-name: fade; }",
        forbidden: ["@keyframes fade {"],
      },
      { name: "vbind", source: ".box { color: v-bind(primary); }", forbidden: ["v-bind("] },
    ];
    for (const cse of cases) {
      const result = transformVueStyle(cse.source, { scopeId: "abc123", scoped: true });
      const oracle = vueOracle(cse.source, "abc123", true);
      expect(cssTokens(result.code), cse.name).toEqual(cssTokens(oracle));
      for (const needle of cse.forbidden) {
        expect(result.code, `${cse.name} still contains ${needle}`).not.toContain(needle);
      }
      if (cse.name !== "global") {
        expect(result.code, cse.name).toContain("[data-v-abc123]");
      } else {
        expect(result.code, cse.name).not.toContain("[data-v-abc123]");
      }
      expect(result.code).not.toContain("#00f");
    }
    const passthrough = ".plain { color: #ff0000; }";
    const untouched = transformVueStyle(passthrough, { scopeId: "abc123", scoped: false });
    expect(untouched.code).toBe(passthrough);
    expect(untouched.code).not.toContain("[data-v-");
    expect(untouched.code).toContain("#ff0000");
    expect(untouched.code).not.toContain("#f00");
  });
});

/** Minimal VLQ mappings decoder — one segment array per mapping entry. */
function decodeMappings(mappings: string): number[][] {
  const BASE64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const segments: number[][] = [];
  for (const group of mappings.split(";")) {
    if (!group) continue;
    for (const raw of group.split(",")) {
      if (!raw) continue;
      const values: number[] = [];
      let value = 0;
      let shift = 0;
      for (const ch of raw) {
        const digit = BASE64.indexOf(ch);
        const cont = digit & 32;
        const bits = digit & 31;
        value += bits << shift;
        if (cont) {
          shift += 5;
          continue;
        }
        const negate = value & 1;
        value >>>= 1;
        values.push(negate ? -value : value);
        value = 0;
        shift = 0;
      }
      segments.push(values);
    }
  }
  return segments;
}

/** Resolve the ABSOLUTE authored `[srcLine, srcCol]` of the segment covering
 *  generated `(line, column)` — VLQ deltas for source positions accumulate
 *  across lines, generated columns reset per line. Returns `null` when no
 *  mapped segment covers the position (unmapped generated bytes). */
function mappingAt(mappings: string, line: number, column: number): [number, number] | null {
  const BASE64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const groups = mappings.split(";");
  let sourceLine = 0;
  let sourceColumn = 0;
  let covering: [number, number] | null = null;
  for (let groupIndex = 0; groupIndex <= line && groupIndex < groups.length; groupIndex++) {
    const group = groups[groupIndex];
    if (!group) continue;
    let generatedColumn = 0;
    for (const raw of group.split(",")) {
      if (!raw) continue;
      const values: number[] = [];
      let value = 0;
      let shift = 0;
      for (const ch of raw) {
        const digit = BASE64.indexOf(ch);
        const cont = digit & 32;
        const bits = digit & 31;
        value += bits << shift;
        if (cont) {
          shift += 5;
          continue;
        }
        const negate = value & 1;
        value >>>= 1;
        values.push(negate ? -value : value);
        value = 0;
        shift = 0;
      }
      generatedColumn += values[0] ?? 0;
      if (values.length >= 4) {
        sourceLine += values[2];
        sourceColumn += values[3];
        if (groupIndex === line && generatedColumn <= column) {
          covering = [sourceLine, sourceColumn];
        }
      } else if (groupIndex === line && generatedColumn <= column) {
        // A 1-field segment marks generated bytes unmapped from here.
        covering = null;
      }
    }
  }
  return covering;
}

describe("collectModuleSpecifiers", () => {
  it("lists what the source names, and nothing from its text", () => {
    const source = `import type { A } from "@/a";
export * from './b';
declare const c: typeof import("c/d")["default"];
declare const text: 'import("e")'; // from "f"
`;
    for (const code of [source, Buffer.from(source)]) {
      expect(collectModuleSpecifiers(code)).toEqual(["@/a", "./b", "c/d"]);
    }
    expect(collectModuleSpecifiers("export {}")).toEqual([]);
    expect(collectModuleSpecifiers('import { from "a"')).toBeNull();
  });
});

describe("host identity exports", () => {
  it("canonicalizeId answers the host canonical id", () => {
    expect(canonicalizeId("C:\\proj\\App.vue?vue&type=script&lang.ts")).toBe("c:/proj/App.vue");
  });

  it("parseRequestId reads the request grammar without a host", () => {
    expect(parseRequestId("./Comp.vue?vue&type=style&index=0&scoped&lang.module.css")).toEqual({
      nodeKind: { kind: "style", index: 0 },
      marker: "vue",
      lang: "module.css",
      scoped: true,
      rawPath: "./Comp.vue",
    });
    expect(parseRequestId("./Comp.vue?vue&verter&type=script")).toEqual({
      rejected: "both-markers",
      rawPath: "./Comp.vue",
    });
    expect(parseRequestId("./App.vue?vue")).toEqual({
      rejected: "marker-without-type",
      rawPath: "./App.vue",
      marker: "vue",
    });
  });

  it("hashBlockContent hashes a string and its UTF-8 bytes alike", () => {
    const code = '.wave::after { content: "\u{1F30A}"; }';
    const token = hashBlockContent(code);
    expect(token).toMatch(/^sha256:/);
    expect(hashBlockContent(Buffer.from(code))).toBe(token);
  });

  it("upsert reports the content hash of the registered source", () => {
    const host = new VerterHost();
    const first = host.upsert({ inputId: "/src/a.ts", source: "export const a = 1;\n" });
    const same = host.upsert({ inputId: "/src/b.ts", source: "export const a = 1;\n" });
    expect(first.contentHash).toMatch(/^[0-9a-f]{32}$/);
    expect(same.contentHash).toBe(first.contentHash);
  });
});

describe("prepareStyleForPreprocessor", () => {
  it("rewrites v-bind() before an external preprocessor would run (SCSS dialect)", () => {
    const result = prepareStyleForPreprocessor(".foo { color: v-bind(primary); }", {
      scopeId: "abc123",
      dialect: "scss",
    });

    expect(result.code).toContain("var(--abc123-primary)");
    expect(result.vBindVars).toEqual([{ expression: "primary", varName: "--abc123-primary" }]);
  });
});

describe("analyzeStyle", () => {
  it("lists static and CSS-Modules classes without rewriting bytes", () => {
    const source = ".btn { color: red; } .card { display: flex; }";
    const result = analyzeStyle(source, { scopeId: "abc123" });

    expect(result).not.toHaveProperty("code");
    expect(Object.keys(result).sort()).toEqual(["moduleClasses", "staticClasses"]);
    expect(result.staticClasses).toEqual(["btn", "card"]);
    expect(result.moduleClasses).toHaveLength(2);
    const btnHash = result.moduleClasses.find(([name]) => name === "btn")?.[1];
    expect(btnHash).toBeDefined();
    expect(btnHash).not.toBe("btn");

    // Discriminator: a Vue-owned rewrite of the same bytes DOES change them.
    const rewritten = transformVueStyle(source, { scopeId: "abc123", scoped: true });
    expect(rewritten.code).not.toBe(source);
    expect(rewritten.code).toContain(".btn[data-v-abc123]");
  });
});

// =============================================================================
// VerterHost.compileMany E2E
// =============================================================================

describe("VerterHost.compileMany", () => {
  it("compiles a single SFC end-to-end", () => {
    const host = new VerterHost();
    const r = host.compileMany(
      [{ canonicalId: "/A.vue", source: "<template><div>x</div></template>" }],
      {},
    );
    expect(r).toHaveLength(1);
    expect(r[0].errors).toEqual([]);
    expect(r[0].code.length).toBeGreaterThan(0);
    expect(r[0].canonicalId).toBe("/A.vue");
    expect(r[0].cacheHit).toBe(false);
  });

  it("isolates per-file errors", () => {
    const host = new VerterHost();
    const r = host.compileMany(
      [
        { canonicalId: "/A.vue", source: "<template><div>good</div></template>" },
        { canonicalId: "/B.vue", source: "<template><div>{{ unclosed </template>" },
        { canonicalId: "/C.vue", source: "<template><div>also good</div></template>" },
      ],
      {},
    );
    expect(r).toHaveLength(3);
    expect(r[0].errors).toEqual([]);
    expect(r[1].errors.length).toBeGreaterThanOrEqual(1);
    expect(r[2].errors).toEqual([]);
  });

  it("warm-hits compile_cache on second call", () => {
    const host = new VerterHost();
    const inputs = [{ canonicalId: "/A.vue", source: "<template><div>x</div></template>" }];
    const r1 = host.compileMany(inputs, {});
    const r2 = host.compileMany(inputs, {});
    expect(r1[0].cacheHit).toBe(false);
    expect(r2[0].cacheHit).toBe(true);
    expect(r1[0].code).toBe(r2[0].code);
  });

  it("reports a content-addressed warm hit on the second Content call", () => {
    // A production host (dev mode off) is required: the default dev host
    // fires HasDevLastGood and downgrades every Content request to
    // Stateless, which never warm-hits. A fact-free SFC under a Content
    // request runs as Content and publishes a content-addressed entry.
    const host = new VerterHost({ devMode: false, compileErrorPolicy: "strict" });
    const inputs = () => [
      {
        canonicalId: "/W.vue",
        source:
          '<script setup lang="ts">const n = 1</script><template><div>{{ n }}</div></template>',
        requestedMode: "content" as const,
      },
    ];
    const r1 = host.compileMany(inputs(), {});
    expect(r1[0].actualMode).toBe("content");
    expect(r1[0].cacheHit).toBe(false);

    const r2 = host.compileMany(inputs(), {});
    expect(r2[0].actualMode).toBe("content");
    // The content-addressed warm hit is invisible to a session-slot-only
    // probe; sourcing cacheHit from the compile response makes it true.
    expect(r2[0].cacheHit).toBe(true);
  });

  it("carries the true downgraded mode on a Content compile error", () => {
    // defineProps<Props>() makes Props a macro type dep (HasMacroTypeDeps),
    // and importing the missing './missing' module makes the compile fail.
    // A Content request downgrades to Stateless for HasMacroTypeDeps before
    // erroring, so the error entry must report the real mode + reason.
    const host = new VerterHost({ devMode: false, compileErrorPolicy: "strict" });
    const r = host.compileMany(
      [
        {
          canonicalId: "/E.vue",
          source:
            "<script setup lang=\"ts\">\nimport type { Props } from './missing';\ndefineProps<Props>();\n</script>\n<template><div/></template>",
          requestedMode: "content" as const,
        },
      ],
      {},
    );
    expect(r[0].errors.length).toBeGreaterThanOrEqual(1);
    expect(r[0].requestedMode).toBe("content");
    // An error arm that reset to the requested mode would report "content"
    // and no reason; reading the compile-failure payload reports the truth.
    expect(r[0].actualMode).toBe("stateless");
    expect(r[0].downgradeReason).toBe("HasMacroTypeDeps");
  });

  it("accepts priority='interactive'", () => {
    const host = new VerterHost();
    const r = host.compileMany(
      [{ canonicalId: "/A.vue", source: "<template><div>x</div></template>" }],
      { priority: "interactive" },
    );
    expect(r[0].errors).toEqual([]);
  });

  it("rejects invalid priority", () => {
    const host = new VerterHost();
    expect(() =>
      host.compileMany(
        [{ canonicalId: "/A.vue", source: "<template></template>" }],
        // @ts-expect-error — testing runtime validation of an invalid string
        { priority: "urgent" },
      ),
    ).toThrow(/invalid priority/);
  });

  // hostCpuThreads is a real, typed (`u32`) field on the NAPI host
  // config: `FfiHostConfig → HostConfig` forwarding and the
  // `Option<usize>::filter(|&n| n > 0).unwrap_or(available_parallelism)`
  // pool-sizing resolution are characterised Rust-side by
  // `verter_ffi::convert::tests::host_cpu_threads_forwards_to_host_config`
  // and `verter_session::host_compile_tests::host_cpu_threads_some_{zero,explicit}_*`
  // (which read the resolved worker count via `pool_thread_count()`).
  // The JS surface exposes no pool introspection, so this spec's only
  // honest job is to pin the *wire/type surface*: that `hostCpuThreads`
  // is a real NAPI-decoded `u32` field, not an ignored extra key.
  //
  // DISCRIMINATION (the reason each test below pairs a valid value with a
  // bad-typed one): napi-derive emits `let hostCpuThreads: Option<u32> =
  // obj.get("hostCpuThreads")?` during constructor-argument binding. An
  // absent or `undefined` key yields `None`; a present value is decoded
  // through `u32::from_napi_value` → `napi_get_value_uint32`, which
  // returns `napi_number_expected` (and throws) for any non-number JS type.
  // If `hostCpuThreads` were dropped
  // from `NapiHostConfig`, no `obj.get("hostCpuThreads")` would be
  // generated, the bad value would be an ignored extra key, the
  // constructor would NOT throw, and the `toThrow()` arm would FAIL —
  // which is exactly the wire regression these tests exist to catch.
  // (Removing the field from the `HostConfig` TS type independently
  // breaks the valid-construction lines under any spec typecheck.)
  it("accepts hostCpuThreads = 2 (valid u32) and rejects a non-numeric value", () => {
    const host = new VerterHost({ hostCpuThreads: 2 });
    const r = host.compileMany(
      [{ canonicalId: "/host-cpu-threads-2.vue", source: "<template><div>x</div></template>" }],
      {},
    );
    expect(r).toHaveLength(1);
    expect(r[0].errors).toEqual([]);
    expect(r[0].code.length).toBeGreaterThan(0);

    expect(
      // @ts-expect-error — exercising NAPI runtime rejection of a non-numeric hostCpuThreads
      () => new VerterHost({ hostCpuThreads: "nope" }),
    ).toThrow();
  });

  it("accepts hostCpuThreads = 0 (documented Some(0)→None normalisation) and rejects a non-numeric value", () => {
    // Documented contract: Some(0) is normalised to None so a
    // misconfigured caller still gets a working host pool. 0 is a valid
    // u32, so the wire accepts it and compileMany completes.
    const host = new VerterHost({ hostCpuThreads: 0 });
    const r = host.compileMany(
      [{ canonicalId: "/host-cpu-threads-0.vue", source: "<template><div>x</div></template>" }],
      {},
    );
    expect(r).toHaveLength(1);
    expect(r[0].errors).toEqual([]);
    expect(r[0].code.length).toBeGreaterThan(0);

    // Same wire discriminator as above: a non-numeric value makes
    // `napi_get_value_uint32` return `NumberExpected`. (A negative JS
    // *number* would NOT discriminate — `napi_get_value_uint32` coerces
    // it via ToUint32 rather than throwing — so we use a non-number type.)
    // Dropping the field makes this an ignored key → no throw → FAILS.
    expect(
      // @ts-expect-error — exercising NAPI runtime rejection of a non-numeric hostCpuThreads
      () => new VerterHost({ hostCpuThreads: {} }),
    ).toThrow();
  });

  it("accepts explicit scheduler CPU and I/O pool sizes", () => {
    const host = new VerterHost({ schedulerCpuThreads: 1, schedulerIoThreads: 1 });
    const upsert = host.upsert({
      inputId: "/scheduler-pool-sizes.vue",
      source: "<template><div>x</div></template>",
    });
    expect(upsert.changed).toBe(true);
    expect(
      host.getVirtualFile({
        canonicalId: upsert.canonicalId,
        nodeKind: { kind: "main" },
      }),
    ).not.toBeNull();

    expect(
      // @ts-expect-error — exercising NAPI runtime rejection of a non-numeric scheduler size
      () => new VerterHost({ schedulerCpuThreads: "nope" }),
    ).toThrow();
    expect(
      // @ts-expect-error — exercising NAPI runtime rejection of a non-numeric scheduler size
      () => new VerterHost({ schedulerIoThreads: {} }),
    ).toThrow();
  });
});

describe("CSS selector-structure boundary", () => {
  it("an unstructurable selector is skipped, not re-parsed", () => {
    const host = new VerterHost();
    const source = `<template><div class="card">x</div></template>
<style lang="scss">
.card { color: red; }
.foo#{$x} { color: blue; }
</style>`;
    const result = host.upsert({
      inputId: "Skip.vue",
      source,
      fileKind: "vue",
    });
    const analysisJson = host.getAnalysis(result.canonicalId);
    expect(analysisJson).not.toBeNull();
    const analysis = JSON.parse(analysisJson as string) as {
      styles: Array<{ css?: { selectors: Array<{ text: string; structure?: unknown }> } }>;
    };
    const selectors = analysis.styles[0]?.css?.selectors ?? [];
    expect(
      selectors.some((selector) => selector.text === ".card" && selector.structure != null),
    ).toBe(true);
    expect(selectors.some((selector) => selector.structure == null)).toBe(true);

    const before = parseSelectorThreadInvocations();
    const matches = host.matchCssSelectors(result.canonicalId);
    expect(
      parseSelectorThreadInvocations() - before,
      "the native boundary must skip, not re-parse, structure-less selectors",
    ).toBe(0);
    expect(matches.some((row) => row.selectorText === ".card")).toBe(true);
    expect(matches.every((row) => row.selectorText !== ".foo#{$x}")).toBe(true);
  });
});
