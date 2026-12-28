# @verter/native

::: warning Pre-Release
Verter is pre-release software. APIs may change between releases — see the [API Stability](/api-stability) document.
:::

Native Node.js bindings via NAPI-RS. Provides high-performance SFC compilation for build tools and servers.

## Installation

```bash
pnpm add @verter/native
```

The correct platform-specific binary is automatically selected at runtime via optional dependencies. No additional configuration is needed.

## Platform Support

| Platform | Architecture  | Package                           |
| -------- | ------------- | --------------------------------- |
| Windows  | x64           | `@verter/native-win32-x64-msvc`   |
| Windows  | ia32          | `@verter/native-win32-ia32-msvc`  |
| Windows  | ARM64         | `@verter/native-win32-arm64-msvc` |
| macOS    | Universal     | `@verter/native-darwin-universal` |
| macOS    | x64           | `@verter/native-darwin-x64`       |
| macOS    | ARM64         | `@verter/native-darwin-arm64`     |
| Linux    | x64 (glibc)   | `@verter/native-linux-x64-gnu`    |
| Linux    | x64 (musl)    | `@verter/native-linux-x64-musl`   |
| Linux    | ARM64 (glibc) | `@verter/native-linux-arm64-gnu`  |
| Linux    | ARM64 (musl)  | `@verter/native-linux-arm64-musl` |

## API

### `new Workspace(roots)`

Creates a workspace backed by the Rust VFS. The workspace is the **sole authority** for file access — no `fs` module is used in any JS package.

All file I/O methods are **async** (run on the libuv thread pool):

```ts
import { Workspace, VerterHost } from "@verter/native";

const ws = new Workspace(["/path/to/project"]);

// File access
const content = await ws.readFile("/src/App.vue"); // string | null
const exists = await ws.fileExists("/src/App.vue"); // boolean
const entries = await ws.readDir("/src"); // {path, isDir}[]
const files = await ws.walk("/src", ["node_modules"], [".vue", ".ts"]); // string[]

// File writes
await ws.writeFile("/src/new.ts", "export const x = 1;");
await ws.deleteFile("/src/old.ts");

// Context-aware import resolution
const resolved = await ws.resolveImport("/src/App.vue", "./Child.vue");
// phase: "codegen" | "provider"  —  kind: "esm" | "type" | "require" | "src"
const types = await ws.resolveImport("/src/App.vue", "pkg", "provider", "type");
// A type request answers the declaration: "./video.js" resolves to "./video.d.ts"
// when one sits beside it.

// Whether a file belongs to an installed package rather than to the workspace
const fromPackage = ws.isPackageBacked("/project/node_modules/pkg/index.d.ts"); // boolean

// Project configuration from a tsconfig: the native loader reads its
// compiler options and its files/include/exclude membership (the program's
// root files, in authored order). Explicit fields below layer on top.
ws.configureProjects([
  { root: "/project", workspaceRoot: "/project", tsconfigPath: "/project/tsconfig.json" },
]);

// Without `tsconfigPath` the project is unconfigured: it owns every file
// under `root` (match-all) and carries only the explicit options given.
ws.configureProjects([
  {
    root: "/project",
    workspaceRoot: "/project",
    compilerOptions: {
      baseUrl: ".",
      // NOTE: an ordered array of { pattern, targets } — not a tsconfig-style object map.
      paths: [{ pattern: "@/*", targets: ["src/*"] }],
    },
  },
]);
```

### `VerterHost.withWorkspace(config, workspace)`

Creates a `VerterHost` backed by a workspace. The workspace handles all file access and import resolution.

```ts
const ws = new Workspace(['/path/to/project'])
// configure first
ws.configureProjects([{ root: '/path/to/project', workspaceRoot: '/path/to/project' }])
const host = VerterHost.withWorkspace({ devMode: true }, ws)
```

### `processStyle(css, options)`

Process a CSS style block: apply scoping, CSS modules, and `v-bind()` replacement.

Called by the unplugin after preprocessing SCSS/Less/Stylus to valid CSS. For plain CSS blocks, the Rust compiler handles this inline during compilation.

```ts
import { processStyle } from "@verter/native";

const result = processStyle(css, {
  scopeId: "a4f2eed6",
  scoped: true,
});
// result.code — transformed CSS
// result.moduleClasses — CSS module mappings
// result.vBindVars — replaced v-bind() expressions
```

