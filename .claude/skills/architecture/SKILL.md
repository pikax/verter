---
name: architecture
description: "Verter codebase architecture: high-level module map, TypeScript packages, plugin system, CSS analysis, MCP server, static analysis types"
---

# Verter Architecture Reference

For domain-specific detail, see: `/type-resolution`, `/type-cache-architecture`, `/component-meta`, `/compiler-codegen`, `/host-session`.

## Shared Substrate Principle

Verter is one shared optimized codebase. Consumers reuse lower-level crates instead of separate semantic pipelines.

- Put reusable parsing, analysis, type-resolution, caching, and import-following behavior in the shared owner crate.
- `verter_language` is the low-level routing authority: `FileLanguage`, `FrameworkAdapterId`, `LanguageId`, `CapabilityId`, and the pure static `LanguageRegistry` (`classify_static(path)` — never reads project config). Host-gated classification (static registry × `ProjectCapabilitySnapshot`) is owned by `verter_session::framework::HostLanguageClassifier`; scheduler/workspace consumers reach it only through session-implemented trait objects (`SourceLoader::classify` / `WorkspaceAccess::classify_file`). The crate uses the identity and span leaves and the retention measurement substrate (pure exhaustive `HeapSize` implementations for retained parse records; it mints no accounts and makes no admission decisions) and keeps a crate-local id-intern table: no lower crate exposes a reusable interning facility, and the id set is bounded by registered languages. It also owns the framework-neutral parse payload: `FrameworkParseArtifact` (typed `FrameworkParseCommon` — `ScriptRegion { span, source_type, kind }` / template / style regions, external links, `LanguageDiagnostic`s — plus a PRIVATE erased `Arc<dyn CarrierParse>`), with the raw downcast confined to each adapter's own bridge module (no capability token — a foreign artifact's erased payload is a DIFFERENT concrete `CarrierParse` type, so the `Any` downcast already fails structurally for it); the session's blessed accessors are `FrameworkAdapterCtx::carrier_for::<T>` (routed through each adapter's registered-projector opener, e.g. `open_vue_carrier`) and the Vue adapter's `vue_parse()`; the concrete `VueParseCarrier` + Vue producer live in `verter_compiler::framework_common::vue_bridge`.
- `verter_session` is the shared host/session/cache boundary for host-backed consumers.
- `verter_semantic` and `verter_compiler` own reusable semantics, lowering, and codegen.
- `verter_resolution` owns the reusable workspace module-resolution implementation: project routing, candidate/probe precedence, sealed observations, resolve frames and operational attempt/retention state. `verter_session_query::resolution` owns the supplied configuration, identities, requests/results, shared observation records, immutable budget policy and lexical path operations. Workspace, session and LSP consumers import each owner directly; the query boundary has no dependency on the implementation.
- `verter_analyzer_mint` holds restricted construction authorities (today `MemberListAnchorMint`). Rust has no crate-to-crate visibility, so a record type in `verter_session_query` whose production producer is the `verter_semantic` analyzer takes this authority in its constructor; the authority has no value-producing trait impl, so obtaining it requires naming this crate. `workspace_dependency_layers` pins its direct dependents to exactly `verter_semantic` (the production producer) and `verter_session_query` (the record crate, whose tests mint too) — the mint is held by both, not by the analyzer alone. This is restricted constructor access, not proof of syntax-tree provenance.
- `verter_session::resolver_core` owns the host-backed resolver stack and type-resolution orchestration. Resolver-path methods receive `ctx: &dyn ResolverContext` (sealed super-trait at `resolver_core/resolver_context.rs`) — the sealed `RequestBoundAdapter<L>` carrier implements it over the request lifecycle alone, so the engine holds no host, store or config field. The rails that enforce that are the carrier field's `pub(super)` visibility plus the engine's exclusive use of `&dyn ResolverContext` (the `resolver_core/adapter_field_set_witness` module adds only a compile-time arity pin on the carrier's field set); the five request-bound ports in `resolver_core/request_ports.rs` (with the engine-owned `RequestSnapshot` carrying the per-node cancellation, project-generation and clock reads) are the boundary, witnessed by the `engine_ports_*` compile-contract fixtures.
- `verter_protocol` owns transport-facing schema DTOs; `verter_ffi` stays a thin native/WASM adapter layer.
- Consumer packages and apps stay adapter-oriented: thin wrappers, public API shaping, transport glue, UX-specific behavior.

Bug or slowdown in one surface → fix in shared substrate so other consumers benefit.

## TypeScript Packages

| Package                         | Purpose                                                                                                                                                                                                                 | Entry Point        |
| ------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------ |
| **`@verter/types`**             | TypeScript utility types (`PatchHidden`, `ExtractHidden`, `EmitsToProps`, etc.). Has `/string` export with `$V_` prefixed types for LSP injection                                                                       | `src/index.ts`     |
| **`@verter/language-shared`**   | Shared custom protocol types between VS Code client and Rust LSP binary                                                                                                                                                 | `src/index.ts`     |
| **`@verter/typescript-plugin`** | TypeScript plugin resolving `.vue` imports in TS/JS files. Intercepts module resolution to return transformed TSX                                                                                                       | `src/index.ts`     |
| **`verter-vscode`**             | VS Code extension. Launches Rust `verter-lsp` binary over stdio, bundles TS plugin, handles extension activation                                                                                                        | `src/extension.ts` |
| **`@verter/unplugin`**          | Universal bundler plugin (Vite, Rollup, webpack, esbuild, rspack, Rolldown, Farm). Compiles `.vue` files via `@verter/native`. Supports `preCompile` for build-start cache warming. Design: `docs/arch/bundler-host.md` | `src/index.ts`     |

## Unplugin Configuration (`packages/unplugin/`)

`@verter/unplugin` provides a `VerterPluginOptions` interface:

| Option              | Type                                       | Default      | Description                                                                                                                                                                                                                                                                                   |
| ------------------- | ------------------------------------------ | ------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `componentId`       | `(filename, source, isProd) => string`     | hash-based   | Custom component ID generator                                                                                                                                                                                                                                                                 |
| `include`           | `string \| RegExp \| (string \| RegExp)[]` | `[/\.vue$/]` | File patterns to include                                                                                                                                                                                                                                                                      |
| `preCompile`        | `boolean`                                  | `false`      | Pre-compile all `.vue` files during `buildStart`. Scans project root, upserts files into host cache (including type dependencies for macros), and compiles them. When `transform()` later receives same content, host returns cached result instantly. `node_modules` excluded from scanning. |
| `crossFileOptimize` | `boolean`                                  | `false`      | Cross-file prop constness optimization. Requires `preCompile: true`. After pre-compilation, analyzes render tree to determine which props are always passed constant values, skipping dynamic tracking in compiled output.                                                                    |
| `template`          | `object`                                   | —            | Template compiler options (compat with `@vitejs/plugin-vue`)                                                                                                                                                                                                                                  |

**`preCompile` architecture:** During `buildStart()`, scans project root for `.vue` files (excluding `node_modules` and dot-directories). For each file: upserts into host, resolves external `src` attributes and macro type dependencies (e.g., `import type { Props } from './types'` used in `defineProps<Props>()`), then triggers compilation. When another plugin modifies the file before `transform()`, host detects content change via internal hashing and recompiles. Third-party `.vue` files in `node_modules` compile on-demand during `transform()` — no pre-compilation overhead.

**Macro type resolution invariant:** cross-file macro type resolution must only follow imports reachable from the requested type's local declaration graph. Unrelated imports in the same file are out of scope; plain imports are not implicit re-exports.

## CSS Analysis & Selector Matching (`crates/verter_semantic/src/analysis/`)

`verter_css_syntax` is the shared lossless token/event authority for CSS, SCSS, indented Sass, Less, and Stylus. `StyleSyntaxIrSink` and `LosslessCstSink` are peers over the same parser event stream. Semantic style analysis projects only complete, static selector nodes into selectors, classes, IDs, custom properties, and at-rules; interpolation, recovery, and evaluation-dependent selectors fail closed. Each `AnalyzedCssClass` carries `selector_index` (exact class → comma-part selector join) and each `AnalyzedSelector` carries `rule_body_span` (brace- or indentation-delimited body span). Vue's planner separately consumes trusted IR for authored-dialect `v-bind()` and post-preprocess plain-CSS module hashing/scoping; Svelte consumes the IR as a trust gate for its distinct plain-CSS matcher/scoper. Svelte's carrier/CSS parser remains the compatibility owner until exact Svelte 5.56.10 error-code, offset, and read-past-close parity is proven. Style `v-bind()` usage is discovered through the same dialect-aware planner IR, then OXC-derived `expr_roots`/`roots_complete` remain the liveness facts consumed by `mark_bindings_used_in_style` and compile-input assembly.

`StyleSyntaxIr` retains positioned containment and balanced values without evaluating or compiling preprocessors. Imports, modules, plugins, guards, mixin/function arguments, and control expressions remain opaque-but-positioned. `StyleSyntaxIr::dependencies()` is the parse-minted inclusion inventory (`@import`/`@use`/`@forward`/`@plugin`, in source order, each with its keyword span and quote/`url()`-stripped specifier span), so no consumer walks the at-rules again to find out which sheets a block pulls in; `dependency_pulls_in_unparsed_bytes` is the same owner's answer to whether an inclusion actually brings foreign bytes with it (Sass's built-in `sass:` modules do not).