**Parameters:**

- `css` (`string | Buffer`) -- Valid CSS as a string or Buffer (UTF-8 bytes)
- `options` (`ProcessStyleOptions`) -- Processing options

**Returns:** `ProcessStyleResult`

### `transformVueStyle(css, options)`

Runs Vue's v-bind + CSS-Modules + scoped-selector cascade over CSS the caller already treats as plain (already preprocessed, if it originated as SCSS/Less/Stylus).

```ts
import { transformVueStyle } from "@verter/native";

const result = transformVueStyle(css, {
  scopeId: "a4f2eed6",
  scoped: true,
});
// result.code — transformed CSS
// result.sourceMap — JSON source map (only when `sourcemap: true` was requested)
// result.moduleClasses — CSS module mappings
// result.vBindVars — replaced v-bind() expressions
// result.refusals — per-selector soft refusals (empty on ordinary success)
```

**Parameters:**

- `css` (`string | Buffer`) -- Valid CSS as a string or Buffer (UTF-8 bytes)
- `options` (`TransformVueStyleOptions`) -- Processing options

**Returns:** `TransformVueStyleResult`

### `prepareStyleForPreprocessor(css, options)`

Rewrites `v-bind()` in AUTHORED (possibly non-CSS) style content, before handing it to an external SCSS/Less/Stylus preprocessor.

```ts
import { prepareStyleForPreprocessor } from "@verter/native";

const result = prepareStyleForPreprocessor(css, {
  scopeId: "a4f2eed6",
  dialect: "scss",
});
// result.code — authored code with v-bind() rewritten to var(--scope-hash)
// result.vBindVars — replaced v-bind() expressions
```

**Parameters:**

- `css` (`string | Buffer`) -- Authored style content as a string or Buffer (UTF-8 bytes)
- `options` (`PrepareStyleForPreprocessorOptions`) -- Processing options

**Returns:** `PrepareStyleForPreprocessorResult`

### `analyzeStyle(css, options)`

Read-only style facts — no rewrite. Static class names and CSS-Modules would-be hashed names.

```ts
import { analyzeStyle } from "@verter/native";

const result = analyzeStyle(css, { scopeId: "a4f2eed6" });
// result.staticClasses — every complete static class selector
// result.moduleClasses — CSS-Modules would-be hashed name for each
```

**Parameters:**

- `css` (`string | Buffer`) -- Valid CSS as a string or Buffer (UTF-8 bytes)
- `options` (`AnalyzeStyleOptions`) -- Analysis options

**Returns:** `AnalyzeStyleResult`

### `canonicalizeId(raw)`

Returns the host's canonical id for a path or bundler request id: forward
slashes, a lower-case Windows drive letter, no extended-length prefix
(`//?/UNC/server/share/App.vue` keeps its server and share as
`//server/share/App.vue`), no query and no virtual-file suffix. Use it where no
host is at hand; with a host, `upsert(...).canonicalId` and
`resolve(...).canonicalId` give the same id.

```ts
import { canonicalizeId } from "@verter/native";

canonicalizeId("C:\\proj\\src\\App.vue?vue&type=script&lang.ts"); // "c:/proj/src/App.vue"
```

### `parseRequestId(raw)`

Reads a raw request id with the host's id grammar and no host: the node it
names, its `marker`, `lang`, `scoped`, `rawPath` and custom `blockType`, or
the same `{ rejected, rawPath, marker? }` refusal `host.resolve` returns. It
carries no canonical id and no host metadata.

### `hashBlockContent(code)`

Returns the host's content token (`sha256:<hex>`) for a block's code: the
`codeHash` a block override carries. `code` is a string or a Buffer of UTF-8
bytes.

### `collectModuleSpecifiers(code)`

Lists what the imports, exports, `import(...)` and `require(...)` of a
TypeScript source name, in source order. `code` is a string or a Buffer of UTF-8
bytes. Returns `null` when the source does not parse cleanly.

```ts
import { collectModuleSpecifiers } from "@verter/native";

collectModuleSpecifiers('import type { Row } from "./types";'); // ["./types"]
```

### `VerterHost`

In-memory virtual file host for multi-file compilation with caching and dependency tracking. This is the primary API for build tools that need to compile multiple `.vue` files with cross-file awareness.

```ts
import { VerterHost } from "@verter/native";

const host = new VerterHost({
  devMode: false,
  analysisLevel: "full",
});
```

#### `host.resolve(rawId)`

Resolve a raw module ID (e.g., a virtual file request like `App.vue?vue&type=style&index=0&scoped&lang.css`) into a canonical ID, node kind and the facets the request carries.

```ts
const resolved = host.resolve("App.vue?vue&type=style&index=0&scoped&lang.css");
// resolved.canonicalId — 'App.vue'
// resolved.nodeKind — { kind: 'style', index: 0 }
// resolved.marker — 'vue' (absent for a main request)
// resolved.lang — 'css' (from `lang.<ext>` or `lang=<ext>`; may be dotted, as in `module.css`)
// resolved.scoped — true
// resolved.rawPath — 'App.vue', the text before the query, as received
// resolved.blockType — the `type` of a custom block request (`?vue&type=i18n&index=0` gives 'i18n'); absent otherwise
// resolved.bundlerId — full virtual file ID for the bundler
// resolved.lspId — LSP-compatible URI
```

A request without a marker (`vue` or `verter`) is a main request, whatever else its query carries. Tokens the grammar does not own (`inline`, `used`, `t=…`) are ignored. The rendered `bundlerId` carries the marker of the carrier's language and, on script and style ids, `lang.<ext>` last.

A request the grammar rejects resolves to `{ rejected, rawPath, marker? }` (the path before the query, and the marker when the request carries one kind), where `rejected` is one of `"both-markers"`, `"marker-without-type"`, `"repeated-owned-key"` (a repeated marker, `type` or `index`), `"invalid-index"` (an `index` that is not a non-negative integer) and `"unknown-virtual-suffix"` (an LSP-format id with an unknown suffix).

**Returns:** `HostResolvedId | HostRejectedId`

#### `host.upsert(request)`

Register or update a file in the host. Handles parsing, caching, and change detection. Returns detailed information about what changed.

```ts
const result = host.upsert({
  inputId: "/path/to/App.vue",
  source: sfcSource, // string or Buffer
});
// result.canonicalId — resolved canonical ID
// result.changed — whether content actually changed
// result.sliceChanges — which blocks (script/template/style) changed
// result.externalSourceRequests — external src= attributes to resolve
// result.moduleReferences — import/require sites for dependency tracking
// result.diagnostics — parse-time diagnostics
```

**`HostUpsertRequest` fields:**

| Field         | Type               | Description                                   |
| ------------- | ------------------ | --------------------------------------------- |
| `inputId`     | `string`           | File path or identifier                       |
| `source`      | `string \| Buffer` | SFC source code (Buffer avoids UTF-16 decode) |
| `canonicalId` | `string?`          | Override canonical ID                         |
| `fileKind`    | `string?`          | `"vue"`, `"non_sfc"`, `"text"`, etc.          |
| `aliases`     | `string[]?`        | Additional IDs that resolve to this file      |

**Returns:** `HostUpdateResult`

`HostUpdateResult.moduleReferences` is the shared dependency-tracking surface for non-IDE consumers. Each reference reports:

- `analyzability: "exact"` when there is one literal specifier
- `analyzability: "finiteSet"` when static analysis found a bounded candidate set
- `analyzability: "unknownDynamic"` when the import is too dynamic to resolve safely

Only the exact and finite-set cases should feed dependency resolution. Unknown dynamic imports are intentionally left unresolved.

#### `host.compileRequest(canonicalId, request)`

Executes a typed request against a source already registered by `upsert()`.
Returns one complete product row per requested kind, in request order. A
decode, admission, or compile refusal throws; no partial response is returned.

```ts
const source = `<template><h1>Hello</h1></template>`;
const { canonicalId } = host.upsert({
  inputId: "/src/App.vue",
  source: Buffer.from(source),
});

const response = host.compileRequest(canonicalId, {
  framework: "vue",
  identity: { filename: canonicalId, isProduction: false, forceJs: false },
  products: [{ kind: "runtimeClient", runtimeSourceMap: true }],
  options: {
    backend: "inferred",
    ssr: false,
    isCustomElement: [],
    babelParserPlugins: [],
  },
});
```

#### `host.compileRequests(inputs, options?)`