`verter_css_syntax::stage` owns the identity every style consumer shares — `StyleStage`, `StyleProducer`, `StyleDiagnostic`, `StyleDependency`, `QualifiedStyleResult`, and the `PreprocessedStyle` admission witness — plus the single `lang="…"` spelling → `CssDialect` mapping (`CssDialect::from_lang`, byte-exact) and the single "is this already CSS" predicate (`CssDialect::requires_external_preprocessing`). Style bytes leave the compiler as a `QualifiedStyleResult` and enter it as a `PreprocessedStyle` carrying its producer, never as a bare string. The carrier parser's `StyleLang::from_bytes` and the carrier-level `StyleDialect` are the deliberately larger universe (they also name `postcss`, plus an unrecognised state), owned by the carrier parse projection and read by the consumers that serve a dialect the rewrite pipeline refuses. See `/compiler-codegen` → "Stage-Qualified Style Identity".

Stylesheet parser mode is deterministic by dialect and structural tokens. CSS always uses brace grammar. Sass and Stylus use the layout-capable grammar, which also recognizes explicit braced blocks. SCSS and Less use brace grammar whenever the lexer emits any plain `LeftBrace`; only a brace-free source with an actual deeper-indented line pair uses layout grammar. Closing-brace indentation and other incidental formatting never select the parser. Selector trust folds every component descendant and functional-pseudo selector list; class/ID collection descends those lists and gates each component independently, so complete literal class components may still publish from an otherwise evaluation-dependent selector such as `&.active` or `:global(.a .#{$x})`. A textually certain `:deep`/`:global`/`:slotted` kind publishes independently of argument trust, while every class inside its argument remains subject to the same per-component gate. Ambiguous optional-syntax statements remain locally typed and diagnosed without recovering intact ancestor rules. A declaration may own a retained `StyleBlock` (for example, an indented Sass nested-property namespace); the IR sink never discards such a block.