Registers each input's `Buffer` source and executes its typed request. The
result preserves input order and contains either `response` or a typed
`failure` per entry. Missing/wrong fields, invalid UTF-8, request decode
refusals, and canonical request construction refusals fail only their own entry
as `binding`; valid siblings still execute. Invalid batch-level options
(including unknown keys) or a non-array/oversized outer input throw before
execution.

The isolation covers a compiler panic too: entries are executed on the host's
own CPU pool through the same batch coordinator the profile-bearing
`compileMany()` route uses, so a panic while compiling one input becomes that
entry's `host` failure (diagnostic code `HOST_COMPILE_REQUEST_PANIC`) and every
sibling keeps its response. Every own-property rule this route states applies
to the entry wrapper as well as to what it wraps: `canonicalId`, `source` and `request`
are read as OWN enumerable properties, so
`Object.create({ canonicalId, source, request })` is an entry that states
none of them and fails as a missing field. The wrapper is CLOSED for the same
reason the batch options and the request graph are: an own key that is not one
of the three is refused by name, so `{ canonicalId, source, requst }` reports
``unknown field `requst``` rather than silently reading as a missing
`request`. Batch options behave the same way — an inherited `priority` is
ignored rather than honoured, matching how the request graph itself treats a
prototype key.

Each input's `canonicalId` is normalized the same way every other host route
normalizes an id — a Windows drive letter lowercases, backslashes become
slashes, a bundler query tail (`?vue&type=script`) and a `\?\`
extended-length prefix are stripped, surrounding whitespace is trimmed, and a
registered alias resolves to its canonical. So `D:\src\App.vue`,
`/src/App.vue?vue&type=style` and `/src/App.vue` are accepted as written, and
each entry reports the NORMALIZED id in its `canonicalId`. Correlate results by
position, or by the id the entry reports — not by string-comparing the id you
passed in.

**Two budgets, two scopes.** The decoded-value cap is per entry — the counter
resets between entries, so a request graph that exhausts it fails only that
entry, as a `binding` failure, and every later entry decodes normally. The
retained-byte budget is per CALL and fixed at 64 MiB across every entry's
`canonicalId`, `source` bytes and request graph. Its counter never resets, so
once it is exhausted every REMAINING entry is refused too — but each refusal is
still that entry's own `binding` failure, naming its index and saying the
ceiling is aggregate, and the entries that decoded before it was reached still
compile and still answer. The call never throws for a full budget, and it never
discards a sibling's work.

A SINGLE payload larger than the whole 64 MiB ceiling is a different failure and
is reported as one: it could not fit an empty budget either, so it is refused by
its own size, the aggregate counter is untouched, and every sibling — before and
after — still decodes and compiles. Only a call that genuinely ran out of room
refuses its remaining entries, and that refusal names the bytes the call is
actually holding.

The ceiling has no runtime override: it is a compile-time constant. A
whole-project batch of average-sized SFCs can reach 64 MiB well before the
65 536-entry outer cap, so size batches for it rather than relying on the entry
cap alone; the trailing refusals name the index where the budget ran out, which
is where a follow-up call should resume.

`compileRequest()` shares the typed request schema with `@verter/wasm`, but the
JavaScript envelopes diverge and are not interchangeable:

- Native nests the IDE payload under `ide`, stringifies `analysis` as JSON, and
  throws a structured `Error` whose `kind` / `canonicalId` / `diagnostics`
  fields, plus each kind's own fields, carry the typed failure
  (`HostCompileFailure`). A `dependenciesIncomplete` failure carries
  `missingInputs`: one `HostMissingInput` row (`route`, `file` or `lookup`)
  per input the compile could not establish, in the host's order and never
  empty. A `compileRequests()` entry's `failure` is the same object.
- WASM flattens the IDE DTO beside `kind`, returns `analysis` as an object, and
  throws the refusal as a string.

`compileRequests()` is native-only because the browser binding has no
source-registering batch route.

#### `host.getVirtualFile(query)`

Get a compiled virtual file from the host. Triggers compilation if needed.

```ts
const file = host.getVirtualFile({
  rawId: "App.vue",
});
// file.code — compiled output
// file.sourceMap — source map JSON string
// file.lang — output language ('ts', 'js', 'css', etc.)
// file.diagnostics — compilation diagnostics
```

**Returns:** `HostVirtualFileResponse | null`

`null` means the requested node does not exist — an SFC with no `<style>` block
asked for `style[0]`, for instance. That is an ordinary negative answer about
the carrier's structure, not a failure. A genuine failure — an invalid query,
an unknown file, a refused compilation — throws.

`@verter/wasm` does not expose this route — every WASM caller compiles
through `compileRequest()` instead.

#### `host.getPublicApi(canonicalId, mode?)`

Get a framework carrier's TypeScript surface. `mode` is `"public"` (default),
`"testing"`, or `"declaration"`.

```ts
const result = host.getPublicApi("/path/to/App.vue", "declaration");
if (result.error) {
  // Stable fields: code, detailCode, subject,
  // declarationShapeReason, memberOrdinal,
  // outcomeKind, outcomeReason, outcomeDiagnostic.
  throw new Error(`${result.error.code}/${result.error.detailCode}`);
}
const declaration = result.value;
```

The result is always `{ value, error }`:

- Success: `value` is `{ code, sourceMap }`, where `sourceMap` is a string or
  `null`, and `error` is `null`.
- Failure: `error.subject` is either `{ kind: "macro", syntaxIndex }` or
  `{ kind: "scriptSetupAttrs", sourceRange: { start, end } }`; source ranges
  are SFC-absolute byte offsets.
- Ordinary absence (missing or non-carrier input): both fields are `null`.
- Projection failure: `value` is `null`; `error` contains the stable structured identity. Nullable error fields are present as `null`, never omitted.

For `detailCode: "unavailable-outcome"`, `outcomeKind` is the closed
`"partial" | "unresolved" | "unsupported" | "invalid"` discriminant,
`outcomeReason` is the corresponding stable reason code, and
`outcomeDiagnostic` is display-only text or `null`. Those three fields are
`null` for every other projection failure.

Invalid outcomes correlate the subject and reason: macro subjects may carry
`"non-object-root"`, while script-setup `attrs` subjects may carry only
`"malformed-or-recovered-type-syntax"`.

For `detailCode: "unsupported-declaration-shape"`, semantic inference failures
retain their exact reason:

- `"semantic-inference-depth-budget-exceeded"`
- `"semantic-inference-work-budget-exceeded"`
- `"semantic-inference-unsupported-macro-kind"`
- `"semantic-inference-unsupported-construct"`
- `"semantic-inference-missing-type-argument"`
- `"semantic-inference-missing-declaration"`
- `"semantic-inference-ambiguous-reference"`
- `"semantic-inference-missing-dependency"`

The retired `"semantic-inference-unavailable"` umbrella is never emitted.

`"public"` returns the application-facing instance surface, `"testing"` adds
test-only script-setup bindings, and `"declaration"` returns declaration-only
code with no runtime statements. Provider and IDE consumers must use the
returned surface rather than depending on an internal virtual filename.

**Returns:** `HostPublicApiResult`

#### `host.getIde(canonicalId)`

Get the IDE representation of a file for type checking. Used by the LSP and provider integration. This is a pure cached read; call `host.ensureIdeCompiled(canonicalId)` first to populate the projection.

```ts
host.ensureIdeCompiled("/path/to/App.vue");
const ide = host.getIde("/path/to/App.vue");
// ide.code — valid TSX or JSX code
// ide.sourceMap — source map JSON string
// ide.isJsx — true for JSX, false for TSX
```

The IDE virtual filename used behind this API is internal. Consumers should rely on the returned code and source map, not on a specific virtual suffix such as `.vue.tsx`.

**Returns:** `HostIdeResponse | null`

#### `host.applyBlockOverrides(request)`

Apply externally processed template, script, style, or custom-block content.
Each result must echo the sealed identity and source stamps from the matching
`preprocessorRequests` entry returned by `upsert()`. The host revalidates those
stamps and the code/map hashes after the processor await; stale or mismatched
results are refused without cache mutation. Block type and index are descriptive
metadata only and are not accepted as identity.

A supplied `sourceMap` maps the code to the block: exactly one of its sources
carries the block's input as its `sourcesContent` (a map with a single source
may leave it out). It may also name other files the tool read, such as a
stylesheet the block imports, each with its `sourcesContent`; the published
map keeps them. A refused result throws an error whose `code` is a
`HostBlockOverrideRefusalCode`, such as `"BlockContentStale"` or
`"BlockContentInvalidSourceMap"`.

```ts
import { hashBlockContent } from "@verter/native";

const update = host.upsert({
  inputId: "/path/to/App.vue",
  source: '<template lang="pug">p Hello</template>',
});
const pending = update.preprocessorRequests[0];
const processedHtml = "<p>Hello</p>";

const result = host.applyBlockOverrides({
  canonicalId: update.canonicalId,
  overrides: [{
    correlationToken: pending.correlationToken,
    blockToken: pending.blockToken,
    ownerRevision: pending.ownerRevision,
    artifactToken: pending.artifactToken,
    basisToken: pending.basisToken,
    sourceSpaceToken: pending.sourceSpaceToken,
    code: processedHtml,
    codeHash: hashBlockContent(processedHtml),
    suppliedProvenance: "pug@3",
  }],
});
```

**Returns:** `HostUpdateResult`

#### `host.listVirtualFiles(canonicalId)`

List all virtual file nodes for a given canonical ID.

```ts
const nodes = host.listVirtualFiles("/path/to/App.vue");
// [{ kind: 'main' }, { kind: 'script' }, { kind: 'style', index: 0 }]
```

**Returns:** `HostVirtualNodeKind[]`

#### `host.remove(canonicalOrAlias)`

Remove a file from the host and invalidate its cache.

```ts
const result = host.remove("/path/to/App.vue");
// result.canonicalId — the canonical ID that was removed
```

**Returns:** `HostRemoveResult | null`

#### `host.getAnalysis(canonicalOrAlias)`

Returns the static analysis snapshot for a file as a JSON string, or `null` if the file does not exist. When `analysisLevel` is not `"full"`, computes analysis on demand.

```ts
const analysisJson = host.getAnalysis("/path/to/App.vue");
if (analysisJson) {
  const analysis = JSON.parse(analysisJson);
}
```

**Returns:** `string | null`

#### `host.setImportDependencies(canonicalOrAlias, resolvedDeps)`

Sets the resolved import dependencies for a file, enabling Tier 2/3 smart invalidation (cross-file change tracking).

```ts
host.setImportDependencies("/path/to/App.vue", ["/path/to/types.ts", "/path/to/composables.ts"]);
```

Call this after you resolve `moduleReferences` from `upsert()`. The host does not guess unresolved dynamic imports for you.

#### `host.collectResolvableModuleReferenceSpecifiers(moduleReferences)`

Collect the exact and finite candidate specifiers from `HostUpdateResult.moduleReferences`, preserving encounter order and skipping `unknownDynamic` entries.

```ts
const { moduleReferences } = host.upsert({
  inputId: "/path/to/App.vue",
  source: sfcSource,
});