**Module structure:**

```
style.rs              # Semantic style projection types and specificity computation
style_syntax.rs       # Five-dialect syntax-to-semantic projection
selector_match.rs     # Three-valued selector matching against template elements
template.rs           # Template element analysis, dynamic class extraction, :style CSS var extraction
```

**Key types:**

| Type                     | Location            | Purpose                                                                                                                      |
| ------------------------ | ------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| `StructuredSelector`     | `style.rs`          | Parsed CSS selector (compounds + combinators)                                                                                |
| `CompoundSelector`       | `style.rs`          | Single compound: element, classes, id, attributes, pseudo-classes                                                            |
| `SelectorCombinator`     | `style.rs`          | Descendant / Child / NextSibling / LaterSibling                                                                              |
| `MatchResult`            | `selector_match.rs` | Three-valued: `Matches`, `MaybeMatches`, `NoMatch`                                                                           |
| `DomQueryCallSite`       | `types.rs`          | DOM query call with parsed selector and spans                                                                                |
| `StyleBlockAnalysis`     | `style.rs`          | Per-`<style>` block analysis with nested `CssAnalysis`                                                                       |
| `AnalyzedCustomProperty` | `style.rs`          | CSS custom property with name/value spans, var references, selector index                                                    |
| `CssVarReference`        | `style.rs`          | `var()` call with name, span, optional fallback (recursive)                                                                  |
| `AnalyzedVarUsage`       | `style.rs`          | Regular CSS property using `var()` with property name and selector index                                                     |
| `CssVarManipulation`     | `types.rs`          | Script-side CSS variable manipulation via DOM APIs                                                                           |
| `DynamicStyleVar`        | `template.rs`       | CSS variable set via `:style` binding in template                                                                            |
| `StaticStyleVar`         | `template.rs`       | CSS variable set via static `style` attribute in template                                                                    |
| `CssVarFlow`             | `style.rs`          | Cross-component CSS variable flow (definitions + usages + manipulations), filled by the host from workspace-index candidates |

**CSS Variable Analysis (three-block tracking):**

- **Style**: the balanced component-value IR projects `AnalyzedCustomProperty` (definitions with values/spans) and `AnalyzedVarUsage` (var() references). `extract_var_references()` handles nested var() fallbacks without evaluating values.
- **Template**: `extract_dynamic_style_vars()` extracts CSS vars from `:style="{ '--color': val }"`. `extract_static_style_vars()` extracts from `style="--color: red"`.
- **Script**: `try_extract_css_var_manipulation()` detects `el.style.setProperty('--x', val)`, `getPropertyValue('--x')`, `removeProperty('--x')`.
- **Cross-component**: `VerterHost.css_var_flow(name)` answers from the workspace index and returns `CssVarFlow` beside the answer's `page.status`, listing the files defining/referencing/manipulating a variable.

**Selector matching algorithm** (`match_selector()`):

1. Match rightmost compound against target element
2. Walk left through combinators: `Child` checks `parent_index`, `Descendant` walks ancestor chain
3. Dynamic `:class` or component types → `MaybeMatches` (can't determine statically)
4. `:not()` inverts, `:is()`/`:where()` takes best match across alternatives

**Position encoding for CSS spans**: `CssAnalysis` spans (classes, IDs, selectors) are **SFC-absolute byte offsets**. `CssSource` is constructed with the style content origin, so syntax and projection spans are absolute from creation. Consumers use spans directly without adding any offset. `StyleBlockAnalysis.content_offset` is retained for documentation and slice operations.

## Workspace Candidate Index (`verter_session::workspace_index`)

Typed, snapshot-qualified candidate storage on `ProjectTypeStore::workspace_index`, public at `verter_session::workspace_index`. A posting says where an owner may find a fact: it resolves nothing, and consumers validate candidates through the owner named by the row's provenance. The contract, tables and case list are the atomic semantic contributions decision in `docs/arch/kernel/`.

- **Public read side, private writer.** Queries, snapshots, typed rows and the host entry points are public. `PartitionDraft`, `CompletePartition`, `ContributionDelta`, `SchemaAdmission` and `WorkspaceIndex::publish` are `pub(crate)`, so write-side tests live in `workspace_index/store_tests.rs`. Every index identity is sealed: `SelectionEpoch`, `DemandEpoch`, `ScopeId`, `ContributionId`, `CatalogRevisionId` and the rest have private fields and owner-only constructors.
- **One write path.** `PartitionDraft::seal` validates a complete enumeration into a `CompletePartition`, a `ContributionDelta` composes them, and `WorkspaceIndex::publish` fences expected prior bases, schema layouts, epochs, every read witness, retention and cancellation before swapping one immutable `IndexSnapshot`. A `PartialEnumeration` keeps its draft private and can only become a request-local `Contribution`, so a partial or cancelled walk has no route to `CompletePartition`.
- **Partitions are typed.** A `PartitionFamily` belongs to one table; `PartitionId` qualifies it by its producer. A `PostingKey` names its family, so a class key and a custom-property key of the shared stylesheet table are different keys, and a key cannot read a neighbouring family.
- **Bounded reads.** `query_candidates` takes finite budgets. A `DeclaredScope` says which partitions a query reads: a key outside it returns no row and answers `Partial(OutsideDemand)`, and a row of another producer is filtered. `Complete` requires exhausted keys and a current `CoverageRecord` whose `partitions` certify every partition the lookup reads. An `IndexContinuation` is bound to its lookup, its population and one exact snapshot (store, generation, and a private instance for a request-local snapshot); anything else answers `Partial(Stale)`. Work counters (`QueryWork`, `IndexReconcileWork`) are deterministic, so tests assert them exactly.
- **Host projection.** `VerterHost::workspace_index_reconcile` projects only demanded `IndexDemandPartition`s, reads the shared cached accessors, and re-projects only files whose content or project generation changed. A warm request visits no file; a request after a workspace change compares each file's content hash once, counted as `population_checks`. A scheduler node with no source (a failed load) is not a file of the population. Facts are projected, never invented: rows carry typed kinds, carrier claims come from typed `FileLanguage` fields under a canonical encoder, and catalog, selection and demand-plan identities with no owner are recorded as `None`. Until a TypeInfo producer exists the Components partition publishes usage rows keyed by tag plus a `ComponentRow::ViewUnavailable` marker under the unit, never a `View` row.
- **Each partition certifies alone.** `ReconcileStatus::Uncertified` lists a `PartitionShortfall` per partition. One the host's `AnalysisScope` does not compute answers `Partial(UnsupportedCoverage)` without visiting a file and with no coverage record; a unit whose facts cannot be read answers `Partial(UnavailableInput)` naming it in `CoveredScope::unavailable_units`, keeps the rows of the surfaces it could read as request-local, and leaves the rest of the demand certified.
- **Membership** is stored for the project model as one set-valued contribution per unit (`publishable_membership`, `unit_members`, `project_units`). The index derives only the mechanical postings and never picks an owner.
- **Routes.** `VerterHost::css_var_flow` answers from the index and returns the flow with its `page.status`, so a partial answer never reads as complete; `css_var_candidates` is the same route under finite budgets. The remaining discovery walks and their retirement owners are listed in the inventory of the atomic semantic contributions decision.

New fact families add a producer-local schema row and partition; they do not edit the index.

## Embedding Library (`verter_embed`)

The Rust library other programs depend on (`docs/embedding.md`, example in `examples/embedding`). It is an adapter: it owns the public model and no semantics.

- One call opens one small `VerterHost` (`session.rs`) over a `MemoryWorkspace` whose misses go to the caller's `FileAccess` through `verter_workspace::SuppliedFiles`, which memoises and records every path asked. Nothing is shared between calls.
- Facts come from the shared owners: script facts from `VerterHost::get_analysis`, the surface from component-meta, template identifiers from the compiler's template inventory (`compile/template_identifiers.rs`), usages from the analysed template. `VerterHost::own_template_analysis` and `script_syntax_errors` serve a component whose template or script does not fully parse.
- A gap in what it reports is fixed in the owner, never in this crate. Its model types are framework-neutral, `#[non_exhaustive]`, and carry byte ranges into the original file.
- `the_embedding_library_reaches_no_other_adapter` keeps the LSP, MCP, NAPI and WASM crates out of its dependency tree.

## Analysis MCP Server (`verter_mcp`)

`verter-mcp` binary exposes Verter's full analysis, diagnostics, compilation, and scoring pipeline via MCP for AI agents. `VerterMcpServer` wraps `VerterHost` (with `AnalysisScope::LSP`), `Linter`, and `ActionEngine`. Tools auto-load via `ensure_loaded()`; template analysis triggers `ensure_template_analysis()` transparently. Cross-file tools iterate all loaded files; their move to workspace-index candidates is listed in the inventory of the atomic semantic contributions decision. Scoring engine computes composite 0-100 quality scores from a11y, lint, template complexity, API surface, CSS health, and reactivity dimensions.

`get_component_api` checks public-API availability and returns authored analysis
JSON: `props` retains `defineProps`, while `with_defaults` retains `withDefaults`.
Serialization failures propagate as structured MCP errors. Resolved types belong
to `get_framework_surface`, which projects producer support/exactness, member
`typeNodeId`s and the complete structural graph (including tuple modifiers and
object index signatures). `tools/framework_surface/graph.rs` exhaustively
matches the wire node taxonomy without resolving references. Invalid decoded
string IDs render as JSON null. See `mcp/README.md` for the tool contract.

Both binaries (`verter-mcp`, and the LSP-decoupling twin `verter-mcp-server`) run the one shared entry body `verter_mcp::run::run`. The HTTP transport binds before its initial scan and announces the real bound port as a one-line stdout readiness record (`verter_mcp::readiness`, mirrored by `packages/vue-vscode/src/mcpServer.ts`); `--client-pid` arms the same `ClientProcessGuard` containment as the LSP. The VS Code extension spawns this standalone binary per LSP start attempt (`createMcpServerLifecycle`: awaited replacement, bounded crash respawn, provider-registration teardown on death) — see `docs/contributing/lsp-mcp-decoupling.md`.

## verter_semantic::analysis — Static Analysis Types

`verter_semantic::analysis` is the shared static-analysis surface consumed by `verter_session`, diagnostics, and tooling. Compilation crate owns lowering and codegen; `verter_session` projects compiler and workspace state into these semantic snapshots.

### AnalysisScope

Bitflags (`u32`) controlling which analysis passes run during file upsert.

**Script (bits 0-7)**

| Flag                | Bit | Description                                          |
| ------------------- | --- | ---------------------------------------------------- |
| `IMPORTS`           | 0   | Import declarations                                  |
| `BINDINGS`          | 1   | Variable/function/class declarations                 |
| `REACTIVITY`        | 2   | Ref/reactive/computed classification                 |
| `MACROS`            | 3   | defineProps/Emits/Model/Slots/Expose                 |
| `MACRO_TYPE_DEPS`   | 4   | Cross-file type references in macros                 |
| `VUE_API_USAGE`     | 5   | Track provide/inject/lifecycle/watcher calls         |
| `EXPORT_SIGNATURES` | 6   | Per-export hashes for smart invalidation             |
| `FUNC_RETURNS`      | 7   | Analyze function return reactivity (for composables) |

**Template (bits 8-15)**

| Flag             | Bit | Description                                |
| ---------------- | --- | ------------------------------------------ |
| `TPL_COMPONENTS` | 8   | Component usages + prop expressions        |
| `TPL_BINDINGS`   | 9   | Which script bindings are used in template |
| `TPL_SLOTS`      | 10  | Slot definitions + usages                  |
| `TPL_REFS`       | 11  | Template ref attributes                    |
| `TPL_EVENTS`     | 12  | Event handler bindings                     |
| `TPL_CONSTNESS`  | 13  | Prop constness classification              |

**Style (bits 16-19)**

| Flag            | Bit | Description                                 |
| --------------- | --- | ------------------------------------------- |
| `STYLE_CSS`     | 16  | Full CSS analysis (selectors, classes, IDs) |
| `STYLE_VBIND`   | 17  | v-bind() in styles                          |
| `STYLE_SCOPED`  | 18  | Scoped/module metadata                      |
| `STYLE_PSEUDOS` | 19  | :deep/:global/:slotted                      |

**Cross-file (bits 24-26)**

| Flag                | Bit | Description                              |
| ------------------- | --- | ---------------------------------------- |
| `CROSS_RENDER_TREE` | 24  | Build render tree from template analysis |
| `CROSS_PROVIDE`     | 25  | Provide/inject chain validation          |
| `CROSS_PROP_CONST`  | 26  | Prop constness optimization              |

**Presets:**

| Preset            | Flags                                                                                                                              | Use Case                                              |
| ----------------- | ---------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------- |
| `BUILD`           | IMPORTS, BINDINGS, MACROS, MACRO_TYPE_DEPS, EXPORT_SIGNATURES, STYLE_VBIND, STYLE_SCOPED                                           | Minimal overhead for compilation + smart invalidation |
| `BUILD_OPTIMIZED` | BUILD + REACTIVITY, VUE_API_USAGE, TPL_COMPONENTS, TPL_BINDINGS, TPL_CONSTNESS, CROSS_RENDER_TREE, CROSS_PROVIDE, CROSS_PROP_CONST | Build with cross-file optimization                    |
| `LSP`             | All flags                                                                                                                          | Full analysis for completions, hover, diagnostics     |
| `LINTER`          | IMPORTS, BINDINGS, REACTIVITY, MACROS, VUE_API_USAGE, TPL_COMPONENTS, TPL_BINDINGS, TPL_SLOTS, TPL_REFS, TPL_EVENTS                | Script + template for lint rules                      |
| `ESSENTIAL`       | IMPORTS, BINDINGS, MACROS, MACRO_TYPE_DEPS, EXPORT_SIGNATURES                                                                      | Script-only (legacy compat)                           |

### ScriptAnalysisSnapshot

Primary output of `build_script_analysis()`. Produced by a single OXC parse + AST walk.

| Field                | Type                            | Description                                                                                                                                                                                                                                                                                                                                                                                                            |
| -------------------- | ------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `imports`            | `Vec<AnalyzedImport>`           | All import declarations with source, bindings, spans                                                                                                                                                                                                                                                                                                                                                                   |
| `bindings`           | `Vec<AnalyzedBinding>`          | Top-level variable/function/class declarations                                                                                                                                                                                                                                                                                                                                                                         |
| `macros`             | `Vec<AnalyzedMacro>`            | Vue macro calls (defineProps, defineEmits, etc.)                                                                                                                                                                                                                                                                                                                                                                       |
| `macro_type_deps`    | `Vec<MacroTypeDep>`             | Cross-file type references used by macros, tiered by structural position (`usage: MacroTypeDepUsage` — `Surface` = argument root / intersection-union arms / extends heritage / alias chains, missing ⇒ error; `Member` = top-level member annotation, missing ⇒ warning + `null` degrade). References nested deeper are never collected (runtime codegen does not need them)                                          |
| `flags`              | `AnalysisFlags`                 | Bitwise flags for O(1) queries                                                                                                                                                                                                                                                                                                                                                                                         |
| `exported_functions` | `Vec<AnalyzedExportedFunction>` | Non-SFC exported functions (composable analysis). Carries `name` / `is_default` / `params` / `is_async` / `composable` only. It carries NO return-type field: the declared return type's reactive-wrapper identity is a resolution decision answered at demand time from the lowered typed IR plus a package-backed route proof (`/type-resolution` → Reactive-wrapper demand), never from annotation text on this DTO |

**ReactivityKind**: None | Ref | Computed | Reactive | MaybeRef | Mutable

### TemplateAnalysisSnapshot

Populated after compilation by converting `RawTemplateData` from `verter_compiler`.

| Field                 | Type                             | Description                                       |
| --------------------- | -------------------------------- | ------------------------------------------------- |
| `components`          | `Vec<TemplateComponentUsage>`    | Components used in template with props and slots  |
| `binding_occurrences` | `Vec<TemplateBindingOccurrence>` | Script bindings referenced in template with spans |
| `defined_slots`       | `Vec<DefinedSlot>`               | `<slot>` elements defined in template             |
| `template_refs`       | `Vec<TemplateRef>`               | `ref="foo"` attributes                            |
| `event_handlers`      | `Vec<TemplateEventHandler>`      | `@click`, `@input`, etc.                          |
| `elements`            | `Vec<TemplateElement>`           | Full element tree for linter traversal            |
| `if_chains`           | `Vec<IfChain>`                   | v-if/v-else-if chains for duplicate detection     |
| `prop_definitions`    | `Vec<AnalyzedPropDefinition>`    | Props from defineProps                            |
| `emit_definitions`    | `Vec<AnalyzedEmitDefinition>`    | Emits from defineEmits                            |
| `comment_directives`  | `Vec<CommentDirective>`          | `@verter:disable`, `@verter:todo`, etc.           |

### Cross-file candidates

`verter_semantic` keeps no cross-file candidate storage. Component uses, stylesheet symbols, names and import links are posted by the host producer to the workspace index (`verter_session::workspace_index`, above) and read back as bounded, snapshot-qualified candidates; provide/inject, event, store and route registrations reach the index's Registrations table from their producing vertical through the same contribution interface. Lint rules receive cross-file verdicts through `verter_diagnostics::CrossFileSnapshot`, which the owning operation fills.

### Data Flow

```
Vue SFC Source
    |
    v
verter_compiler::compile()
    |-- ScriptAnalysisSnapshot (from OXC parse during compilation)
    |-- RawTemplateData (spans, binding refs, component tags)
    |-- CssParsed* (v-bind spans, pseudo spans)
    |
    v
verter_session (conversion layer)
    |-- RawTemplateData --> TemplateAnalysisSnapshot
    |-- CssParsed*      --> StyleBlockAnalysis
    |-- Resolves import paths, populates resolved_canonical_id
    |-- Projects demanded per-file facts into the workspace index
    |
    v
Consumers (LSP, build, linter) query snapshots + workspace-index candidates
```

## Document rendering substrate

`verter_formatter::doc::Doc<FormatProvenanceId>` is a flat postorder arena.
Attach each node once; foreign handles and reused subtrees are builder errors.
Group and line handles identify groups and breaks within that document. Conditional
content uses the nearest group's mode; the root is broken. A flat parent flattens
nested groups; a broken parent lets each nested group decide independently.
Hard lines and literal newlines force enclosing groups broken. A group measures
its own complete flat body and pending suffix queue against the current column;
ordinary following siblings are excluded (`fixtures/formatter/laws.json`
`renderer.group_fit`), so `print_width` is not a guaranteed maximum line length.

`render::render` consumes only the arena, root and normalized `RenderOptions`.
It precomputes tab-sensitive flat widths once, then emits with an explicit heap
stack. Work is at most three node visits per arena node (including group choices
and suffix flushing); work-stack entries are bounded by the node inventory.
Indent adds columns; align uses the current column plus its offset. Indentation
is emitted lazily, so empty lines and EOF do not acquire trailing padding. Tabs
use configured stops. Line endings are already resolved LF/CRLF/CR; auto detection
and final-newline syntax policy belong to the caller. Literal bytes stay exact.

Suffixes are atomic single-line text, queued FIFO and flushed before explicit or
literal newlines and EOF. They participate in flat width decisions. Every
source-backed segment uses the unchanged `Provenanced<RenderedSegment>` binding,
including an empty segment for a zero-width source unit; generated segments
carry no invented authored range. Formatted ranges are minted
only against the emitted UTF-8 sink. This is no position-map or edit policy.

Width semantics use pinned string-width 4.2.3, emoji-regex 8.0.0, ansi-regex 5.0.1
and is-fullwidth-code-point 3.0.0 data, matching the formatter lock. Regenerate
patterns and independent width examples with
`node crates/verter_formatter/tests/generate-width-data.cjs`; licenses travel
with vendored tables. The only production dependency is the pinned Rust regex
engine, with no parser, semantic, host, or protocol dependency. Focused proof:
`cargo nextest run -p verter_formatter`. The nightly profile exercises the same
deep/wide invariants at full scale; gate tests check deterministic growth and a
small native stack without timing assertions.

| Mechanism                                                  | concern     | prevents                                                                                                                                          | notCoveredBecause                                                                                          |
| ---------------------------------------------------------- | ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| Single-attachment arena and heap traversal                 | performance | Deep trees can overflow the native stack; shared subtrees can expand exponentially. Both are reachable through adversarial document construction. | The coordinate foundation and existing route tests do not construct documents.                             |
| Composed tab-sensitive widths and cached emission measures | performance | Repeated group searches revisit a nested subtree quadratically; treating a tab as constant width chooses the wrong layout at nonzero columns.     | Compilation cannot observe work growth or rendered width decisions.                                        |
| Pinned width data and independent boundary fixtures        | correctness | General Unicode width tables differ from the locked Prettier behavior for combining marks, emoji and ANSI.                                        | Existing formatter fixtures declare the policy but do not execute this renderer.                           |
| Provenanced segments and checked sink ranges               | correctness | Dropping a source binding or mixing byte domains breaks downstream joins even when output bytes look correct.                                     | Text-output assertions cannot detect provenance loss; a planted binding drop must fail the segment oracle. |

## Edit derivation

`verter_formatter::edit::derive_edits(authored, rendered_text, segments)` (or
`derive_edits_from_doc`) turns one rendered result into the locked minimal edit
set (`fixtures/formatter/laws.json` `edits`, FD13). The rendered segments must
tile the rendered text exactly. Each source-backed segment is a stable anchor
only when its binding is addressable in the authored source, ordered after the
previous anchor, not bounded inside an authored CRLF pair and byte-equal to its
rendered bytes; any other binding (moved, transformed, truncated) is gap content
and fabricates no bijection, while an unaddressable binding is refused. In each
gap the maximal equal scalar prefix and then a non-overlapping equal suffix are
stripped and only the remainder is emitted; a boundary that would split an
authored CRLF pair backs off over the whole pair. A unit that is zero-width in
both spaces separates nothing, so adjacent gaps coalesce through it. There is
no interior diff search and no whole-file fallback: work is one pass over the
segments plus scalar stripping, counted in `EditWork::edit_comparisons` under
the ratified `4*(A_in+B_emit)+64` ceiling.

`FormatEditSet` is sealed: it exists only through derivation or the checked
`FormatEditSet::new(source, edits)`, so a set is always sorted, non-overlapping,
addressable at scalar boundaries, never bounded inside a CRLF pair and free of
no-op edits; a byte-identical result derives zero edits; `apply(source)`
re-checks every edit against the text it is applied to and refuses a text where
an edit does not fit. The set carries no source witness, so a different text on
which every edit still fits is not detected.
Edits are the private authored-domain geometry; position maps, range expansion,
cursor projection and public DTO conversion are later owners. Focused proof:
`cargo nextest run -p verter_formatter -E 'test(/cases::edit::/)'`.

| Mechanism                                  | concern     | prevents                                                                                                                                                 | notCoveredBecause                                                                                                  |
| ------------------------------------------ | ----------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------ |
| Anchor verification before trust           | correctness | A binding whose bytes moved or changed would otherwise be treated as retained and yield edits that do not reproduce the rendered bytes.                  | The renderer proves segments carry bindings, not that a printer's binding still equals the authored bytes.         |
| Per-gap edge stripping with CRLF back-off  | correctness | A whole-gap replacement would churn unchanged prefixes and suffixes; a boundary between `\r` and `\n` would violate the `maps.crlf` law.                 | Application-only oracles accept any set that reproduces the bytes, including the maximal one.                      |
| Sealed set with checked construction/apply | correctness | A hand-built unsorted, overlapping, out-of-bounds or no-op set, or a set whose edits do not fit the applied text, would corrupt or panic at application. | Coordinate checks validate one range against one text, not the ordering of a set or its fit to the applied source. |
| Linear anchor pass without interior search | performance | Repeated near-equal content invites a quadratic alignment search; the lock forbids any global diff fallback.                                             | Text-output assertions cannot observe comparison growth; the work counter and scale adversaries do.                |