const candidates = host.collectResolvableModuleReferenceSpecifiers(moduleReferences);
// ['vue', './foo', './bar', './bar/index']
```

Use this when you want the bundler or another resolver to handle candidate lookup. This is the contract used by `@verter/unplugin`: delegate only exact/finite candidates, leave unknown dynamic imports unresolved, then pass the resolved canonical IDs back through `setImportDependencies()`.

**Returns:** `string[]`

#### `host.resolveKnownModuleReferenceDependencies(ownerCanonicalId, moduleReferences, knownIds, extensions?)`

Resolve exact and finite `moduleReferences` against an explicit in-memory file set, without reading from disk.

```ts
const knownIds = ["/src/App.vue", "/src/composables/useCount.ts", "/src/types.ts"];

const resolvedDeps = host.resolveKnownModuleReferenceDependencies(
  "/src/App.vue",
  moduleReferences,
  knownIds,
  [".ts", ".tsx", ".js", ".jsx", ".vue", "/index.ts"],
);

host.setImportDependencies("/src/App.vue", resolvedDeps);
```

This is the shared non-IDE resolver path used by the playground. Resolution is restricted to the provided `knownIds` plus the caller-supplied extension order. The helper remains disk-free and skips every `unknownDynamic` import.

**Parameters:**

- `ownerCanonicalId` (`string`) — canonical ID of the importing file
- `moduleReferences` (`HostModuleReference[]`) — `upsert()` output
- `knownIds` (`string[]`) — explicit file map or pre-known canonical IDs
- `extensions` (`string[]?`) — extension probe order for relative candidates

**Returns:** `string[]`

## Types

### `ProcessStyleOptions`

```ts
interface ProcessStyleOptions {
  /** Scope ID string (e.g., "a4f2eed6") */
  scopeId: string;
  /** Whether this style block is scoped */
  scoped?: boolean;
  /** Whether this is a CSS module block */
  isModule?: boolean;
  /** Custom module name (default: "$style") */
  moduleName?: string;
  /** Source filename for source map generation */
  filename?: string;
  /** Whether to generate source maps */
  sourcemap?: boolean;
}
```

### `ProcessStyleResult`

```ts
interface ProcessStyleResult {
  /** Transformed CSS code */
  code: string;
  /** Source map as JSON string (if sourcemap was requested) */
  sourceMap?: string;
  /** CSS module class mappings: [original, hashed][] */
  moduleClasses: [string, string][];
  /** Resolved CSS module name */
  moduleName?: string;
  /** v-bind() expressions found and replaced */
  vBindVars: ProcessStyleVBind[];
}
```

### `HostConfig`

```ts
interface HostConfig {
  /** Enable development mode */
  devMode?: boolean;
  /** Error handling policy */
  compileErrorPolicy?: "strict" | "strictError" | "devServeLastKnownGood";
  /** LSP URI scheme */
  lspScheme?: string;
  /** Maximum resident session compile profiles per file (default 8, minimum 1). */
  maxProfilesPerFile?: number;
  /** File extensions to try during resolution */
  resolveExtensions?: string[];
  /** Static analysis level during upsert(). Default: "full" */
  analysisLevel?: "full" | "essential" | "none";
}
```

### `HostUpdateResult`

```ts
interface HostUpdateResult {
  canonicalId: string;
  changed: boolean;
  sliceChanges: HostSliceChanges;
  changedVirtualNodes: HostVirtualNodeKind[];
  removedVirtualNodes: HostVirtualNodeKind[];
  changedVirtualIds: string[];
  removedVirtualIds: string[];
  changedLspIds: string[];
  removedLspIds: string[];
  diagnostics: HostDiagnosticsSnapshot;
  externalSourceRequests: HostExternalSourceRequest[];
  importSpecifiers: HostScriptImportInfo[];
  moduleReferences: HostModuleReference[];
  preprocessorRequests: HostPreprocessorRequest[];
  exportSignatures: HostExportSignature[];
  parseDurationMs: number;
  /** The host's hash of the registered source: equal for equal bytes. */
  contentHash: string;
}
```

### `HostVirtualFileResponse`

```ts
interface HostVirtualFileResponse {
  id: string;
  code: string;
  sourceMap?: string;
  lang?: string;
  stale: boolean;
  diagnostics: HostDiagnosticsSnapshot;
  meta: HostVirtualMeta;
}
```

### `HostDiagnosticsSnapshot`

```ts
interface HostDiagnosticsSnapshot {
  diagnostics: HostDiagnostic[];
  hasErrors: boolean;
}

interface HostDiagnostic {
  severity: "error" | "warning" | "info";
  code: string;
  message: string;
  spanStart: number;
  spanEnd: number;
}
```

`spanStart` / `spanEnd` are UTF-16 code units into the registered source,
on the legacy per-node reads and on the typed
`compileRequest`/`compileRequests` routes alike, and they are the same
offsets `@verter/wasm` publishes for the same compile. The one exception is
`compileMany()`: its per-entry `diagnostics` are published with UTF-8 BYTE
offsets, unchanged, so a consumer that reads both routes must not treat the
two as one coordinate space.

## Input Encoding

The native binding always receives bytes (`Buffer`) internally. The JS wrapper accepts both `string` and `Buffer` for convenience -- strings are automatically converted to UTF-8 Buffers before crossing the FFI boundary.

For best performance when reading files from disk, pass `Buffer` directly to avoid the intermediate UTF-16 string decode:

```ts
import { readFileSync } from "fs";

// Optimal: pass Buffer directly (no string decode)
const source = readFileSync("App.vue");
host.upsert({ inputId: "App.vue", source });

// Also works: string is converted to Buffer internally
const sourceStr = readFileSync("App.vue", "utf-8");
host.upsert({ inputId: "App.vue", source: sourceStr });
```
