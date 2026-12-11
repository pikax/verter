---
name: host-session
description: "LSP host integration: TypeProvider (TSGO/tsserver), workspace management, async scheduler, SyncCoordinator, ownership lifecycle"
---

# Host & Session

## Project-Global Cache on `VerterHost` (post-rewrite)

`VerterHost` owns one `Arc<ProjectTypeStore>` per loaded project, exposed via `.project_type_store()` — the single shared cache graph for component-meta and cross-file type resolution:

- `FileArtifactStore` — canonical post-parse artifacts.
- `AnalysisReadyDb` — scope-parameterised analysis augmentation.
- `RouteDb` (rehomed) — barrel / route surface cache.
- `OwnerImportSurfaceDb` — direct-owner-imports cache. Reached via `VerterHost::owner_import_surface` / `resolve_owner_direct_import`.
- `ComponentMetaResultDb<ComponentMetaAnalysis>` — final component-meta payload cache consulted by `get_component_meta` before any cold work.
- `SemanticGraphStore` — host-owned semantic-query memo, dispatched through `ProjectSemanticDispatch::execute`. The canonical lazy semantic layer and sole authority for reusable type-resolution work. Two parallel memos:
  - **Node memo** (mode-erased `FamilyKey` → `FamilySlots`) for single-node queries (`ResolveDecl`, `Instantiate`, `KeyOf`, `MappedType`, `Conditional`, `ProjectPath`, `TypeOf`, `ReduceUnion`, `ReduceIntersection`, `ResolvedNamedType`).
  - **Relation memo** (keyed by full-identity `RelateMemoKey` — source / target / relation kind / policy / source freshness / inference context / env+substitution+projection-reduction context) for `Relate` judgements. Admission is decided-only: only the binary `Assignable { bindings }` / `NotAssignable` payloads publish (cache-with-fence); `Unknown`, `BudgetExceeded` (public payload, `cache_suppress`), session-local inference deltas, and abandoned sessions publish NOTHING — no memo entry, no fact signature, no reverse index.
  - Canonical node variants include `SemanticNodeData::Signature { kind: SignatureKind::{Call,Construct}, params, return_type, type_parameters }` — one variant for call and construct signatures (class/interface lower to `Object` with heritage merged).
- `IntrinsicRegistry` — SDK-intrinsic dispatch table.
- `ProjectTypeStoreCounters` — per-layer live / stale / in-flight counters.

**Own-canonical drain** runs on every `upsert` for the upserted canonical itself: `resolver.runtime.evict_canonical(&canonical_id)` + `project_type_store.evict_canonical(&canonical_id)` + `resolved_type_cache().clear()` — drained together so a file-content change cannot leave one cache authority stale for that file. NO reverse-dependent cascade: an `upsert` never iterates `reverse_deps_for` to drain dependents. Cross-file consumers revalidate lazily on read via their own `fact_dep_signature` checks. (Retained until query-identity caches self-version-root a same-canonical content edit.) Workspace-shape changes (tsconfig / SDK / project-graph) call `bump_project_generation_and_evict`, clearing route-sensitive layers (`OwnerImportSurfaceDb`, `ComponentMetaResultDb`, `SemanticGraphStore`) atomically.

Host view: resolver-path helpers receive `&HostStoreView` directly as result-DB fence authority; `IndexedReady` is the single canonical post-parse artifact (former `ModuleFactsDb` deleted). Validated-cache writes record a `ReadSetSignature.facts` fact signature; warm hits revalidate it against the live `StoreView` before returning. Full store-view contract: "Host Store View" + "Store-View Token, Lane Identity, and Singleflight" below.

**Resolver-context seal:** `ResolverContext` is a method-free sealed composition
of five request-bound ports: `IndexedInputs`, `OwnedLowering`, `RouteLookup`,
`FactValidation`, and `ExecutionSubmission`. The reads the engine makes once per
semantic node or more — cancellation, the project generation and the live
aggregate clocks — are not port methods: they are handles on the engine-owned
`RequestSnapshot` (`resolver_core/resolver_context.rs`) that each request
lifecycle captures once at admission (`VerterHost::capture_request_snapshot`)
and serves through `LiveFactValidation::request_snapshot` /
`FactValidation::request_flags` at admission boundaries only;
`ProjectSemanticDispatch` borrows it once at construction, threads its flag
handles into every producer, memo and cache-runtime entry point below
(`&RequestFlags` beside the context), and reads plain fields throughout. The snapshot holds handles only, so
every read is live: a mid-request cancellation, project reset or workspace edit
is observed by the next read. In a capture build the same snapshot retains
`CaptureTargets` for the root-selected request. Dispatchers and resumed tasks
keep these receivers, and typed store operations borrow them rather than
recovering an observer or accumulator from worker TLS. The carrier is
zero-size without `semantic-observe`; uncaptured access evaluates no optional
request-port call. Per-method call counts of these ports, per lane,
come from the default-off `semantic-observe` counter
(`count_resolver_context_call!`, read by the `resolver_dispatch_profile`
example in `verter_bench`). Production contexts
are `HostResolverContext` and `SessionResolverContext`; the direct-host seam is
compiled only for tests or explicit `test-support`. Ports return owned input
records, typed source demands, validation answers, or an opaque engine binding.
They expose no host, store, config, AST borrow, or second query driver. Private
request lifecycle adapters retain source artifacts for the request so lowering
an observed record keeps its original source identity across edits.

`ProjectSemanticDispatch` owns graph/result capabilities and immutable
`EnginePolicy`. Its static `FlowCx`, `RelationCx`, and `InferenceTxn` views use
generic demand drivers and selected arena operations. Request-local `MemoRead`
and `MemoPublish` coordinate fact validation and publication; durable storage
does not invoke source services or evaluate types. The five request-bound ports in `resolver_core::request_ports` are the
resolver-tier boundary: each returns owned records or typed demands and none
returns a host, store or config handle, so only their implementations reach
ambient host state. The
session feature-variants compile-contract lane proves each actual port cannot
expose ambient host/worker/store state. See the type-resolution
[ownership reference](../type-resolution/references/relation-ownership.md).

## Host Construction Root

`VerterHost::new*` (`host_construction.rs`) is the one composition root. It
builds each host service once and hands it to its consumers; nothing reaches
back into the host for a service it was not given.

- `EnginePolicy` is translated from `HostConfig` once (`VerterHost.engine_policy`);
  request adapters clone it. The engine never reads `HostConfig`.
- The root mints the one `verter_execution::TaskRegistry` and composes the
  project store over it (`ProjectTypeStore::compose`). The store returns the
  engine grants, the `OutputLease` and the `SurfaceClaimAuthority`, and keeps
  neither. The root hands both to `SessionAttachment` alone. It also injects
  that registry into the scheduler's scoped cache-node handoffs, so their
  producers and semantic producers share task identity and wait-cycle
  detection, keeps it on the host (`VerterHost.task_registry`) for the
  pollable roots, and hands it to every resolver flight group, whose leaders
  and followers are tasks. A suspended follower owns its lane pin through an
  RAII guard, releasing it together with its wake and wait edge on drop so
  completed values drain and later independent calls start a fresh burst.
  Final CPU-service integration remains separate;
  see [`root-continuations.md`](../../../docs/arch/root-continuations.md).
- Public requests that can suspend are pollable roots:
  `begin_component_meta_output` and `begin_compile_request` return owned,
  `Send` roots an external driver polls, which run under their creator's
  request context, job and task, and hand their driver dependency work as
  `RootWork`. `get_component_meta_output` and `compile_request` drive the
  same roots at the synchronous boundary. A converted computation has one
  (pollable) implementation; its synchronous form drives it (`drive_pending`,
  or `complete_now` where it never waits), and a scope it holds across a
  suspension — request context, spend log, span, fact tracer, request audit,
  construction lane (`ProjectSemanticDispatch::suspendable`) — is owned by the
  computation and installed per poll. Only the converted boundaries suspend:
  nested metadata evaluation and the handed-out compile producer can still
  block. The [delivery boundary](../../../docs/arch/root-continuations.md#current-delivery-boundary)
  distinguishes the current API from complete root resumability.
- `WorkspaceServices` holds the resolve-extension policy and shared task registry.
  `WorkspaceServices::attach` injects both at construction and on
  `set_workspace`. Resident resolution state needs no service: every workspace
  Engine binds the process-local `ResolutionRetention` account at its own
  construction, and replacing it is a `test-support` seam only.
- Known-file dependency resolution probes `VerterHost::known_dependency_extensions()`:
  the bare specifier, then script extensions, then the admitted carriers. Carrier
  MEMBERSHIP comes from the composed admission (an unadmitted vertical's
  extension is never probed); carrier ORDER is each descriptor's declared
  `carrier_probe_rank` (`FrameworkAdapterRegistry::carrier_probe_extensions`),
  never the classifier's `carrier_extensions()` order — that is a
  longest-suffix-first MATCHING order and would flip same-stem
  `.vue`/`.svelte` resolution. The NAPI and WASM bindings default to it and
  spell no framework list of their own.

Resolver request flights expose owned polling and producer transfer over the
host's shared registry. Their synchronous compatibility entries drive the same
core. Standalone default groups reuse ambient task authority or lazily initialize
their existing registry at the synchronous boundary; cross-thread wait cycles
therefore use the same inline computation escape as composed groups.
See [root continuations](../../../docs/arch/root-continuations.md#resolver-request-flights)
for errors, cancellation, lifetime and the higher-caller conversion inventory.
Base capture similarly exposes `VerterHost::begin_store_view`; its owned
producer transfers snapshot or pending root-release reclamation work outside
poll. Reset stops old subscribers while retaining any physically running claim
until release. A final subscriber host pin protects the lowering service through
host teardown, then uses the lowering handoff's nonjoining queue closure; held
shard work cannot block cancellation. See [base capture](../../../docs/arch/root-continuations.md#base-store-view-capture).
Owned declaration-lowering demands defensively refuse their waiter's already
owned shard before admission, including all-or-none batch preflight; pure
callbacks still must not reenter the service or host.
Their owned poll yields `LoweringStep::{Work,Value}`. WASM transfers its pure
inline operation as independent `LoweringWork` and observes the same retained
reply; parser work never runs in poll. External sync drivers run that token,
and stop after transfer detaches only the subscriber.
Compatibility index materializers consume `LoweringStep` too: on WASM they run
transferred work between polls before awaiting its retained reply. Raw readiness
polling alone cannot advance an inline lease or index operation.
Upsert retains the source-admission fence through host and workspace publication,
then releases it before unchanged-carrier route materialization or program
discovery joins indexed-file flights. Snapshot-fenced route work is carried out
of the atomic phase with its old and committed source snapshots; the existing
materializer still checks the source generation and route interface before
publication. A flight producer may itself need the admission fence to integrate
its scheduler snapshot.

Carrier publication also shares that registry. `CarrierPublicationStore` is a
cheap cloned handle over its existing publication/stable-parse tables, stable
unit authority and audit log. Every constructor requires its composition root's
task registry, and the host supplies the existing shared authority. Standalone
callers also supply a registry; synchronous reentry follows the same task graph.
`begin_publication` owns accepted source/context and returns a poll-only
subscriber; its independent `PublicationProducer` transfers initial retained
lookup/adoption, nested stable production and envelope finishing as external
`PublicationWork`. `begin_stable_parse` exposes the child owned protocol.
Neither poll performs backend work or enters a blocking driver. The synchronous
`publish_or_get` drives the same continuation externally.

The initiating context's cancellation belongs only to its subscriber. Producer
P/S task and stop scopes are independent and restore before wakes. Strong
publication delivery lasts until attached consumers drain, after which the
existing weak terminal remains. A new attachment pins a completed live envelope
under the subscription lock, or restarts production if that envelope expired.
A stable parsed value carries its retirement
interest into external Finish Work, so dropping the P continuation cannot
unlist a parse before that work finishes. Retirement checks the exact current
lane and live interests; all typed terminal/drop paths withdraw their own
registrations and task pins. Existing source/grammar fences, adoption
provenance, parser counters and complete answers on retention denial remain
unchanged. The full result/lifetime contract and caller assignments are in
[root continuations](../../../docs/arch/root-continuations.md#carrier-publication-and-stable-parse).

The charter boundary names map onto existing owners; there are no Rust types
called `RequestSession` or `ProjectSession` (the TypeScript `ProjectSession` in
`@verter/component-meta` is unrelated):

| Boundary name | Rust owner | Lifetime |
| --- | --- | --- |
| `VerterHost` | `VerterHost` (`host_construction.rs`, `host_lifecycle.rs`) | One host; the composition root |
| `HostServices` | `framework::HostServices` (`framework/registry.rs`): capability catalog, adapter registry, framework options | One host; composed once at construction |
| `WorkspaceServices` | `host_construction::WorkspaceServices`: resolve-extension policy and shared TaskRegistry | One host; attached to each workspace through `WorkspaceServices::attach` |
| `RequestSession` | `resolver_core::request_bound::RequestBoundAdapter<L>` over a `RequestBoundLifecycle` — `SessionRequestLifecycle<'a>` (`SessionResolverContext<'a>`) or `HostRequestLifecycle<'a>` (`HostResolverContext<'a>`) | One request; host, session view and request view are borrowed for `'a` |
| `ProjectSession` | `meta::MetaProject` (project lifetime; terminal `shutdown`) plus `meta::MetaSession` (session lifetime; `close`, and close on drop) | Project until shutdown; session until close or drop |

Session lifetimes are scoped. `MetaSession` lends three audited-lane operations
(capture check, output-bearing resolution, record drain) and never hands out
the host. Session views likewise expose no host accessor. LSP background
admission waits on the owning server's `HandlerActivity`, held per server, not
on process-global handler counters.

Workspace resolution exposes `WorkspaceRead::begin_resolution` and
`begin_project_resolution`. The owned subscriber transfers an independent
producer; producer polling transfers external `ResolutionWork` slices without
executing resolver or IO work. Flights and publication gates register readiness
and task edges in the host's existing TaskRegistry, injected through
`WorkspaceServices::attach`. Captured worlds, overlay input, input-budget ledger
and filesystem discovery/frozen replay survive suspension. Directory receipts
follow the continuation across worker migration. Shared-workspace attachment joins existing task
cycle authorities without replacing task identities, live waits or installed
scopes; released registration owners leave no pool history. A replaced pinned publication
is refused at the final fence. Synchronous importer/project entries drive the
same continuations externally. Adapter workspaces lacking this ownership protocol
return typed `Unsupported` from the owned entry. Full result, cancellation,
lifetime, backpressure and caller-assignment inventory:
[`root-continuations.md`](../../../docs/arch/root-continuations.md#workspace-resolution).

## Vue Macro Codegen Producer

`typeinfo/vue_macro_codegen.rs` is the sole semantic producer for compiler-facing
Vue macro DTOs. One invocation inventories one already-indexed SFC under one
request-bound `ResolverContext` and fulfills `Runtime`, `Tsc`, or
`RuntimeAndTsc` demand. Runtime and TSC bundles are independent. The explicit `prop_runtime_constructors` host read projects available props/model constructor rows from runtime demand with the producer fact versions; child completion brackets those facts through final settlement. Model rows override declared props just as runtime codegen does, independent of macro order. Degraded and non-Vue rows make no claim. Each entry is
joined to compiler syntax by stable `syntax_index`; semantic values come from
`ProjectSemanticDispatch` and TypeInfo projection, never from parser type
expansion.

The output is request-local and is not retained as an aggregate graph-id cache.
Underlying semantic queries keep their canonical memo/singleflight behavior.
The producer submits exactly one interactive scoped cache-node job per
`(canonical SFC, exact demand, session)` request. The semantic key is
content-free; resolver epoch and external-validity fingerprint live only in the
job's input pin, so an edit preserves the key while moving the pin. Every macro,
member, owner, runtime classifier, and TSC materialization stays inside that one
scheduled closure. The closure drives one pollable traversal in place
(`complete_now`). The traversal owns its fact tracer and its completeness
scopes and puts them on the thread for each poll
(`install_fact_tracer_pollable`); a new completeness scope in the traversal
is opened through its `ComputeRails` (`enter_completeness`, `observe`), never
with `ColdComputeCompletenessScope::enter()`. Its construction lane and
builder stay thread-bound for the drive. The scoped rendezvous disappears at
terminal state and is not a second cache authority.

The producer records one fact footprint, returns typed
completeness/cacheability, and reports the sorted transitive canonicals observed
by that request. Cancellation returns only typed `Partial(Cancelled)` entries,
marks the result non-cacheable, and never publishes the cancelled aggregate; a
live dedup sibling may still complete and publish to that sibling. A caller
that joined another caller's production takes the bundle only when the
producer's fact footprint validates in its own view, and not on first delivery
when the bundle reports a dependency failure; otherwise, or when the producer
was dropped while its own request is live, it begins the scoped node again
(`delivery_of`). Compile-blocker hydration (`compile_blocker_hydration.rs`)
records a refused route or a failed load as a gap, but a load stopped by
cancellation, supersession or shutdown, or the request's own cancellation,
ends the request route with that typed stop before the capture. Compile entry
points call the producer once per SFC/request for the target's combined demand,
pass `output.compiler_input()` to the compiler, and unconditionally replace the
semantic transitive-dependency axis with the returned canonical set. Public-API
rendering requests one TSC bundle; runtime rendering requests one runtime
bundle. Audited compilation invokes the producer inside the request observer
scope so its semantic reads are attributed to the same audit record.

Vue custom-element script policy is an explicit compile-profile axis:
`CompileProfile.custom_element` (host/NAPI `customElement`) defaults to `false`,
participates in the derived profile hash, and threads through
`RuntimeCompileOptions` to `CodegenOptions.custom_element`. The batch-render
lane carries the same axis as required
`CompileBatchRenderProfile.custom_element`; callers must set it explicitly.
Never infer it from template `custom_elements`, whose only responsibility is
custom-tag parsing. The standard dev/prod profiles remain non-custom-element
unless the caller selects this axis.

## Language Server Architecture

The LSP is a standalone Rust binary (`verter-lsp`) communicating with VS Code over stdio.

```
main.rs (stdio transport + CLI args + provider selection)
    |
server/ (LSP message loop, request dispatch — split post-Phase-11e into mod.rs + 8 siblings: handler_guard, provider_state, component_resolve, sync_orchestration, custom_methods, lifecycle, aux_features, nav_features)
    |
documents/       -> Document tracking and synchronization
features/        -> LSP feature handlers (see table below)
analysis/        -> Static analysis integration
css/             -> CSS-specific language features
tsgo/            -> TSGO type provider integration (LSP protocol)
tsserver/        -> tsserver type provider integration (JSON protocol)
capabilities.rs  -> Server capability registration
config.rs        -> Server configuration, ProjectConfig, ProjectRegistry, vite alias discovery
workspace_scanner.rs -> Async priority-based workspace file scanner
sync_coordinator.rs  -> Debounced type provider sync during typing
```

### Per-Project Configuration (`config.rs`)

`ProjectRegistry` groups per-project config for multi-root workspaces. Each `ProjectConfig` has: root path, `TsConfigPathResolver`, `ResolvedLintConfig`, `Linter` instance, optional `vite_config_path`/`vite_config_deps`. Tsconfig-backed projects use only tsconfig paths; fallback projects get Vite aliases via OXC static analysis (`vite_config.rs`) or trusted Node.js execution.

### TypeProvider Trait (`tsgo/traits.rs`)

Both TSGO and tsserver implement `TypeProvider`. Methods: hover, completions, diagnostics, definition, references, rename, signature help, code actions, semantic tokens, highlights, inlay hints, open/update/close file, shutdown. Object-safe (`dyn TypeProvider`) so the server is backend-agnostic.

**Provider quick-info is STRUCTURED display data.** `HoverInfo` (`verter_type_runtime/src/protocol.rs`) carries, besides the rendered `contents` blob: `display_signature: Option<DisplaySignature>` (the engine's quick-info display string VERBATIM, branded), `kind: Option<QuickInfoKind>` (closed tsserver `ScriptElementKind` mirror), `documentation: Option<String>`, and real `range_start`/`range_end` from the engine wire. Authority order: (1) per-engine normalization INTO the neutral protocol happens ONCE, at the producer's IPC boundary (tsserver reads `displayString`/`kind`/`documentation` off the `quickinfo` body; tsgo splits its PLAINTEXT hover at the first blank line — its capability handshake advertises no `textDocument.hover` member, hence no `contentFormat`, hence plaintext); (2) recovering structure OUT of the rendered `contents` string is forbidden — that consumer class is deleted (`extract_type_from_hover`, `wrap_type_block`, `replace_kind_prefix` are gone); (3) markdown renders FROM the structured fields only at the LSP hover boundary (`type_provider/merge/hover.rs`; `HoverInfo::kind_labeled_signature` is the shared `(kind) display` formatter, also the v-bind completion `detail` source); (4) an unsupplied field is `None`, never fabricated.

Per-engine availability matrix: `display_signature` — both engines wherever they answer; `kind` — tsserver-family only (LSP hover has no kind field; tsgo stays `None`, an accepted, pinned asymmetry — never prefix-sniffed); `documentation` — both (tsserver wire field / tsgo paragraph split); `range_start`/`range_end` — both (tsserver `quickinfo` `start`/`end`, tsgo LSP `hover.range`), fail-closed on unmappable positions.

**The `DisplaySignature` brand is sealed**: private inner `String`; construction only via `DisplaySignature::from_provider_wire` with a `DisplaySignatureWireWitness` (obtainable only through a `TypeProvider` impl — `provider_wire_witness()`); the sole reader is the labelled `as_display_str()`; display rewrites derive through `with_display_rewrite`; no `Deserialize`, no `Deref`/`AsRef<str>`/`Into<String>`/`Display`. Primary rail = the ordinary compile; trybuild witnesses under `verter_type_runtime/tests/cases/compile-fail/` run in the scheduled standalone lane via `node scripts/compile-contracts.mjs` (GI-20). `$/verter/getBindingTypes` projects the signature onto the client wire as `Record<string, { displaySignature: string } | null>`; TS renders it verbatim (`packages/vue-vscode/src/bindingTypeDisplay.ts`) — any TS-side re-split of the display value is a Native-vs-Compat violation.

**Semantic tokens cross the trait boundary in Verter's published legend space.** `verter_type_runtime::semantic_tokens` is the single mapping owner: `VERTER_TOKEN_TYPES`/`VERTER_TOKEN_MODIFIERS` (the arrays `verter_lsp::capabilities` builds the advertised `SemanticTokensLegend` from — pinned by `advertised_semantic_token_legend_is_the_shared_owners_published_vocabulary`), `decode_classification_2020` + `map_classified_spans_2020` (the ONE tsserver-family `"format": "2020"` decoder — `((typeIdx + 1) << 8) | modifierSet` — consumed by both the managed tsserver provider and the extension provider), and `SemanticTokenLegendMap` (name-built remap: types by index, modifiers per BIT). tsgo advertises the `textDocument.semanticTokens` client capability (the engine gates the whole feature on it), retains the server-advertised legend from the `initialize` result — for the shared attach, from the relay's in-band `InitializedWitness.semantic_tokens_legend` via `WaitInitializedResult` — and remaps per token. Fail closed everywhere: an unmappable token type or modifier bit drops the token; a session with no retained legend returns no tokens. tsgo inlay hints ride the `workspace.configuration` client capability + the read loop's `workspace/configuration` responder answering the `typescript`/`javascript` sections with nested `inlayHints` preferences (TS inlay hints are preference-gated, default off).

### TSGO Module (`tsgo/`)

| File              | Purpose                                                                                        |
| ----------------- | ---------------------------------------------------------------------------------------------- |
| `ipc.rs`          | LSP client: Content-Length framing, JSON-RPC request/response correlation                      |
| `traits.rs`       | `TypeProvider` trait definition + `TypeProviderError`                                          |
| `protocol.rs`     | Response types: `CompletionResult`, `HoverInfo`, `TypeDiagnostic`, etc.                        |
| `resilient.rs`    | `TsgoOwnedBackend`: the owned tsgo `ProviderEstablisher` (spawn `--lsp` + attach `--api`); `establish_owned` builds + establishes its `ProviderHub` |
| `project_sync.rs` | `ProjectSync`: batches `open_tsx`/`sync_tsx`/`close_tsx` calls to the provider                 |
| `merge.rs`        | Merges TSGO diagnostics/completions with verter's own results                                  |
| `mock.rs`         | Mock provider for integration tests                                                            |

### tsserver Module (`tsserver/`)

| File                | Purpose                                                                                                                                           |
| ------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| `mod.rs`            | `find_tsserver()`, `find_node()` re-exports from `verter_type_runtime::discovery`                                                                 |
| `project_router.rs` | `ProjectTsserverProvider` — the PRODUCTION tsserver provider: per-owning-project engine routing + `probe_workspace_tsserver` route selection      |
| `ipc.rs`            | `TsserverTypeProvider`: newline-delimited JSON transport, position conversion (byte offset <-> 1-based line/offset), all `TypeProvider` methods    |
| `resilient.rs`      | `TsserverEngineInputs` + the tsserver `ProviderEstablisher`; `hub(...)` builds one engine's `ProviderHub` (the router owns one per project)          |

### Per-Project tsserver Routing (`tsserver/project_router.rs`)

Generated-unit requests and writes bind through `ProviderHub::bind_project` and
`admit_request_with`. The LSP retains the exact `PublishedRoot` used by the
canonical resolver and supplies a live publication/content/project-generation
reader; the hub binds that basis to the actual serving provider and epoch.
The workspace membership query mints the complete proof for the requested
unit set. A unit is tested against the owning project's spec through its
MEMBERSHIP BASIS — the unit's own form first, then the carrier source it
projects from when that form matches no include (the reverse companion map,
handed into the workspace query as data by
`external_ts::carrier_membership_basis`, because the engine maps a companion
through its source's project: an extension-specific `src/**/*.vue` include
that owns `Foo.vue` thereby admits `Foo.vue.tsx`), while a config whose
`exclude` removes the unit's own form still refuses it. Warm same-basis requests reuse the hub admission, while an excluded,
missing, stale or wrong-project proof refuses before a provider query or write.
Generated writes use `apply_overlay`/`apply_overlay_batch` on the hub actor.
The managed composite also requires a typed `Arc<ProviderHub<P>>`; a raw
`TypeProvider` cannot fill that slot. It installs one `GeneratedUnitResolver`
which supplies resolver-produced binding inputs and complete workspace proofs,
never serving authority. The hub checks these facts before recording cold
generated state, binds them to its actual provider/epoch before live writes and
queries, and re-resolves them before replay into each fresh incarnation. Nested
hubs receive the same fact source and bind to their own incarnation; the
tsserver router keeps its existing per-project hub admission. Warm managed
requests reuse only the hub's current capability. Cold state carries no applied
receipt, and queued writes honor cancellation and expiry before recording or
forwarding. Closes retain their cleanup semantics. An
excluded unit's desired editor bytes remain held but cannot replay or appear
applied; a later admissible incarnation can restore them. Discovery loads
continue to preserve open editor overlays. `TypeProviderError.admission_refusal`
is a typed internal refusal and is omitted from serialization.
The SHARED editor-attach route (`tsgo/composite.rs`) binds through the same hub
authority: the composite holds a `ProviderHub<TsgoSharedProvider>` that establishes
the attach through the re-arm door. The hub owns shared overlay content, per-carrier
application gates and applied epochs in `provider_hub/overlay.rs`; the composite
collects inputs and calls `ProviderHub::synchronize`. Receipts list only successful
member writes with exact bytes and epoch. Every per-carrier sweep write carries a
hub-issued `AdmittedRequest` forwarded by
`ProviderHub::forward_admitted_file` — off the actor queue, because the sweep's
writes are concurrent barrier-coalesced (the single-writer actor would serialize
them into one engine program update per carrier), but with the SAME pre/post
currency checks and retirement dispositions the actor path enforces. The
resolver-side proof is decided before the attach is ever established; the
hub-issued admission binds the serving epoch and basis, so a replacement
re-admits fresh. No admission cache survives beside the hub (the per-composite
`CarrierAdmissionCache` and per-sweep admitted-units memo are gone; warm lookups
are `ProviderHub::bound_project` + the hub request cache).
Background discovery uses `load_file_with_disposition`. Open and update use the
same disposition. `Shadowed` preserves editor content and does not record a
shared overlay or a `ProjectSync` mapper. `Held` records hub desired state for
replay and does not enter the delivery ledger, and a coordinator does not mark
that IDE kind synced. `AppliedContent::Uncertified` is not a receipt. After
replay, `ProviderHub::applied_content` is the bytes the serving incarnation
accepted, including a rejected close, which keeps the prior surface. A close
is committed only after the engine accepts it. tsserver companion content
opens stay suppressed; that membership path is not a second content authority.
Document receipts require completed transport delivery. TSGO transfers its document
ordering gate to the stdin writer until the complete frame is written and flushed;
dropping the submitter cannot reorder the next mutation. Queued replacements revoke
the prior receipt, and failed or closed transports cannot certify cached bytes.
TSGO publication deduplicates against delivered bytes, never the load-only conversion
cache. tsserver uses acknowledged `updateOpen` writes for file receipts; completed
carrier registration refreshes certify carrier bytes. ProviderHub validates wrapped
provider receipts both after forwarding and during install replay, and rechecks the
live receipt on reads so transport failure cannot leave a cached hub certificate.
Direct admitted writes use the same engine-receipt check as queued mutations;
successful physical overlay withdrawal removes that receipt.
Cache-only loads remain `Held` until the wrapped provider certifies matching bytes.
When a background drain encounters a held IDE write, it calls
`TypeProvider::synchronize_pending_file`: the shared composite resolves the current
configured owner and drives the existing hub engagement/synchronization path.
This runs outside the foreground publication budget and breaks the dependency
between first query and first delivered surface. ProjectSync then certifies the
matching bytes without rewriting its captured snapshot; concurrent edits remain
protected. A lazy managed fallback staying `Held` cannot mask an applied shared
receipt.
Without a shared route (no editor rendezvous: headless clients, Neovim, Helix,
Zed, Lapce) the managed engine is the only one. The composite then treats a
`Held` managed write as that engine's demand: `ProviderHub::synchronize_pending_file`
establishes an on-demand hub (singleflight, retry cooldown), the install replays
the recorded state, and the write returns certified. Holding instead would
deadlock: an uncommitted IDE surface never issues the query that would start the
engine. A hub that establishes only explicitly treats the call as a no-op while
no engine serves. The coordinator logs an uncertified refusal while the revision
is still current as `TSX_SYNC_UNCERTIFIED`; `TSX_SYNC_SKIPPED` means the
revision moved.
Overlay close removes desired content immediately but retains an epoch-bound
withdrawal from a committed injection receipt until transport close succeeds.
A never-injected or shadow-vetoed carrier owns no transport document and creates
no withdrawal; closing it preserves any real editor document at the same path.
Synchronization drains withdrawals outside the editor-demand injection filter.
Deadlines and cancellation retain
ownership, successful reopen supersedes the pending close under the carrier gate,
and retired-incarnation closes never target the replacement transport.
A recovery drain also wakes the existing post-scan completion check. A scan that
finished during an engine replacement can announce completion once its queued
work settles, without reinitializing the workspace or polling readiness. The
waiter retains only a weak server reference and rejects superseded generations.
Independent hub groups activate concurrently. A held engine on one project
does not block another project's group. An A/B/A activation across two project
hubs keeps aliases in one ordered bulk call per delivery and sends nothing
after withdrawal. That router seam counts hub bulk calls; live tsserver/tsgo
process rebuild counters belong to the real-provider lane.
Cancellation before a queued overlay reaches application prevents both the
write and retained state. Once a direct or actor overlay write, or a withdrawal,
has reached the engine, the hub owns its acknowledgement and settlement even if
the issuer stops waiting. Issuer cancellation alone never restarts a healthy
engine. A failed withdrawal still signals recovery, and a successful withdrawal
still releases its applied receipt. The original absolute request deadline
travels with detached application; dropping the issuer does not renew it.
A basis drift observed AFTER a provider write landed splits on what drifted. A
content-only drift (another document's edit while the engine was awaited) leaves
the publication that decided membership unchanged, so the healthy engine holds
nothing the live basis excludes: the settlement is refused `StaleBasis`, nothing
is recorded, the engine keeps serving, and the issuer's fresh admission
re-applies idempotently (the direct shared write additionally closes its one
path). Only a replaced publication or project generation — where the engine may
now hold an excluded unit — retires the epoch or arms its recovery. Restarting a
project engine on every concurrent edit is the failure this split prevents.
Replay re-admits a content-only drift once at each validation checkpoint against
the same provider and epoch, without repeating provider writes. Before carrier
activation and installation, all replay admissions are refreshed in one bounded
pass. The final checkpoint requires unchanged membership and the exact replay
incarnation; a later refresh's content-only edit cannot reject installation.
Live writes still require a current full-basis witness, so replay does not warm
an earlier content binding. Changed membership fails installation.
Managed non-close mutations whose caller deadline elapses return the typed
`DeadlineElapsed` refusal; work still queued before application is discarded.
Closes and mutations without a generated-unit resolver retain ordered queued
delivery after the caller stops waiting.
Read-only queries bind only what their answer depends on and are never
re-issued. The router mints a query route through `ProviderHub::bind_query` /
`admit_query`, which fence the serving incarnation (hub, epoch, provider) and
the membership inputs (publication identity + project generation) — never the
workspace content generation and never the warm write-binding memo — and
`check_query` / `check_query_admission` settle the answer on the same terms.
An unrelated document's edit while the engine answers is therefore served by
that one engine call; a replaced engine (`StaleProvider`), moved membership or
withdrawn owner (`StaleBasis`) refuse with their own reasons. The engine
adapters bind the answer's coordinates (query-bound provider coordinates below).
The tsserver router is the issuer that answers a WRITE's basis drift with a
fresh admission (`WRITE_DRIFT_REISSUES` immediate re-issues, then
`WRITE_DRIFT_BACKOFF`): a generated-unit admission whose basis moved between
the publication read and the hub binding is re-admitted before anything
reaches the engine (`admit_current_unit`), and a carrier write the hub refused
on a drifted basis is re-applied (`settle_under_fresh_admission`,
`rearm_admitted_state`) because nothing else re-drives it. A refusal on an
unmoved basis, a withdrawn owner, or a spent budget is returned unchanged.
**Query-bound provider coordinates.** Every positional `TypeProvider` query takes one
`verter_type_runtime::provider_query::ProviderQuery` capability in place of a bare path. The LSP
mints it from the request's captured provider surface (`ProviderSurfaceSnapshot::provider_query`:
the provider path, the `DeliveredSurfaceId` and the exact bytes its offset was computed against)
and, for navigation/rename, the captured `ProviderLifecycleRoot` as its `IntendedTargets` (the
surface every foreign location is mapped through). Wrappers thread it unchanged; the router stamps
the project it admitted the query into and the hub stamps the serving incarnation
(`QueryAdmission`). Callers with no captured surface (component-meta, oracle, tests) mint
`ProviderQuery::at_engine_surface`. Each engine incarnation's transport owns a `DeliveryLedger`:
the bytes the engine holds, recorded at the wire position of the frame that delivered them. A
query binds at its own frame's position — tsserver under the lock that places the frame on its
single FIFO stdin, tsgo inside the stdin writer that alone orders its priority lanes — and
converts its request against exactly the bytes held there; it is refused with the typed
`ProviderQueryConflict` (`TypeProviderError::query_conflict`) only when those bytes are not the
ones the capability intends (a delivery the requester has not seen, even one that later returns
to the captured bytes). The binding (`BoundQuery`) retains the requested bytes and an O(1)
persistent snapshot of every delivered file; every response range — highlights included —
decodes through it, a foreign target only through bytes equal to the requester's intended surface
for it. A file the engine was never handed — it reads it itself: a closed workspace file, a library
declaration, or a cache-only `load_file` on either adapter, which puts no frame on the wire — is
`ConflictKind::Undelivered`: no disk read, timestamp or local cache identifies the bytes it
evaluated, so nothing decodes through it. A request file in that state sends nothing. Read-only
navigation (definition, type definition, references; `BoundQuery::navigation_targets`) omits only
the locations in Undelivered targets, decodes every surviving location from its own retained
delivered bytes and settles the request file plus every surviving target; any other conflict or a
failed settlement refuses the whole answer, and a non-empty answer whose targets are ALL
Undelivered returns the conflict (the LSP serves its native result). A genuinely empty answer stays
an empty success. Rename and code actions keep whole-answer refusal — a partial edit is unsafe.
For an open real target, retained provider bytes must equal its captured editor source, or
match a recorded self-file projection whose authored source equals that revision. Equal newline
counts carry no applicability evidence. `ForegroundRequest` retains the accepted projection
and its delivery bracket; the shared external-target range decoder maps through that projection
in UTF-16 and re-emits in the negotiated encoding. Source readers return authored bytes so
declaration-text validation uses the same space as those mapped ranges. An unproven target is omitted from navigation;
for edits it marks the whole request incoherent (`ContentModified`). Positions inside rewritten
specifier text have no authored correlation and follow the same refusal policy.
Bytes an engine reads out of band carry no wire position. On
tsserver the carrier store the plugin reads is their publisher (`CarrierStorePublications`, every
writer's commits, installed at spawn): each ready row carries a non-reusable publication epoch
(`ReadyFile::published_epoch`, kept across identical republication); a query observes the store's
position before dispatch, refuses if the publisher contradicts the request file's bytes, and at
settlement requires every out-of-band file it decoded through to be attested with exactly the
retained bytes at a publication no later than that position; an unpublished out-of-band file is a
`Publication` conflict. Without a publisher, the local record's stamp settles it. Every route
settles, including completions, completion details/resolve and signature help. The LSP's bounded
provider recovery re-binds a conflicted query to the surface it records now (no resync); the hub
never counts a conflict as crash evidence (it completes neutrally, neither recording an error nor
erasing crash strikes). No position is ever fabricated. Tsserver reserves its FIFO slot within
the ambient hop budget, with the 120-second writer-stall backstop when no deadline is installed.
A reservation failure releases the pending registration without cancelling an unseen sequence;
only a full, silent backstop wait contributes hang evidence. After frame placement, a closed stdin
writer releases the registration and returns the transport error immediately: a reserved permit
cannot report a receiver lost before send. With a live writer, the response wait remains unbounded
so a healthy cold project can finish.
Generated state is retained only after an applied receipt. Recovery discards
the old epoch's generated overlays; the replacement requires fresh admission
before receiving them, and the install announces exactly what it dropped
(`ProviderNotifier::admitted_state_dropped`, after the replacement serves) so
the router's re-arm hook re-registers and re-activates those carriers through
FRESH admission instead of waiting for the next ordinary publication. A
discovery load shadowed by an editor open returns
`ShadowedMutation` without an applied receipt because no provider write occurred.
Request answers are fenced again at settlement. A carrier whose owning
configured project EXCLUDES its generated units is settled TERMINALLY by the
carrier-sync gateway (membership retracted, never retried within the same
configuration; a config edit re-drives reconciliation through its own change)
— retrying the hub's `GeneratedUnitExcluded` refusal would keep provider-sync
completion unannounced forever.

The tsserver tier is served by `ProjectTsserverProvider`, NOT by one workspace-level engine. A pnpm monorepo routinely installs no TypeScript at the workspace root while each package pins its own (5.8 next to 6.0); one workspace-root resolution walks past every real install onto whatever ancestor or configured `tsdk` answers — including a library-less copy whose Program has NO default libs, so valid code reports `Cannot find name 'Math'`.

- **Engine identity** is `(owning tsconfig, real canonical tsserver.js)`. Alias routes to the same project and install share one process; distinct configured projects retain separate hubs even when they resolve the same install. Projects on different TypeScript versions never share a process.
- **Every operation is project-bound.** A provider path maps to its authored carrier source (`classify_carrier_companion`, or the publish path's registered route), then through `resolve_carrier` (`PresentSnapshotAuthoritative`) → `ProjectBinding` → `TsserverEngineBackend::ensure_project` → `BoundProject`. Discovery runs from the OWNING project's directory (`resolve_tsserver(tsdk, Some(project_dir))`), so the pnpm `node_modules/typescript` symlink canonicalizes to the real `.pnpm/typescript@<v>` install (load-bearing: tsserver finds `lib.*.d.ts` relative to its own script path).
- **Fail-closed per project.** `NotReady` / `NoProject` / `Ambiguous` / an unresolvable or TS7+ TypeScript is a DISTINCT refusal for THAT project carrying discovery's actionable install message. It never poisons a sibling project and never borrows a sibling's engine.
- **Lazy + singleflight.** Construction starts no process. ONE `ProviderHub` per engine identity (`tsserver/resilient.rs::hub`, `HubPolicy::explicit`) collapses concurrent cold demands onto one establishment and owns that engine's crash recovery. A failed first spawn fails that demand closed and the NEXT demand retries through the same hub; a hub whose engine has already served keeps the project through recovery — it records lifecycle updates for the replacement and fails queries closed until one serves. `shutdown` / `resync_open_files` / `update_workspace_folders` fan out to every ALLOCATED hub, including one still establishing.
- **Resolution caching.** Per-project engine resolution is cached under `ResolvedPublication`: the exact `PublishedRoot` identity plus content and project generations (success AND refusal), so hover/completion never repeats the ancestor walk, the `read_dir` of the install's `lib/`, or discovery's `npm root -g` fallback. A project-graph republish re-resolves; a bare `node_modules` mutation that publishes no snapshot still needs a reload.
- **`child_pid()`** returns the first started engine's PID. `$/verter/typeProviderStarted` carries exactly one PID (a single-engine wire affordance); orphan containment does not depend on it — every spawned tsserver arms its own process-group `TreeKill` and registers in the process-wide engine-tree table the client-death monitor terminates in full.

### Provider Selection (`main.rs`)

CLI arg `--type-provider=auto|shared-tsgo|tsgo|tsserver|extension|off` (from VS Code `verter.typeProvider` setting):

- **auto**: the managed fallback is CAPABILITY-driven (`probe_managed_engine` + `choose_managed_engine`): a supported tsgo (the pinned TypeScript release line, `toolchain::policy::SUPPORTED_TSGO_RANGE_LABEL`) wins; otherwise the project tsserver router serves; `None` only when neither is obtainable. The lazy managed activation applies the same order at demand time (a candidate that fails validation — e.g. `VERTER_TSGO_BIN`/`PATH` naming a TypeScript 5.x/6.x `tsc` — falls through to tsserver, and the client is sent an updated `$/verter/typeProviderStatus`).
- **tsgo**: explicit managed tsgo; falls back to the project tsserver router when no supported tsgo validates, `None` only when tsserver is also unavailable.
- **tsserver**: explicit tsserver; a workspace whose ONLY resolvable TypeScript is TS7+ reclassifies to the managed tsgo route (the native family is never served over the Node protocol).
- **off**: verter-only mode

One provider SHAPE runs at a time; on the tsserver tier that shape owns N engines (one per owning configured project). The route DECISION is taken at startup, before any published project graph exists, from `probe_workspace_tsserver` + `tsserver_route_decision` (`main.rs`): a filesystem-only sweep of every configured project under the root answering "can ANY of them obtain a servable install?". `native_family_only` (at least one project resolved, and every resolved install is TS7+) is the reclassification signal; `servable` supplies `ManagedEngineFacts.tsserver`. Provider PID is sent to the extension via `$/verter/typeProviderStarted` for orphan cleanup.

**Topology**: `TypeProviderTopology::ProjectTsserver` (wire `project-tsserver`) — "Node tsservers Verter spawned and owns, one per owning configured project, each from that project's own TypeScript". It replaced the single-engine `WorkspaceTsserver` / `workspace-tsserver`; the TS union in `packages/language-shared/src/notifications.ts` and the `packages/vue-vscode` status bar carry the same token.

**tsserver serving tiers** (floors live in ONE place — `verter_type_runtime::discovery`: `TSSERVER_SUPPORTED_FLOOR`/`TSSERVER_CURRENT_MAJOR`/`tsserver_serving_tier`/`tsserver_serving_advisory`): TypeScript `>=6` is served silently; `>=5.8, <6` is served WITH a one-time upgrade warning (TypeScript 6 or 7; 7 enables the native tsgo engine) delivered via `LspConfig.type_provider_advisory` and shown in `initialized()`; `<5.8` is served best-effort with a below-floor warning. With per-project engines the advisory is computed from the LOWEST version that will actually serve (`WorkspaceTsserverProbe::lowest_servable_version`), so a workspace where one package still runs 5.8 is advised even when another runs 6.0. A TypeScript 5.x/6.x `tsc` probed during tsgo resolution classifies as `RejectionReason::NotTsgoEngine` (the tsserver family), never as a below-floor tsgo.

**Discovery tiers** (`verter_type_runtime::discovery::resolve_tsserver`): `ProjectLocal` (walk UP from the OWNING project dir) → `ConfiguredTsdk` → `Global` (`npm root -g`). There is no bundled tier. Every candidate is canonicalized through package-manager symlinks and must carry at least one sibling `lib.*.d.ts`; a library-less install is REFUSED and the next explicit tier considered. When nothing is usable, `TsserverDiscoveryError` preserves every refusal and names the action (`npm install -D typescript`, or the `typescript.tsdk` setting).

### LSP Features (`features/`)

| Module               | LSP Method                          | Description                                                              |
| -------------------- | ----------------------------------- | ------------------------------------------------------------------------ |
| `completion`         | `textDocument/completion`           | Auto-completions (components, props, CSS classes)                        |
| `definition`         | `textDocument/definition`           | Go-to-definition: bindings, imports, CSS <-> template, DOM query selectors |
| `hover`              | `textDocument/hover`                | Hover info: types, CSS rules on elements, elements on selectors          |
| `diagnostics`        | `textDocument/publishDiagnostics`   | Script/template diagnostics                                              |
| `css_diagnostics`    | (custom)                            | Unused scoped CSS hints, cross-file cascade detection                    |
| `inlay_hints`        | `textDocument/inlayHint`            | DOM query -> matched element, `useTemplateRef` -> matched ref            |
| `folding_range`      | `textDocument/foldingRange`         | SFC block + template element folding                                     |
| `linked_editing`     | `textDocument/linkedEditingRange`   | Rename matching open/close HTML tags                                     |
| `rename`             | `textDocument/rename`               | Symbol renaming                                                          |
| `references`         | `textDocument/references`           | Find all references                                                      |
| `document_symbol`    | `textDocument/documentSymbol`       | Document outline                                                         |
| `document_highlight` | `textDocument/documentHighlight`    | Highlight same symbols                                                   |
| `code_lens`          | `textDocument/codeLens`             | Code lens annotations                                                    |
| `color_info`         | `textDocument/documentColor`        | CSS color picker                                                         |
| `formatting`         | `textDocument/formatting`           | Document formatting                                                      |
| `organize_imports`   | `source.organizeImports`            | Import organization                                                      |
| `extract_component`  | (code action)                       | Extract selection to new component                                       |
| `call_hierarchy`     | `textDocument/prepareCallHierarchy` | Call hierarchy navigation                                                |
| `workspace_symbol`   | `workspace/symbol`                  | Project-wide symbol search                                               |
| `document_link`      | `textDocument/documentLink`         | Clickable links in source                                                |
| `document_drop_edit` | `textDocument/onDropEdit`           | Drag-and-drop editing                                                    |

### LSP Feature Flow

```
Request (stdio) -> server/mod.rs -> Find document in host cache -> Feature handler -> Response (stdio)
```

### Macro Code-Action Authority: Membership, Placement, Revision

Vue macro code actions (`features/macro_actions.rs` B3/B4/B5, and the cross-file
arm `features/cross_file.rs::make_insert_into_macro` reached from
`features/component_actions.rs`) read **no macro source text**. Three separate
authorities:

| Question | Sole authority | Forbidden |
| --- | --- | --- |
| **Membership** — which slots / slot-props / emits exist | analysis rows: `AnalyzedMacro.{slot_fields,emit_fields,prop_fields}`, `AnalyzedSlotField.bindings` | any read of macro source text for a decision |
| **Placement** — where an insertion goes | an analyzer-minted `MacroAnchor`, SFC-absolute | `rfind`, brace-depth counting, `span.end ± N`, any offset not carried by an anchor |
| **Revision** — may these anchors be applied to this buffer? | the **consumer boundary**, comparing `FileAnalysisSnapshot.anchor_revision` against `AnalysisSourceRevision::of_source(live_buffer)` | trusting `DocumentRegistry::get_analysis` to have matched (its host-fallback branch is gated on `AnalysisScope::BUILD` only, not on document version or content) |

**Anchor vocabulary** (`verter_session_query::analysis::types`):

- `MemberListAnchor` — the edit capability: a private SFC-absolute
  `insert_offset` (the member list's closing delimiter) plus `is_empty` (drives a
  consumer's separator choice). Serialize-only; `data()` returns its wire form.
- `MemberListAnchorData { insert_offset, is_empty }` — the plain, public wire
  record (Serialize + Deserialize). Decoding it yields no edit capability.
- `MacroAnchor::{Available(MemberListAnchor), Decoded(MemberListAnchorData),
  Unsupported(MacroAnchorUnsupported)}` — typed absence, never `Option<u32>`.
  `Available` and `Decoded` encode to the same `available` wire arm, and
  decoding always yields `Decoded`, so serialized analysis round-trips its bytes
  but never its capability. `available()` / `is_available()` see only
  `Available`; `data()` reads the position from either arm.
- `MacroAnchorUnsupported::{NoTypeArgument, NotTypeBased, NamedTypeArgument,
  IntersectionTypeArgument, NoMemberList}` — one variant per authored shape;
  reasons never collapse. `NoTypeArgument` is the `Default`, so an anchor that
  was never published is indistinguishable from "nothing to anchor" and both
  yield zero actions. A bounds / char-boundary failure is NOT a producer variant
  — the producer cannot know the live buffer; it is a consumer-side typed miss.
- `MacroEditAnchors { type_literal, runtime_array }` on `AnalyzedMacro`, plus the
  per-slot `AnalyzedSlotField.props_anchor` — structurally paired with the member
  it anchors, so no parallel-array ordinal can drift.

Minted in `verter_semantic`'s `analysis/macros.rs` at the single `AnalyzedMacro` construction site
from the OXC nodes already in scope (`type_argument_member_list_anchor`,
`runtime_argument_array_anchor`) and inside `extract_slot_bindings_from_params`
(`object_member_list_anchor`). Publication is a pure `match` — no traversal, no
locator deref, no resolution, and no final-index stamping pass.

`FileAnalysisSnapshot.anchor_revision: AnalysisSourceRevision` (both owned by
`verter_session_query::analysis::file_analysis`; a newtype over `Hash16`) is stamped at every producer from the source node's own
`ParseSnapshot::whole_hash` — already `hash_16` of the whole file, so no
producer re-hashes. A torn generation join leaves it `Default` (unstamped), which
matches no live buffer and therefore fails closed.

**Two structural rails** (no name-keyed scanner guard lands — `CLAUDE.md` →
landed-scanner bar):

1. The membership/placement decision functions take **no `&str`**. They receive
   `action_utils::LiveEditTarget`, whose only capability is
   `anchor_position(&MemberListAnchor) -> Option<Position>`. With no `&str` in
   scope a brace scan is a compile error, not a convention.
2. `MemberListAnchor`'s fields are private, its constructor
   `MemberListAnchor::new(MemberListAnchorMint, ..)` demands the
   `verter_analyzer_mint` authority, and it implements no `Default` or
   `Deserialize`. The mint is reachable only through a direct dependency on
   `verter_analyzer_mint`, held by `verter_semantic` (the production producer)
   and `verter_session_query` (the record crate); the dependency set is pinned by
   `workspace_dependency_layers::analyzer_mint_authority_is_reachable_only_by_its_sanctioned_dependents`.
   So no `verter_lsp` path — production or test — can synthesize an anchor via
   the ctor, a struct literal, inference, or wire decoding (witnessed by the
   `member_list_anchor_*` trybuild fixtures under
   `verter_session/tests/cases/compile-fail/`: `_forge` E0433, `_struct_literal`
   E0451, `_mint_by_inference` E0277, `_wire_decode` E0277). This is restricted
   constructor access, not proof of syntax-tree provenance: a mint holder can
   pass any offset, which is why `LiveEditTarget::anchor_position`'s bounds +
   char-boundary checks stay load-bearing. LSP fixtures obtain anchors by running
   the real analyzer over fixture source (`features/macro_fixture.rs`).

`LiveEditTarget::anchor_position` is the single conversion point and fails closed
on BOTH an offset past the live source's end and an offset off a UTF-8 character
boundary. Absent anchor, unsupported anchor, or a failed conversion ⇒ **zero
actions**, never a fallback offset.

## TypeProvider Architecture

The LSP delegates TypeScript type checking to an external **TypeProvider** process. Two backends:

| Backend      | Binary             | Protocol                                   | Use Case                             |
| ------------ | ------------------ | ------------------------------------------ | ------------------------------------ |
| **TSGO**     | `tsgo` (Go binary) | LSP over stdio (Content-Length + JSON-RPC) | Fast, native TS checking (preview)   |
| **tsserver** | `node tsserver.js` | Newline-delimited JSON over stdio          | Workspace TS version, plugin support |

**tsserver kind mapping**: `parse_tsserver_completion()` in `tsserver/ipc.rs` maps tsserver's `ScriptElementKind` strings to LSP `CompletionItemKind`. MUST match VS Code's `MyCompletionItem.convertKind()` exactly. Test coverage: `test_parse_tsserver_completion_kinds_match_vscode`. Sync with VS Code source when updating TypeScript dependencies.

**Store-backed carrier refresh**: the plugin/store owns generated carrier membership and snapshots; protocol opens never carry generated bytes. `TsserverTypeProvider::register_carrier_member` hydrates local routing/position state and tracks the authored source in the explicit active working set. The first activation in a cold configured project uses one transient contentless companion open to instantiate the project/plugin, then immediately closes it; each editor-active authored source remains contentlessly open as the durable configured-project owner, matching the lifecycle official Volar/Svelte plugins receive from the editor. Workspace-discovered sources stay closed and enter project-scoped `getExternalFiles` lazily. Repeated activation is a no-op. Publishing advances the plugin's monotonic `carrierStoreRefreshToken`; a detached coalescing actor submits one background batch only after interactive traffic has been quiet for the grace window. That batch performs the constant-size `configurePlugin` refresh and one response-bearing no-op `configure` host-turn fence under a single background admission, so the project/plugin mutation queued for the next Node event-loop turn is visible before later interactive frames without paying the idle grace twice. An interactive carrier activation supersedes a running background refresh and republishes the newest working-set generation immediately. Any background refresh preempted by interactive traffic is requeued after the interactive lane becomes idle; retry is not conditional on the urgent-generation counter, because ordinary hover/completion may preempt without advancing it. The plugin compares manifest identities, reloads only changed source ScriptInfos, clears only the owning project's resolution cache, and reconciles ready authored-source roots through TypeScript's public `Project.addRoot` / `Project.removeFile` APIs. No generated file list, `updateOpen` payload, private whole-project filename reload, or per-file `projectInfo` probe is sent. Interactive requests preempt queued/running background diagnostics and refresh work through tsserver's cancellation pipe; creation of that out-of-band channel is a startup invariant, never a best-effort degradation to an unpreemptible session. Cancellation files are retained by exact request sequence until the matching response/`requestCompleted` acknowledgement (never reaped by age/count while an unbounded request may still be queued). Project-loading events suspend false hang strikes while retaining the absolute-silence backstop. The silence window begins at the later of the last engine message and the start of the current non-empty pending interval, so a request after a long idle receives the full health allowance.

**Carrier store format.** The store the plugin reads is incremental, not one rewritten manifest: `head.json` names a generation (and the store instance), `snapshot-<g>.json` is that generation's compacted base, and `journal-<g>.log` holds one checksummed line per publication naming only the rows it changes (`carrier_publish_journal.rs`). `CarrierPublishStore` folds the state once and appends one record per commit under a cross-process `writer.lock`; it compacts when the journal holds `max(64, live rows)` records, retaining the previous generation for readers mid-load. The Node `DiskCarrierStoreReader` and the Rust `PublishedStoreReader` read the head, then only the journal bytes appended since their last read, so per-publication cost on both sides is proportional to the records written. A record is committed exactly when its whole line verifies; a torn tail is never applied and is truncated by the next writer. Strict test oracles read through `CarrierPublishStore::read_published` (an error, never an empty manifest, for a corrupt store).

**`@verter/types` resolution**: generated carriers retain the public `@verter/types` import. A project-installed or project-host-resolved package is authoritative. When resolution misses, the tsserver plugin serves its bundled declaration at a virtual package path; managed tsgo rewrites only the provider buffer to an adjacent virtual declaration overlay. Neither fallback writes into the user's `node_modules`. The tsgo carrier and overlay are serialized as one lifecycle unit: load/open/update semantics match, the dependency is published before a rewritten carrier, a newly created dependency is rolled back if carrier publication fails, transition to an installed package closes the old overlay only after the unrewritten carrier succeeds, and close cleans both.

**No-silent-empty provider recovery (hover / definition / typeDefinition)**: a FAILED provider query (`Err` from router bring-up, transport, engine restart, torn publish) never degrades to a vanishing tooltip or a silently dead CTRL+CLICK. All three carrier paths share ONE bounded-recovery owner (`server/provider_recovery.rs`, provider-neutral, above the per-route trait): resync the current file, recapture the request surface, and retry exactly once against it, validating and merging against the retry surface. The retry is IDENTITY-FENCED — it runs only when the recaptured surface's carrier `source_hash` equals the initial capture's, because a concurrent edit can put a different token at the same coordinates and a cross-revision retry would return a coherent-but-wrong result for the original request; on drift the recovery fails closed to the native result. Recovery is attempt-bounded, not wall-clock-bounded; a persistent failure fails closed after the retry, a legitimate empty (`Ok(None)` / `Ok(vec![])`) is not retried, and the resync is a current-file repair on the error path — never a dependency-publication join.

**Key modules** (`crates/verter_lsp/src/`):

- `tsgo/` -- TSGO integration (LSP client, owned establishment strategy, project sync)
- `tsserver/mod.rs` -- `find_tsserver()` / `find_node()` re-exports from `verter_type_runtime::discovery`
- `tsserver/project_router.rs` -- `ProjectTsserverProvider` (per-owning-project engines), `probe_workspace_tsserver`
- `tsserver/ipc.rs` -- `TsserverTypeProvider`, newline-delimited JSON transport, position conversion
- `tsserver/resilient.rs` -- tsserver establishment strategy for its `ProviderHub`
- `workspace_scanner.rs` -- Async background workspace scanner with priority-based file loading

### Background File Sync

`initialized()` does not walk the workspace: the priority-aware `WorkspaceScanner` is started (`activate_workspace_scan`, idempotent, sticky across init generations) by the first request that demands the complete workspace inventory (the references/rename carrier frontier, or a workspace-wide enumeration through `workspace_inventory_ready`: workspace/symbol, getProjectOverview/getRouteTree/getComponentParents, global CSS classes, auto-import completion; these answer `RequestFailed -32803`, or `isIncomplete` for completion, until the scan settles) or by the init's own arming gate when the client negotiated the `carrierStoreFill` subscription and a carrier publish coordinator exists (the negotiated store-fill demand; no publisher ⇒ inert), and level 2 (`typeProviderSyncComplete`) is announced after level 1 and the pending-sync drain without waiting for a scan. Filesystem-backed tsserver continues to resolve real `.ts`/`.tsx`/`.js`/`.jsx` and `node_modules` from disk. Framework carriers are compiled on the background lane and published by authored source identity into the durable plugin store; after the carrier pass, one coalesced refresh advances metadata without making every workspace carrier a Program root. No generated file is opened over the tsserver protocol. Before every carrier unit the scanner yields to active LSP handlers, with a bounded background-deferral interval so continuous editor traffic cannot starve project-wide warmup. TSGO retains its explicit eager project-input path for carrier and plain-source materialization. Verter semantic/type-info caches remain a separate host concern; they are not serialized into either TypeScript engine or used as a substitute for its project graph.

### Public-API Entries: Response-Only vs Projection

The public-API surface has TWO consumer classes with distinct costs, split at the
entry level (`host_resolve/virtual_file_pipeline.rs`):

- **Response-only** — `get_public_api`, `get_public_api_with_mode`,
  `get_public_api_batch`: adapter declaration render ONLY (the shared
  `render_public_api_items` body). They never compose the structured component
  contract and never run the component-meta walk, so a completion-time carrier
  reconcile (`reconcile_carrier_source` → live `get_public_api`) cannot
  `ensure_loaded` an evicted child or commit child analysis (pinned by
  `completion_does_not_cold_load_children_for_native_enrichment`).
- **Projection** — `get_public_api_projection`: the ONE entry returning
  `ComponentApiProjection { response, contract }`. The mandatory contract
  composes HERE, at the demand that consumes it, under the SAME `(fixed, view)`
  capture as the render (`compose_component_contract`); composition never gates
  the response (absent/failed component-meta output ⇒ typed `Unsupported`).
  The contract stays NON-OPTIONAL on the projection type (compile-fail rail
  `component_api_projection_contract_not_optional`).

Single-knob proof that composition is projection-entry-scoped:
`response_only_public_api_render_composes_no_contract`
(`host_resolve_tests.rs`) — an armed `OUTPUT_MATERIALIZE_FORCE_FAIL_FOR`
survives `get_public_api` and is consumed by `get_public_api_projection`.

### Ordinary Carrier Import → Public-API Surface

An ordinary module import of a carrier (`import C from "./Comp.vue"` from a plain
`.ts`/`.tsx`, or from a generated carrier buffer) resolves to the
descriptor-generated IMPORT surface (`{carrier}.verter.ts`) or to NOTHING. The IDE
`CarrierIde` companion (`{carrier}.vue.tsx` / `.jsx`) is the editor's own
diagnostic root and is never a redirect target: handing it to a consuming module
makes that module's project require `jsx` (TypeScript reports TS6142 `--jsx is not
set` for a `.tsx` resolution when `options.jsx` is unset) and exposes template
lowering rather than the component's public contract.

Two owners, deliberately split:

- **WHICH surface** — `@verter/language-shared` carrier policy
  (`carrier/policy.ts::resolveCarrierImportTarget`). It derives the candidate
  path from the descriptor columns in the byte-pinned
  `virtual-file-naming.generated.ts` mirror, requires the owning project to own a
  `CarrierApi` row whose `provider_uri` IS that path (the reader matches a query
  against either `source_uri` or `provider_uri`, so identity is checked, not
  assumed), and otherwise abstains. Vue and Svelte take the same path — there is
  no per-framework branch — and a JavaScript-authored carrier (published as
  `.jsx` for the editor) still presents a TypeScript surface.
- **WHEN it is servable** — the host. For `@verter/typescript-plugin`
  (`index.ts::importedCarrierForSource`): published ⇒ resolve; owned but not yet
  published ⇒ the bounded cold read (`helpers/coldRead.ts` — last-good, else a
  short bounded block on the manifest), the same wait `readFile`/`fileExists`
  perform for a known companion, so resolution and serving cannot disagree; not
  owned, or the cold read times out ⇒ ABSTAIN.

**ONE target for every host that can choose, and there is no per-host mode.**
Both hosts that serve carriers through a `resolveModuleNameLiterals` override —
the tsserver plugin and the browser/WASM in-context service
(`packages/playground/src/editor/inContextLs.ts`) — call the same function and
get `Comp.vue.verter.ts`. A host that rewrites the specifier itself can name any
published surface, so "which one" is a POLICY question with one answer, not a
capability question with several.

This matters semantically, not just cosmetically: the two published surfaces are
NOT interchangeable. A runtime-object `defineExpose({ count })` renders
`count: typeof count` on the API surface (the setup body is emitted, so the
inferred type survives) and `count: unknown` on the declaration surface (the body
is omitted, so the binding is out of scope — see the TODO in
`crates/verter_compiler/src/tsc/script.rs`). Letting a host pick the declaration
carrier would make the same source type differently depending on where the user
reads it. Pinned at the type level by
`cross_host_import_surface_semantic_parity (#11)` in
`packages/playground/src/editor/wasmInContextLs.spec.ts`.

The engine that gets no say is **native tsgo**: it has no host plugin, so
TypeScript's own basename-append probe finds the `importDriven` declaration
carrier (`Comp.d.vue.ts`) and nothing else
(`crates/verter_type_runtime/tests/cases/owned_provider_carrier_resolution.rs`).
That path never reaches this policy, so it must not shape it — and it is a
strictly weaker surface, which is why closing the `script.rs` gap is a
precondition for relying on it. `carrierRootMembership` names the same three-way
split from the program-membership side.

Abstaining is the fail-closed state, not a dead end. Resolving to an unowned path
would produce a sticky `TS2307` no publication could clear; abstaining lets
TypeScript's own answer stand and the next publication heal it. The carrier source
is recorded in the plugin's `observedCarrierImportKeys` BEFORE the resolution
attempt, so a publication that makes it ready counts as a relevant ready-version
change and triggers that configured project's resolution-cache clear
(`clearSemanticCache`); a store-dir handoff (the cold-start window before the LSP
reports the store) clears it too. On the LSP side, `did_open` of a plain script
prewarms each imported carrier's API through
`sync_imported_carrier_api_lightweight` → `publish_carrier_to_external_ts`, and
every publish advertises the COMPLETE companion set.

Alias/`baseUrl` specifiers take the same target through the failed-lookup route;
`baseUrl` containment is boundary-anchored over the host's canonical path identity
(`canonicalPath`), never a raw substring test — a `D:\ws\src` baseUrl must accept
the `d:/ws/src/...` candidates TypeScript reports.

**Import-path completion consumes the same policy.** TypeScript's own
module-specifier path completion never consults `extraFileExtensions`
(`getSupportedExtensionsForModuleResolution` lists TS/JS extensions plus ambient
`*.x` wildcard modules only), so a plain `.ts` buffer typing `from './` was never
offered `./Comp.vue` / `./Comp.svelte`. The plugin augments module-specifier
string positions in `getCompletionsAtPosition` (`index.ts::withCarrierPathEntries`
+ `helpers/pathCompletion.ts`): candidates come from ONE manifest snapshot per
request (`DiskCarrierStoreReader::importCompletionSnapshot` — no directory
listing, no filesystem walk, exactly one manifest stat on the keystroke path
regardless of candidate count) and each must pass `resolveCarrierImportTarget`
PLUS the non-blocking readiness arms of actual resolution (a published
`CarrierApi` import surface in the same snapshot, or retained last-good
content). The guarantee is one-directional and snapshot-relative: every OFFERED
entry's accepted bare specifier resolves against that snapshot; a conflicted
(manifest-absent) carrier, an IDE-role-only carrier, a rune module, and an
owned carrier still in its publication warm-up window (no ready entry, no
last-good — the bounded cold read could still resolve it, but completion never
blocks per candidate) are never offered, and the offered name is never a
companion path. Replacement spans are computed from the literal's RAW source
characters (`rawModuleSpecifierText`), never the cooked `literal.text` whose
collapsed escapes (`.\\W.sv` → `.\W.sv`) desync spans from the file; an escape
form outside the modeled separator escapes fails closed (no entries). Entries
mirror TypeScript's path-entry shape (kind `script`, extension
`kindModifiers`, `SortText.LocationPriority`). The e2e proof on the
VS-Code-TS-service lane is `ide.complete.import-path-carrier` (shared parity
suite, Vue AND Svelte).

**KNOWN GAP — auto-import does not offer unopened carriers.** `getExternalFiles`
advertises only the companions of editor-ACTIVE carrier sources (the authored
working set, matching Volar/Svelte ownership), so an unopened carrier's API
surface is in neither the Program nor a package export map and TypeScript cannot
suggest it. The eager `CarrierApi` index that would close this
(`external_ts_sync.rs::EagerApiIndexPlan`) is landed but has NO production caller —
it is referenced only by its own tests. This is a separate missing contributor
from the redirect-target rule above; an explicitly written import resolves
correctly either way.

### Barrel-Import Eager Sync (TSGO)

When a carrier script imports through a non-carrier barrel (for example `components/index.ts`), publication follows exact configured ownership and each effective owner's `allowImportingTsExtensions` option. For tsserver, every effective owner must explicitly opt in before authored `.vue`/`.svelte` specifiers stay under the plugin + TypeScript resolver with no rewritten barrel buffer; one missing/`false` co-owner keeps the single shared buffer on the `.verter.ts` compatibility projection. Deterministic nearest-config convenience lookup is never ownership authority. TSGO retains explicit publication because it has no equivalent host plugin. Both explicit-publication paths seed from shallow import facts, walk only `ExportFrom` references, sync terminal carrier dependencies first, and publish only barrel projections whose bytes differ from disk; unchanged closure files are never pushed. The walk is cycle-terminated and complete (no depth/node cap may mint a false `DependencyReady` receipt) and yields periodically instead of truncating. Ordinary imports, dynamic imports, `require` edges, and unchanged compiled output remain provider-resolved from disk.

**Nonblocking dependency readiness**: definition and type-definition use capture-only readiness. A missing receipt enqueues/coalesces background publication but never joins it; the request queries the provider immediately against whatever project state is already valid. Rename classifies the cursor first and refuses a public component prop before provider synchronization or rename query; ordinary rename then performs the latest-current-file interactive repair and captures readiness without joining. Production navigation never waits for the barrel/publication walk. Settled publication joins exist only as explicit test setup.

**Demand-driven workspace-symbol completeness**: ordinary hover/completion/definition keep only editor-active/import-observed carriers in the provider. References and rename are different: neither tsserver nor tsgo can prove a workspace-wide result unless every framework source in the initiating carrier's configured project is represented. On the first such request, Verter reads immutable configured-project membership. Tsserver proves the frontier by promoting every current store advertisement through one `activate_carrier_members` transaction plus one interactive plugin refresh. TSGO never treats that editor-tsserver store as its witness, and proves TWO independent things about its own provider graph. (1) **Roots**: every expected carrier has receipt-gated, owner-matching IDE direct-open state. The API companion is deliberately not demanded here — the interactive IDE path never opens it for the file under the cursor, so demanding it would gate the frontier on a companion neither arm activates. (2) **Import closure**: for every carrier-import edge reachable from those carriers — direct imports, dynamic module references, and the `export … from` graph through rewritten barrels — the target's API companion (or the barrel's rewritten shadow buffer) is both LIVE and CURRENT. Roots alone prove each carrier's own symbols are in the Program, not that a cross-carrier reference RESOLVES: an importer's buffer imports the rewritten `{carrier}.verter.ts` specifier, so an unopened — or stale — API companion silently drops that importer from a project-wide answer. Liveness is the committed loaded flag; currency is a ROLE-SPECIFIC witness (the identity of the API declarations actually delivered to this provider, which only an API delivery may write — the state-wide commit stamp advances with IDE-only receipts and cannot stand in for it). An interactive IDE sync carries the liveness flag forward (that buffer really is still open) and re-observes the current projection, so an API-NEUTRAL edit stays ready with no reopen while a public-surface edit fails closed until publication delivers the new declarations. **Every writer of a shadow buffer must record the delivery it performed** — the source identity it built from AND the owner the live resolver reports — because the barrel re-publication leg skips an already-live shadow and is therefore not a recovery path: a state that sets only the liveness flag makes a delivered barrel read as undelivered-and-unowned, and the closure then refuses every project-wide references/rename answer for the rest of the session. This includes the OPEN-document own-path sync (`sync_self_file_shadow_state`), which serves the same rewritten projection when a user simply opens the barrel `.ts` in the editor; it recomputes the binding from the live resolver rather than clearing it, so `Unresolved` means ownership is genuinely unpublished. Carriers that are not import targets — a standalone initiating carrier, the file under the cursor — are never gated, and neither are targets outside the configured project. If the frontier is incomplete, the request starts the workspace scanner (first demand), signals scanner priority and fails closed instead of joining compilation or returning partial references/edits. The activated frontier stays warm for later workspace-symbol requests.

**Optional native semantic enrichment**: production LSP projection hosts use the bounded `AnalysisScope::BUILD` path because IDE projection codegen requires script bindings/macros/exports and lightweight style metadata in addition to shallow import ingress. Full template/style/cross-file Verter semantic/type-info is disabled by default and enabled only by `analysis.enabled` (or an explicitly enabled native lint surface). Native Verter hover semantics are independently disabled by default and require `verter.hover.nativeSemantics`; with that setting off, hover remains provider/CSS owned and does not synchronously enter native semantic queries. When enrichment is enabled, a lazy isolated host with one CPU worker processes immutable document snapshots after a debounce on a serialized background lane; component-meta/public-prop hydration happens on that isolated worker, and results publish only if source and version are still current. Semantic prop facts merge by authored prop name: existing source spans and native-only rows are retained, while semantic-only rows append deterministically. The component-meta output alone supplies semantic prop names, requiredness, defaults, callable roles and terminal display. A failed or absent output leaves parser definitions intact; no public-contract fallback runs. Boolean casting consumes the available runtime-constructor rows from `VerterHost::prop_runtime_constructors`, a thin runtime demand on the existing Vue macro producer without compilation. Only enrichment and child-contract completion demand this read. Unavailable rows preserve parser booleans, and other consumers retain their narrower demands. Completion consumes only already-published semantic or projection-host snapshots: it never calls `ensure_loaded`, constructs component meta, or enumerates workspace components on the default path. LSP handlers never synchronously reconstruct full enrichment from the projection host, and TypeScript diagnostics/navigation do not depend on enrichment completion.

### Diagnostic completion evidence

The coordinator's native route (`TypeProviderKind::None`) certifies its native diagnostics without querying an injected feature provider or requiring that provider's carrier surface.

`documents/diagnostics.rs` owns push ordering and completion receipts across coordinator, startup and request-side publishers. `ReadinessBasis` pins the document incarnation/revision, host diagnostics generation captured before computation and the canonical `PublishedRoot` identity. Replacing a workspace with a repeated scalar generation still invalidates the basis. `BackgroundPublication` reserves its typed `PublicationEpoch` before capture; completion additionally requires the queried provider surface stamp. Enqueue and semantic enrichment invalidate immediately; older in-flight work cannot restore readiness. Missing/stale provider surfaces and provider errors do not produce a completion receipt. The existing getStatistics response exposes per-URI version/readiness and carries no document identity; a `$/verter/getAnalysis {uri}` request is demand for that open document (`VerterLanguageServer::demand_document`: the coordinator touch, a dependency-readiness capture that enqueues its import publication when its receipt is not current, and the scanner's priority signal for it and its imported carriers), which is how a restarted E2E suite's status poll — it awaits the entry's `getAnalysis` before reading the unchanged statistics — puts its asserted document, one VS Code still holds and only replays, ahead of every other replayed open without a fresh open; editor-neutral and VS Code tests require a current receipt followed by the editor collection's quiet interval, and reject a deadline. A quiet native-only staging batch is not evidence that TypeScript checked the file. Dependency generation changes, surface retirement and close/reopen invalidate prior receipts.

**Foreground request settlement** (`documents/foreground.rs`). Every foreground route — the production `ForegroundRoute` enum: hover, signature help, definition, type definition, references, document highlight, prepare rename, rename, completion, completion resolve, code action, inlay hint, semantic tokens, and the custom `$/verter/getBindingTypes` provider route — is admitted once into a `ForegroundRequest` before any of its computation reads the document (`VerterLanguageServer::answer_foreground` admits → computes once → settles; `answer_repaired_foreground` runs the current-file repair inside the admitted request; completion resolve admits through `admit_foreground` and computes through `ForegroundRequest::compute`) and settled by its one disposition, `ForegroundRequest::settle`. Three questions are kept apart:

- **Coherence.** The answer is computed once against the admission: the requested document's revision (`DocumentSnapshotIdentity` — open incarnation, edit generation, client version and source bytes) and the published root. Every provider answer inside it closes the provider-surface bracket before it is mapped: `provider_request_surface_still_valid` / `virtual_request_surface_still_valid` require the captured `ProviderSurfaceSnapshot`'s content epoch, incarnation, owner epoch and project owner to still be the path's current ones (`ProviderSurfaceStore::captured_surface_is_current`). The content epoch (`ProviderSurfaceStamp::content_epoch`) moves only when the provider bytes, carrier source or map identity change; the owner epoch (`owner_epoch`) moves whenever the recorded project owner changes; neither returns to an earlier value, so an identical re-record passes and a content or owner change that changes back (A→B→A) fails; the incarnation moves when a closed path is recorded again. The bracket also requires the surface to be DELIVERED (`ProviderSurfaceStore::delivery_of` → `SurfaceDelivery`): the serving provider must hold exactly the captured bytes, read locally — no provider round trip — through the delivery witness the server binds at construction (`ProviderSyncDeliveryWitness`: the engine's per-incarnation `applied_content` receipt, or, for the membership-only tsserver topology, the committed publication that attests the companion — the receipt-stamped `committed_ide_surface` for the IDE companion and the receipt-stamped `committed_api_surface` for the public-API companion, never path liveness alone). Only `Delivered` serves: a record is never evidence of its own delivery, so `Unwitnessed` (no provider bound, or an engine without an application ledger — the extension-hosted provider keeps one from the language service's acknowledgements), `AwaitingDelivery` (a record that ran ahead of its delivery), `EngineDiverged` (a delivery that ran ahead of its record, or a lagging engine) and `DeliveryLost` (restart, ownership exclusion, failed delivery) do not. The payload's one-byte acknowledgement (`DeliveryCell`) is set only from that serving-side evidence and is shared by identical re-records; it tells a never-delivered surface from a lost one and never vouches for currency on its own. The foreground capture (`classify_provider_request_surface`, typed `ProviderSurfaceUnavailable`: `NotRecorded` / `OwnershipExcluded` / `SourceMoved` / `Delivery(..)`) applies the same verdict, so a request-answering route repairs the requested file's surface before dispatch (`ensure_current_file_synced`) and a passive route answers without the provider. A failed decode bracket drops that provider contribution. A bracket that holds also records the surface in the request (`ForegroundRequest::bracket_decoded_surface`, through the task-scoped active request `ForegroundRequest::compute` installs), and `settle` re-checks every recorded surface, so a surface that moves after its decode — or two contributions decoded through different epochs of one surface — cannot settle. Foreign surfaces join the same bracket: a foreign carrier IDE location (`foreign_ide_context_from_captured`) maps only while its pinned surface is still current by the same epoch check — the content/map byte oracle is not enough, since it honors a change that changes back — and a vouching foreign IDE or public-API surface (`classify_captured_api_surface`) is recorded in the request, so a foreign target that moves after its decode supersedes the navigation or edit answer. Native contributions read from an imported child record that child's host source revision as dependency evidence (`ForegroundRequest::bracket_dependency`). `resolve_component_context` and `resolved_component_document` read the child through `read_child_at_one_revision`, which compares each consumed canonical's monotonic scheduler source state on both sides of assembly. This detects A→B→A without refusing unrelated source transitions. Evidence is minted from that captured root, never from a later live hash. `VerterHost::capture_export_span` reuses the export graph traversal, captures the declaring source alongside its span, and records content or absence for every visited re-export dependency. Final settlement validates captured content, keeping eviction and identical reload harmless after coherent assembly. Native inherited surfaces retain their producer fact versions through `bracket_native_facts`. `cached_child_public_contract` and `cached_barrel_component_contract` also record the contract's `ComponentApiProjectionWitness` (`ForegroundRequest::bracket_contract_publication`), and `settle` re-validates each witness's producer read sets, so a change to anything the contract was derived from — an imported props type included — supersedes the answer even when no source the request read directly moved. Completion resolve captures the surface its provider path serves before the query and refuses (`ContentModified`, no provider query) when there is none; it brackets the captured surface after the answer and translates any returned import edit through it (`capture_resolve_surface` → `resolve_provider_auto_import_edits`), never through the surface current when the answer arrives. Diagnostics keep the byte oracle `captured_snapshot_still_honored`.

  **Delivery evidence boundary.** `SurfaceDelivery::Delivered` attests current byte equality, not the identity of the engine that evaluated an answer. The shared `ProviderQuery` retains runtime-owned validity checks from successful adapter settlement and hub settlement. `ForegroundRequest::bracket_query` keeps them through final LSP settlement; retired serving epochs and retired delivery ledgers fail even after identical replay. Routing boundaries own `ProviderQuery::isolated_attempt` children and publish only accepted results through `accept_result_from`; failed or selector-discarded attempts never change the caller's accepted evidence. The shared/managed selector passes each child explicitly to its provider invocation. The extension provider, which has no hub, retains weak application-receipt authority and decoded bytes when its receipt binding settles. Adapter target decodes also retain their exact bytes on the capability, so mapping never rereads live bytes to interpret provider offsets.
- **Applicability.** `settle` delivers an answer — an empty one included — only when the admitted revision is still the open document's, the host still answers under the request's captured `HostAuthorityView` (`VerterHost::capture_authority_view`: the published root's `WorkspaceAuthority` plus the store's project generation), and every recorded surface, dependency and captured target is current. Otherwise it answers `ContentModified`, and the original cursor is never re-run against a later revision — completion included. `verter_workspace` mints a process-unique `WorkspaceAuthority` for every published root and lets only an equivalent republication — the same `WorkspaceSnapshot` `Arc`, ownership readiness and env/identity tables, differing only in the LSP views — inherit the live one, under the publication gate; a publication that mints a new `WorkspaceSnapshot` (every project-graph, resolver and background-initialisation publication does) is an authority replacement even when its content and scalar generation repeat, and a replaced authority never returns. Cache eviction and cache-row removal are not authority changes: native dependency evidence (`bracket_dependency`, the child-read bracket, the published child-contract snapshots) is the source's committed whole hash (`registered_source_whole_hash`), which an eviction re-committing the same bytes leaves unchanged, never the scheduler revision token it advances; an already computed native answer is checked against the same content (`source_feature_document_is_current`), while the semantic generation only rejects obsolete native publications before they are read. `ForegroundRoute::class` names each route's `ResponseClass`, and the disposition branches on it:
  - **Informational** (hover, signature help, document highlight, inlay hints, semantic tokens, binding types) captures no other document; only the request gate above applies.
  - **Navigation** (definition, type definition, references). Every location in another document open in the client is decoded through the bytes of the revision the request captured for that document: a provider location in a non-carrier file through `ForegroundRequest::target_source` (the server's `target_source` reader), a foreign carrier IDE or public-API location through `foreign_ide_context_from_captured` / `classify_captured_api_surface` (which require the open revision to hold the surface's carrier bytes and record it), and a host export span through `ForegroundRequest::host_target_source` (an open target whose bytes differ from the host source the span was computed against marks the request incoherent). The first decode of a document captures its revision (`ForegroundRequest::bracket_target`); every later decode of it in the request reads that capture. **Defined outcome for a target changed between capture and delivery: the whole request fails with `ContentModified`** — for definition, type definition and references alike; no partial location set is delivered.
  - **Edit** (rename, prepare rename, completion, completion resolve, code action) captures its targets the same way and fails the same way when a captured target moves before settlement. Edit-bearing answers that carry a `WorkspaceEdit` (rename, code action) settle through `answer_repaired_edit_foreground`, which binds the settled edit through `ForegroundRequest::bind_edits` → `action_utils::bind_workspace_edit`, the one LSP edit builder. The client's `workspace.workspaceEdit.documentChanges` capability is negotiated at `initialize` (`WorkspaceEditSupport::negotiate`, stored as `client_applies_versioned_edits`) and captured at admission. A `documentChanges` client receives every text edit as a `TextDocumentEdit` naming the version from the request snapshot — the admitted version for the requested document, the captured version for any other open target, `null` only for a target not open in the client — so a stale edit is rejected by the client rather than misapplied; `WorkspaceEdit.changes` is never delivered to it. A client without that capability receives only `WorkspaceEdit.changes`: `bind_workspace_edit` downgrades every `TextDocumentEdit` to it, and an edit carrying a resource operation (extract-component's `CreateFile`) is refused whole (`EditRefusal::ResourceOperation`), so that code action is withdrawn rather than offered without its creation step. For both, an edit targeting a document open in the client whose revision the request never captured is never delivered, in whole or in part: it refuses a rename with `ContentModified`, and withdraws that one code action while the other, independent actions are still offered (`EditBearing`). Completion and completion-resolve `additionalTextEdits` address only the requested document, so their version is the admitted one the request gate already validates; completion resolve and the native component auto-import place their edits only through the captured revision whose bytes the captured surface's map was built from, and otherwise mark the request incoherent.
  Real targets closed in the client, including the carrier source behind IDE and public-API projections, retain the exact decoded source and must still hold those bytes in the workspace at mapping and settlement. A changed closed target refuses the whole request for both versioned and unversioned clients. Every edited existing target requires captured evidence; a newly created resource instead records an explicit absence proof, validated separately at settlement.

- **Publication freshness.** The diagnostics generation, `ReadinessBasis`, `PublicationEpoch` and `BackgroundPublication` serve diagnostics publication only. A diagnostics-generation move, an identical surface re-record or an equivalent root publication never re-dispatches the provider or answers `ContentModified`; there is no recompute loop and no recompute bound.

Request routes (hover, definition, type definition, references, rename, prepare rename, signature help, code action) run their current-file repair after admission, inside the request; definition's native leg, its provider leg and every early native return settle through the one admission. Passive decorations (document highlights, semantic tokens, inlay hints) keep their cache-only policy and run no inline IDE repair. Completion waits (bounded, event-driven) for the document's registration when it races `did_open`, then admits once under the edit-commit fence (`answer_foreground_after_edit_commit`), so an edit queued ahead of it commits first and the request pins the revision it was sent against; an edit, close/reopen (including one that reuses the client version) or authority replacement before settlement answers `ContentModified`, and the client's next request is admitted against the new revision. Cancellation and provider failure are never `ContentModified`: a cancelled request drops its future and with it every request pin (document source, published root, recorded surfaces and dependencies); the current-file repair (`ensure_current_file_synced`) runs as its own task, so a request cancelled after its provider write reached the engine drops only its wait and the write still settles and records its surface. That task re-opens the caller's ambient request deadline (`verter_type_runtime::deadline::current` → `with_deadline_at`), so the repair's provider writes stay bounded by the request's instant and a managed write queued past it is refused by the hub rather than applied after the client gave up. A provider failure takes the bounded recovery and otherwise fails closed to the native answer. Live reads of the requested document still taken inside handlers — its native analysis, feature snapshots and registered structure — are revision-gated by the admission but are not yet request-owned views; the captured host-view work owns moving them behind the request context. The request-validity harness (`request_validity_tests`) drives every production route through steady, control, liveness and pin rows; its controls require a surface map change or A→B→A after admission to end in a non-success outcome. Completion provider errors use the same one-repair/one-retry owner as positional queries: await the engine-specific write barrier, recapture the surface and remap the requested position. No sleep certifies readiness; persistent errors fail closed and never supply a provider result.

If workspace compilation advances the host diagnostics generation or replaces the canonical workspace root during publication, the rejected writer reserves one refresh epoch and wakes the coordinator for a diagnostics-only replacement. The coordinator atomically claims that epoch before cancelling or invalidating anything: a delayed refresh cannot displace a newer publication or reopened document. This is driven by basis changes, not a timer that repeatedly retries unchanged failures. Post-scan and importer scheduling still own changes that happen after a publication has finished.

The provider result must also attest completion: tsserver requires successful semantic, syntactic and suggestion responses; both foreground and background tsgo pulls propagate transport errors. Diagnostic crash quarantine returns an error, never a successful empty result. Cached source bytes cannot validate a diagnostic fallback because imported dependencies may have changed. The neutral harness waits for all requested document versions to register before starting its compiler quiet window.

**Post-scan completion** (`VerterLanguageServer::complete_post_scan`, `background_init.rs`): the post-scan drain advances the diagnostics generation of every carrier it settles, after their earlier publications completed, so each settled open document is owed a fresh publication there. `background_init` owns NO diagnostics publisher: both its post-init and post-scan steps call `rearm_open_document_diagnostics`, which retires each document's completion receipt and hands it to the debounced coordinator with receipts stamped in MRU order. A sweep that pulled inline served the open documents one after another in arbitrary order (tens of seconds after a restart that replays every editor) while discarding the publication the coordinator already had in flight for them. Pending provider work gates only what it actually blocks: a document that is itself still queued in `pending_snapshot_provider_sync` is skipped (no completion receipt), and `typeProviderSyncComplete` stays suppressed while ANY retry is queued or once the init generation is superseded — but an unrelated pending carrier never starves the healthy open documents of their refresh.

**One meaning per readiness notification.** `$/verter/typeProviderSyncComplete { gen }` is sent ONLY by `complete_post_scan`, with the init generation, and means level 2 of the readiness ladder. The per-publication ping an editor-owned TypeScript service needs (refresh your view of the carrier store) is the separate, payload-free `$/verter/carrierStoreChanged`, sent after every coordinator sync and store write to a client subscribed to it — including one trailing ping when a DEMANDED workspace scan settles after publishing carriers (`activate_workspace_scan`'s completion waiter; the scan is the only publisher on the editor-owned tier, and it is started either by a request that needs the complete inventory or by the negotiated `carrierStoreFill` subscription the extension declares at initialize — the store-fill demand — with `$/verter/carrierStoreReady` itself only reporting the store dir the extension hands to VS Code's own TypeScript service), and including a store publication that a detached successor pass recovers AFTER the settle compare saw an unchanged counter (`announce_recovered_store_fills`, parked on the pending-sync progress signal independently of the level-2 gate over a publication baseline captured BEFORE the workspace scan window opens — so a fill that drain itself recovers while the completion gate has not yet checked the queue, a fill a successor pass lands while that gate is still parked open or after it closed, a fill recovered while an unrelated still-queued carrier keeps that gate parked open (the tail does not wait for level 2), is pinged too, and no settle-compare-to-baseline handoff window can swallow one; without it a failed-then-recovered fill leaves the subscribed editor on an empty store view until an unrelated refresh). They were once one method: the ping carried an unrelated content generation as `gen`, so every gate keyed on level 2 (the VS Code E2E harness, dx-harness startup gate) was released by the first carrier write. Init generations also restart at 1 with each server process, so a log-scanning gate must only read lines written after the restart it is waiting on (`e2e/lib/typeProviderSyncLog.ts`).

**Watched dependency changes** (`handle_did_change_watched_files`, `refresh_open_importers_after_disk_change`): a disk create/change/delete of a file that is not open in the editor (a) reads the transitive importer closure BEFORE applying the change — an unresolved import is reachable only through the extension-stripped stem that query unions in (`EdgeStore::remove_file` removes the file's OWN outgoing edges and keeps the reverse buckets that name it as a target, so its importers stay reachable after a delete and a later re-create); (b) applies the `WorkspaceChange` to the VFS whether or not the host ever tracked the file, so a cached presence/absence answer moves with the disk; then (c) once the provider state has committed (after the awaited delete/carrier work, or at the end of the spawned non-carrier resync) re-records every importer's import edges and, for the OPEN ones only, advances the diagnostics generation, drops the cached document half, and arms a diagnostics-only publication — which retires the prior completion receipt. Closed and unrelated documents are never scheduled; an editor-open file ignores disk events entirely. Non-carrier changes are also FORWARDED to the provider before the importer refresh (`forward_watched_files_to_provider` → `TypeProvider::notify_watched_files_changed`, default no-op): an owned TSGO has no file watcher of its own under Verter, declares `workspace.didChangeWatchedFiles.dynamicRegistration`, and only re-reads a changed or deleted dependency when it receives `workspace/didChangeWatchedFiles`. Carrier paths are excluded — the carrier store is their authority.

**Retries are for states a retry can change.** `pending_snapshot_provider_sync` gates `typeProviderSyncComplete`, so an entry that can never settle suppresses level 2 for the whole session. Three such states are terminal instead: a non-carrier script with ownership ready and no nearest config (`SyncOutcome::Terminal`); a carrier publication that carries no `CarrierIde` companion (nothing to activate — only a source change can produce one, and that re-enters through the ordinary sync); and a content-transition heal whose generation did not move (`record_content_transition_at` is strictly increasing, so a heal is always observable). A carrier whose IDE output is cold is COMPILED by the gateway (`ensure_ide_compiled` then `get_ide`) rather than published API-only: publishing the narrower set would shrink the carrier's advertised companions and strand the open document's IDE member.

**TSGO owned provider: one ordering barrier per API query.** The `--lsp` and `--api` sides are separate connections; an API query must observe every editor write already sent on the LSP side. Writes only mark `LspWriteBarrier::note_lsp_write`; `settle_lsp_writes` runs lazily before an API query, at most once per batch of writes, and the barrier request is the syntax-only `textDocument/foldingRange` — a diagnostic pull there costs a full semantic check per write.

**SHARED (editor-owned) overlay injection uses the same kind of barrier.** `CarrierInjectionChannel::sync_overlay` awaits `CARRIER_SYNC_BARRIER_METHOD` (`textDocument/foldingRange`), the only request the relay allowlist admits besides `custom/initializeAPISession`. Known limit: injection is still one control round-trip per overlay on a strictly serial control channel, and the editor's engine rebuilds its program per injected file (~240 ms each on the parity fixture). After a workspace scan the import closure of one open file is ~80 overlays, so the first request can exceed `SHARED_OVERLAY_TIMEOUT` (20 s) and activate the sticky managed fallback. The fix is batched injection (N `didOpen`s, ONE barrier), which needs a control-protocol addition. The shared engage path logs its timings at debug (`verter_lsp::tsgo`).

**Reverse edges mirror the importers' forward state** (`verter_workspace::exact_resolution::EdgeStore::remove_file`): removing a file as an OWNER retracts only its own forward edges. The buckets naming it as a dependency TARGET stay, because its importers still name it; each importer retracts its own entry when its edges change or it is removed. This is what keeps `affected_canonicals` correct across the ordinary editor ordering — importer recorded first, dependency then created or changed on disk (its watcher resync is a `host.remove` + reload) — where re-recording the importer's unchanged edges is an idempotent no-op that could never restore a dropped bucket.

Publication admission reserves its epoch before capturing document/host snapshots. A suspended old capture cannot invalidate newer work when it resumes.

Project routing preserves bulk carrier activation and change notifications: resolve each member's live ownership, group by the actual provider instance and preserve input order within each group. Scalar editor opens remain scalar. Splitting a bulk activation into scalar calls repeatedly rebuilds configured TypeScript projects while membership gates are held and can stall unrelated IDE requests.

### Retention across a document lifecycle

A document CLOSE is the moment its edited versions become unreachable, and the close lifecycle now releases what the session retained for them instead of leaving it to amortised sweeps: `handle_did_close` asks the indexed artifact store to reclaim retired versions no captured root still sees (`VerterHost::reclaim_retired_artifacts`), `VerterHost::evict` evicts the closed document's semantic caches (`ProjectTypeStore::close_canonical`: memo entries, union views, signature-token roots and shape-cache entries bound to its content; the nodes are destroyed as their last owner releases them, and ids are never reused), and the artifact store sweeps as soon as one file holds more than two retired versions (`RECLAIM_TRIGGER_CHAIN_LENGTH`), not only every 64 retirements. Retirements during an edit burst stay reachable from the store view published before it, so the amortised sweeps then keep them; when the store-view manager replaces that view, and again before it hands out its current view, its external producer/compatibility driver asks the store to sweep (`FileArtifactStore::reclaim_after_root_release`, a no-op unless a root was released and a sweep left versions behind), so superseded versions and their parse-snapshot leases do not outlive the next answered request even when a caller released the old view only after its replacement was published. The carrier publication store keeps at most two persisted parse candidates per file, prunes superseded lanes when a file publishes new content, and keeps exact audit counters over a bounded event window. Diagnostics publication no longer holds a mutex across the client enqueue: the send registers a cancellable slot under the diagnostics state lock, and a close CANCELS a suspended send instead of waiting for it.


**A close evicts caches; counted ownership destroys nodes.** `VerterHost::evict` runs `ProjectTypeStore::close_canonical` synchronously: it evicts the semantic-graph and shape-cache owners bound to the closed content (memo candidates, union views, hash-cons memos, signature-token roots, shape entries) and drains the destroyed-node sidecar log. Each closed node is destroyed when its last owner lets go, so a computation still holding one keeps reading the same payload, and nodes the reload interns are never touched. There is no activity gate, no queued release and no watermark; `verter_lsp` holds the host as a plain `Arc<VerterHost>` (`documents::SharedHost`). `retention.closesApplied` / `closeElapsedMaxMicros` / `lastClose` report what closes cost, and `pendingDestroyedNodes` the bounded sidecar log.

**Node ids are monotonic, node storage is chunked.** A `SemanticNodeId` is never reused (ordinals name nodes in keys and sidecars), but the arena stores slots in 256-id chunks keyed by `id >> CHUNK_BITS` and drops a chunk once every slot in it is destroyed, so its memory follows the live set rather than the ids ever handed out (`node_slot_count` is the id space, `node_storage_slots` the physical slots the retention snapshot reports as `semanticNodeSlots`). A destroyed id reads as `Opaque(Miss)` whether its chunk is gone or not. The relation-proof and relate-key tables are sparse ordinal maps (`semantic_query_memo/intern_table.rs`) for the same reason. `$/verter/getStatistics.retention.heapInUseBytes` is the platform allocator's exact in-use figure (HeapSummary / mallinfo2 / malloc_zone_statistics), the churn lane's retention instrument for the server: unlike RSS it carries no allocator settling.

**Framework surface DTOs are windowed per owner.** `FrameworkSurfaceStore` (the per-content props/emits/slots cache behind `vue_macro_dtos_with_ctx`) keeps the newest `CONTENT_VERSIONS_PER_OWNER` content versions per owner file, refreshed on every warm read; an older version's entries are evicted on insert and recomputed on demand. Before the window every edited version kept its full normalized surface for the life of the session.

`$/verter/getStatistics` reports the host's retained object set under `retention` (live and retired artifact versions, captured roots, parse-snapshot leases, carrier candidates and lanes, semantic nodes, memo entries, shape entries, flow-slice entries, mapper fingerprints, charged bytes and pressure refusals), read live from the owning structures. The endurance churn lane (`pnpm --filter @verter/dx-harness test:endurance`, `test/endurance.churn.test.ts`) reads it at every quiesced checkpoint and fails when any counter grows per cycle, alongside the per-window process-tree RSS slope over the criterion's 1000 cycles and the pressure-refusal count.

**Host close and the release boundary.** `VerterHost::close()` is a full, reusable teardown: after the cascade releases every cache owner (scheduler files, artifact store, resolver, store-view snapshot, semantic memo via `bump_project_generation_and_evict`), it clears the flow-slice substrate (graph bundles, slice plans and lowered slices, which sit beside the artifact store and are otherwise evicted only per canonical on upsert/remove), gives up the semantic store's hold on its global primitive vocabulary (`SemanticGraphStore::release_vocabulary`: an unheld vocabulary node is destroyed, a held one dies with its last reader, the next intern re-establishes it), and reclaims what only those owners reached (`reclaim_released_storage`): retired artifact versions nothing roots (their decl memos hold the parse leases, their prepared declarations the pooled identities), then `SemanticGraphStore::release_drained_storage` (destroyed-node sidecars, the dependency-rail interner's dead entries and drained tables, the dedup tables of arena shards that index no node), then `IdentityInterner::shed_pool_only`. Each step frees only storage whose last referent is gone: a result, signature read view or artifact a caller holds across the close stays valid and keeps exactly its own charges until its last handle drops; nothing is revoked, no arena is swept, and another host's data and charges are untouched. The production semantic context is a process-permanent record minted when a `ProjectTypeStore` is built, so it is part of construction, not residue of the first workload. Close does NOT wait for the parse releases its lease drops queue. `VerterHost::release_completion()` is the public completion boundary (production API, no feature gate): opening it reclaims unrooted retired versions and sends one marker job to every spawned decl-lowering worker; `HostReleaseCompletion::wait()` returns once every worker shard has applied every release recorded before the boundary opened, then reclaims the pool/sidecar storage those releases and any reader dropped before it left behind. Releases recorded after the boundary opened (a concurrent reader drop, a later close) need a later boundary; an empty or repeated boundary completes at once; a worker that stopped before its marker fails with `ParseReleaseError::WorkerStopped { shard }` (watched through a per-worker liveness channel, never a hang). Lease drop stays nonblocking; the boundary takes no lock a worker needs and must never be awaited from a lowering job. The owner-level boundary, with a non-blocking `try_complete`, is `DeclLoweringService::release_completion`. Measurement order for a closed-retained reading: `close()`, drop held results, `release_completion().wait()`, then `retention_snapshot()` (reporting `identity_pool_entries`; test-support snapshots additionally expose `identity_pool_bytes`, and the graph's test-support `store_storage_pins_for_tests` includes the structure-bit table, so charge witnesses can measure backing drainage independently); for a host-drop reading, take the closed-retained reading first and then drop the host — the dropped host's worker shards are already empty, and its remaining stores release synchronously. Public-host proof: `tests/cases/g_session/host_close_reuse.rs` and, for an unprimed host's first flow returns, `tests/cases/g_session/flow_return_close.rs`; owner proof: `decl_lowering_release_tests.rs` in `verter_semantic_source`.

**ACTIVE-occupancy witness.** `VerterHost::mint_active_occupancy_owner()` mints an explicit workload owner on the aggregate account, and `open_active_occupancy_window(&owner)` (both only under `test`, `test-support` or the default-off `verter_session/soak-support`) opens a measurement window on the same account `retention_snapshot()` reads and the host's semantic stores charge; the workload reserves through `reserve_as(&owner, ..)`. `finish().attributed()` gives the owner's own peak ACTIVE bytes: other identified owners are excluded, and untagged or mixed-provenance ACTIVE transitions inside the interval reject the witness. Build the soak/tooling runner with `--features verter_session/soak-support`; semantics: `/type-cache-architecture` → Aggregate retention account → ACTIVE-occupancy windows.

**Held-answer charge witness.** Under the same `test`, `test-support` or default-off `verter_session/soak-support` profile (capture and `semantic-observe` off), `HeldChargeWitness::of_flow_return(&result)` observes what a flow return delivered by `get_flow_return_type_with_audit` keeps charged, allocation by allocation: its shared payload (`Retained` while a cache candidate holds it, `Pinned` with the same bytes once `close()` retires the cache, released by the last reader), and its delivery bookkeeping, pinned and charged apart. Each entry carries the bytes the allocation measures, so a consumer checks an exact transfer against the allocation itself rather than another transfer or the shared account totals. Reading it changes no charge or lifetime. Contract: `/type-resolution` → `references/counted-node-ownership.md` → Held-answer charge witness.

**Resident occupancy snapshots.** Capture-summary and skeleton-name-index counts
follow their shared allocation's lifetime through `ResidentCharge`. Each storage
kind's ledger updates all occupancy slots and its allocation total under one
short mutex, and snapshots copy them under that same mutex. Worker-thread
release and recharge cannot expose a partial update. Different storage kinds
are sampled independently; the whole host snapshot is not one atomic reading.

### Freeze Prevention (Fast Typing)

Three layers prevent tokio runtime starvation during rapid typing:

1. **Latest-value SyncCoordinator** (`sync_coordinator.rs`): dispatch order is part of the contract, because a restart replays every open editor at once. (a) ONE document per dispatch — the provider sync is awaited inline, so a batch taken at once is a batch nothing can overtake; deposits are absorbed before every choice. (b) The choice is the document the USER touched most recently: `PendingSignal::user_received_at` (set by `signal`, never by `signal_diagnostics_only` / semantic-ready / refresh / importer / init re-arms, which restamp `received_at` for every open document) maxed with a live `touch` (`SyncCoordinatorHandle::touch`, fed by `touch_mru` on every interactive request); background-only work follows, newest first. (c) Provider diagnostic pulls are bounded (`max_inflight_diagnostics`: tsserver-family 2, TSGO 8): a pull handed to the provider sits in a queue this side cannot reorder, so its depth is the floor on how long the next document the user turns to must wait. With every slot taken no timer is armed; a `PullSlot` guard frees the slot on completion AND cancellation and wakes the loop. `didChange` performs no provider I/O. It commits the registry/host snapshot, replaces the file's pending signal in a map, and best-effort wakes a capacity-one channel. The single coordinator debounces the latest value per canonical file; edits cancel only detached stale diagnostic tasks, never a provider-state commit that may be mid-transaction.
   A live touch is consumed only when diagnostics publication is handed off. Lane contention, sync retry and dependency holds preserve it in the pending signal; a touch received during an inline sync survives the older publication. The deterministic control is `a_document_touch_survives_a_busy_lane_retry`.
2. **Version-fenced staged push diagnostics**: LSP uses push diagnostics exclusively (no pull/`diagnostic_provider`). After the quiet window, the coordinator computes the provider-free Verter/ownership batch and publishes it immediately if URI, source identity, and exact document version still match. Provider diagnostics run afterward on a cancellable detached task and replace that batch with the merged result under the same exact-version/source fence. A slow or hung provider therefore cannot starve Verter-owned errors/hints, while a newer edit cannot publish an older batch. Completion of optional native semantic enrichment broadcasts a versioned `SemanticReady` event that invalidates only the Verter diagnostic cache and schedules a diagnostics-only pass: it never repeats provider file sync or graph refresh. Broadcast lag recovers by scheduling every open document once; channel closure terminates the coordinator instead of spinning.
   **Background pulls never fill the window** (`max_background_diagnostics` = `max_inflight - 1`, clamped to 1..=2). A pull is background when its signal has no `user_received_at` and its document has no live touch (re-arms, semantic-ready, refreshes, importer arms). Background work is excluded from both the deadline and the choice once that bound is reached, so one slot always remains for a document the user turns to; and the bound is small in absolute terms because every background pull is an engine check competing with the interactive request the user is waiting on.

   **Scan gate** (`SyncCoordinatorHandle::set_workspace_scan_in_progress`, raised when the scanner is installed, lowered by `complete_post_scan` BEFORE its re-arm, and lowered by a cancelled waiter only while its init generation is still current). While a workspace scan is publishing carriers into the provider, every document is still SYNCED, and every document — opened, replayed (a restart replays every open editor as an OPEN) or being edited alike — is pulled only once its DependencyReady receipt is current. An edit is no exemption: it changes the document, not whether its dependencies have been delivered, so the edited document keeps its sync and its place in the ordering but not an uncertified publication. The receipt is current (`ImportSyncMemo::is_current` under `dependency_freshness_key`, the same receipt navigation captures): its import closure is then in the engine, so the scan still publishing unrelated documents cannot change its answer, and it is certified without waiting for the scan or level 2. A document whose receipt is not current fails closed: the coordinator HOLDS its publication (synced, not pulled, not certified) and re-checks the receipt on every loop wake, so it is released the moment the receipt is current — whether the background import publication minted it (`SyncCoordinatorHandle::dependencies_settled` is only the wake) or an isolated edit elsewhere re-currented it (`handle_did_change` wakes the loop after `promote_after_isolated_edit`) — or the scan ends and releases everything held. A route with no type provider (verter-only, editor-owned tsserver plugin) has no receipt to wait for and publishes its documents during the scan; its Verter-owned diagnostics read no scan-mutated provider state. A released publication that already has a pending entry coalesces into it (forcing diagnostics, keeping that entry's instant). Level 2 keeps its meaning: it is still sent only by `complete_post_scan`.

   **Decorations obey the same gate** (`VerterLanguageServer::decorations_must_wait`). The editor asks for semantic tokens and inlay hints on its own, for every visible document, the moment the server is up. One such request answered mid-publication makes a lazily-building engine (tsgo) build a program from the half-published workspace; absorbing the rest into that program costs roughly TEN times a cold build (measured by replaying a recorded session against tsgo alone: 30 s worst request, against 2.7 s when no request precedes the last publication — the time is module-resolution `stat` calls). So those two handlers skip the type provider while the scan flag is up, exactly as they do during the typing cooldown, and `complete_post_scan` asks the editor to pull them again (`workspace/semanticTokens/refresh`, `workspace/inlayHint/refresh`) — only when the client advertised `refreshSupport`, and never awaited, because readiness must not wait on an editor's reply. User-initiated requests (hover, definition, completion) are not gated.

   **Bounded outbound transport** (`crates/verter_lsp/src/outbound/`). Verter owns the LSP transport writer: `outbound::serve` replaces tower-lsp-server's `Server::serve` (it still drives `LspService` for dispatch, `$/cancelRequest`, `shutdown`/`exit`), and the server sends ONLY through its `Outbound` handle (`VerterLanguageServer::new(outbound, config)`, `ServerCore.client: Outbound`; tower's `Client` is never used to send). An `Outbound` accepts exactly one writer. Every message is accounted in one of three classes, each against its own `ClassBudget` in `OutboundBudget`, by count and serialized bytes from production until its write completes (`Outbound::load()` / `high_water()` → per-class `ClassLoad { admitted, waiting, shed }`); a lone message larger than its byte budget is admitted alone and written whole, never truncated. The writer takes the next message only when it is about to write it, by priority RESPONSE → CONTROL → REPLACEABLE, so the transport itself holds at most the one frame being written. RESPONSES: handler results are serialized and admitted; one produced while the admitted set is full WAITS, accounted, and keeps its handler's `LSP_MAX_CONCURRENCY` slot until admitted — the dispatcher never blocks on admission, so running handlers keep being polled. Cancellation notifications, the first shutdown request and exit use two reserved lifecycle slots even when every ordinary slot holds a response waiter; the first shutdown reply has one extra accounted waiter, and duplicate shutdown requests use ordinary slots. A failed write ends the session: `serve` drops input reading and every running handler. CONTROL (`control.rs`): every notification and server→client request (`send_notification`, `send_request` with Verter-assigned ids whose replies `serve` routes back, `show_message`/`log_message`, refreshes, `register_capability`) is admitted within budget in offer order; producers that find it full wait in ONE first-come line, accounted with their exact bytes — awaiting producers hold their place (cancelling withdraws), synchronous producers (`LspNotifier`) use `notify_detached`, whose waiting messages are capped at one control `ClassBudget`; a newer one sheds the oldest waiting detached message (counted in `ClassLoad.shed`), never an awaiting producer's message or a request. An oversized detached message that cannot be admitted immediately is shed instead of bypassing the waiting byte ceiling. As on any LSP client connection, notifications before the `initialize` response are suppressed (window messages excepted) and requests then fail as not initialized. REPLACEABLE (`replaceable.rs`): every `publishDiagnostics` leaves through ONE `ReplaceableLane`, built by the `Outbound` and handed to `DocumentRegistry::with_diagnostics_lane`. At most one payload per document is admitted or waiting (a newer epoch retires the older one at once, even while the newer one waits; an older one never overtakes); waiting payloads are admitted strictly in offer order. A publication stays retractable until the writer takes it: the registry passes a `still_current` check (its epoch, read under the diagnostics-state lock that `take_uri` cancels under, plus the basis's compiler generation and workspace root) that the writer evaluates AT THE TAKE, so a publication superseded or closed before the take is retired there even if its publisher has not yet run; only the frame already being written may finish. When the writer ends, held publications resolve `Delivery::Closed`. Tests drive a server without a byte stream through the `#[cfg(test)]` in-process writer `Outbound::wire()`. The server emits no standard partial results; responses are always complete. The frame reader resynchronises on the next usable `Content-Length: <digits>` header (a token inside the malformed body does not qualify) after a header block without a usable length and reads bodies incrementally. Guards: `outbound::tests`, `outbound::transport::tests`, `a_stalled_transport_never_writes_a_cancelled_publication`, `a_cancelled_publication_is_retired_when_the_writer_reaches_it`, `a_stalled_transport_retires_publications_from_an_outdated_environment`, `outbound_slow_client`.

   **A committed receipt can be outdated by another document's pass.** A compile advances `diagnostics_generation`, and computing a parent's diagnostics compiles the children it imports. When that lands AFTER the child's receipt was committed, no publication of the child is in flight to notice and no editor signal follows, so the child would read "not ready" until its next edit. Every `DocumentRegistry::publish_diagnostics` exit therefore runs `refresh_outdated_receipts`, which applies the same `refresh_superseded_diagnostics` rule (current snapshot, unmoved epoch, moved generation) to every committed receipt. It converges: compiles are cached per profile, so the refreshed pass does not advance the generation again.

   **An incomplete receipt is settled by the commit its capture missed.** A publication reads the committed provider surface once, when it builds its provider batch (`publish_merged_diagnostics` calls `DocumentRegistry::observe_provider_surface` immediately before that capture). A surface committed after the read changes neither the document nor its compiler environment, so the epoch and environment fences above never replace the publication; with no editor signal to follow, its `complete=false` receipt would stay uncertified indefinitely. Every provider-state commit for a source therefore reports to `DocumentRegistry::settle_provider_surface` once the committed state is capturable: owned carriers in `CarrierTransactionCoordinator::admit_owned_fenced` (after the document guard is released), and the server's plain commits (`commit_provider_sync_state`), the coordinator's unresolved open-carrier commit, the open-document self-file shadow commit and the background drain's settled pass. Settlement increments the URI's settlement count in `DiagnosticsState`. When the current epoch's observation is behind that count and the epoch has no complete receipt, settlement re-arms the publication through `replace_publication`, the same epoch-fenced `DiagnosticsRefresh` handoff the generation rule uses. This works whether the incomplete receipt has already landed or the publication is still in flight; the in-flight case supersedes the publication and cancels its send. A publication that has not captured yet reads the commit itself. Complete receipts, superseded epochs and closed or reopened documents are never re-armed. Settlement records nothing for a URI without an epoch, and close releases the count and the observation. Each commit re-arms at most once, because the replacement observes the new count; a replacement that is still incomplete for another reason waits for the next commit instead of polling. The replacement is a diagnostics-only coordinator pull (`requires_sync: false`), so a provider-neutral session still writes nothing to the provider. Guards: `incomplete_receipt_settles_when_its_provider_surface_commits_afterwards`, `surface_commit_before_the_incomplete_receipt_lands_is_not_lost`, `surface_settlement_rearms_only_the_current_uncertified_capture_once`.

   **Cross-file importer re-arm** (`arm_open_importer_republish`): after a tick processes a settled REAL edit (`requires_sync`), it arms a debounced diagnostics-only republish for every OPEN importer in the edited file's transitive reverse closure (`WorkspaceRead::affected_canonicals` — the R22 read-only consumer; never cache invalidation). A child edit moves neither the parent's document version nor the parent's diagnostics epoch, so the arm ADVANCES that epoch (`VerterHost::bump_diagnostics_generation`) and drops the importer's cached document-half entry. The advance is the fence, not the drop: the drop cannot stop a parent computation already in flight from landing its pre-arm write after it, and with version and epoch both unmoved every later read warm-hits that write. Every computation stamps the epoch it sampled at entry into its write and every read re-validates against the live value, so a computation that began before the arm can never satisfy a read after it. That requires the advance to be OBSERVABLE for every open importer — including one with no `ProfileState` row (never compiled, or the row dropped by the `set_workspace` / `close` authority-reset cascade) and one flagged evicted (a close/reopen pair leaves the flag set, because a byte-identical reopen takes the `upsert` quintuple-unchanged fast path): the epoch is reported independently of that flag, `evict` advances it, `bump_diagnostics_generation` materialises the row for any canonical the host knows, and the LSP stores the epoch as `Option<u64>` so "none recorded" can never collide with a real stamp. This is what makes a parent re-report/clear `verter/unknown-prop` and provider type errors when a child's prop surface changes. Fan-out bounds: once per settled quiet window (rides the tick, never `did_change`), open-editor count only, pending-map coalescing, `requires_sync: false` on the armed signal (no provider sync, warm IDE refresh; the tick appends to `settled_edits` only for a signal carrying `requires_sync`, so armed publishes never re-arm further — no cascade).
   tsserver diagnostics come from the three synchronous pull commands, issued as one ordered background transaction under one editor-idle admission; the pull succeeds only when the semantic, syntactic and suggestion responses ALL succeed, so a failed category fails the whole pull (an error, never a partial or empty success) while interactive preemption restarts the idempotent transaction. Its pushed `semanticDiag` / `syntaxDiag` / `suggestionDiag` event bodies carry a file but no ScriptInfo version in supported TypeScript protocol versions, so those events are progress/health signals only and never enter the result cache. No earlier pull is ever reused as a fallback after a transport or category failure: unchanged local source bytes do not prove that imported dependencies are unchanged, so a failed pull yields no completion receipt and the next scheduled publication pulls again. The LSP's exact authored document-version plus immutable source-identity fence remains the final publication authority, including same-version edits and close/reopen ABA.
3. **Lifecycle health, not feature deadlines** (`verter_type_runtime/src/tsgo/ipc.rs` AND `verter_type_runtime/src/tsserver/ipc.rs`): production feature requests have no wall-clock latency timeout. Dropping a client-cancelled future removes its pending registration and sends engine cancellation. A separate watchdog observes pending work plus complete engine-output silence; sustained silence signals `crash_notify` so the provider hub recovers the engine without returning a fabricated empty result. Engine EOF atomically closes the pending registry, drains in-flight requests, and rejects requests racing after death. Explicit timed helpers remain test/diagnostic-only; initialization, shutdown, writer-stall, and lifecycle bounds are not feature latency budgets.

**Client-process containment**: `verter-lsp` installs process-tree containment before any provider spawn, then binds the standard LSP `InitializeParams.processId` as the authoritative editor-neutral client witness. `--client-pid=<pid>` is only an optional early bootstrap witness and is atomically superseded by the protocol value; malformed or out-of-range PIDs fail closed, and OS parent inference is never used. Windows assigns the LSP to a `KILL_ON_JOB_CLOSE` Job Object before semantic children exist and monitors a stable process handle. Linux monitors a `pidfd`; macOS registers `EVFILT_PROC`/`NOTE_EXIT` with `kqueue`, avoiding PID-reuse races. Every owned tsserver/tsgo tree is armed and registered immediately after spawn. On client death the monitor kills all registered Unix engine process groups before terminating the LSP; Windows process exit closes the outer Job Object and kills the complete subtree. Linux engine children also retain `PR_SET_PDEATHSIG` with the post-arm parent check. Normal shutdown still uses provider `shutdown` plus tree-aware `Drop`; stdio EOF remains the fallback when an LSP client sends no `processId`.

**Interactive-repair singleflight** (`sync_orchestration.rs`): `ensure_current_file_synced` holds a per-document `tokio::Mutex` around the foreground hover/completion/definition repair, with a freshness token re-checked under the lock. A stale open self-file projection (`.svelte.ts`/`.svelte.js` included) is repaired immediately through the same unresolved-shadow primitive instead of waiting for the 300ms coordinator tick. A hover storm coalesces into ONE repair per document per generation (not N concurrent repairs stampeding the provider); `force_reopen_current_file_in_type_provider` takes the same lock. Repair lanes are objects bound to an open-document generation: close removes only its exact generation and retires its exact lane, while the final lease drop removes that lane by pointer identity (event-driven, never polling). Every repair revalidates `(URI, canonical ID, open generation)` after locking, so work paused before lease acquisition cannot recreate a lane after close or retire a reopened document in a canonical-key ABA race; a repair that acquired its lease before the close can hold the very lane object a reopen revives in place, so the stale-path retire is gated on the lane still carrying the repair's own generation (the lane generation is reassigned only under the lane mutex, making the check exact). **Crash/recovery hardening**: establishment, recovery and replay have ONE owner, `ProviderHub` (see Provider Lifecycle Owner below). A failed respawn is retried inside the same restart budget; a failed on-demand establishment (the `LazyManagedTypeProvider` fallback) is retried after a 250ms cooldown (not latched for the session). Every replay treats an editor update as an open overlay, including load-then-update before activation; a background load never downgrades an open file and never replaces (or reaches the engine over) its unsaved overlay. Replay order is workspace folders, path configurations, files in their monotonic first-live-open sequence (updates retain it, close removes it, reopen takes a new one) on each file's recorded lane, then carrier registrations — so a recovered or lazily established engine holds exactly what an engine that executed the same ordered inputs live holds. Carrier-change notifications and open-file resync are not desired state: a fresh engine reads carriers as they are. A tsserver cold-miss `reloadProjects` recovery is singleflighted + rate-limited to one per 2s (a full all-projects rebuild's duration) so concurrent cold queries can't storm rebuilds.

**Completion D1 snapshot invariant** (`lifecycle.rs`, `nav_features.rs`, `features/cursor_context.rs`): `did_change` has two ordered lanes: a short completion-visible commit fence covering only registry/host upsert, plus provider-publication turns enqueued in commit order and awaited only AFTER the commit fence is released. `did_open` / `did_close` registry membership mutations (including virtual open and early close) take that same short fence, but no provider or lifecycle await may occur while it is held. Thus slow provider I/O preserves publication order without blocking later same-document or unrelated registry commits, and membership ABA cannot race a final native calculation. Completion holds the commit fence only long enough to capture one immutable parent `(source, line index, analysis, blocks, canonical ID)` snapshot, then releases it before provider awaits. After any provider await, completion validates both LSP version and immutable source identity (close/reopen may reuse a version); identity advance triggers bounded recomputation. The final native attempt keeps the commit fence through its synchronous cache-only native calculation, so sustained churn returns one coherent current result without panic or stale items. Cold imported carriers belong to the background scanner and TypeScript provider; interactive completion never `ensure_loaded`s them. Root-template ownership is framework-explicit: Vue markup is owned only by an explicit `<template>` block (script-only Vue never borrows Svelte root rules), while Svelte owns carrier-root markup, treats every paired root element/component (including `<template>`) as ordinary markup, and recognizes only `<script>` / `<style>` as SFC blocks. Vue root scaffold snippets never leak at Svelte root whitespace; fail closed until a Svelte-native root producer exists. Optional Svelte public-prop enrichment is built asynchronously in the isolated semantic host and published as an immutable cache snapshot; completion only reads it, preserving authored public keys (aliases, string keys, rest-covered members, named interfaces, and whole-object `$props()`) without parsing source on the request path. The source-authoritative Svelte cursor lexer searches bounded structural tag candidates and tracks nested braces, strings, comments, and regex literals, so `<` inside JavaScript never replaces the owning tag anchor. Component prop label/snippet syntax is owned by the parent carrier language, never inferred from the raw import suffix: extensionless and barrel-resolved Svelte children still use authored keys and `prop={$1}`. Vue attribute syntax is never a fallback for unresolved or zero-public-prop Svelte components; fail closed until a Svelte-native producer owns that surface. Virtual editor projections do not participate in carrier repair generations or lanes, preventing encoded/raw virtual URI identities from splitting lifecycle cleanup.

Provider diagnostics are published only when their generated range maps back to authored source; diagnostics wholly inside synthetic carrier scaffolding remain dropped. If multiple provider reporting sites map to the same current-file identity (range, severity, code, source, and message), the merge publishes one diagnostic and unions tags, related information, code descriptions, and data. Severity is part of identity, so an error and a hint never collapse. Carrier codegen must map the authored reporting token rather than re-anchoring synthetic diagnostics in the merge layer.

### Provider Lifecycle Owner (`verter_type_runtime::provider_hub`)

`ProviderHub<P>` is the ONE lifecycle owner of a provider instance (the owned tsgo engine, each project-bound tsserver, the managed fallback chain). Adapters implement `ProviderEstablisher` — spawn + handshake ONE engine and wire the crash signal the hub hands them — and nothing else: they never decide readiness, restart, replay, or accept a retired engine's result.

- **Establish** (`ProviderHub::establish`): singleflight per instance, runs on its own task (a caller that gives up neither cancels it nor starts a second one), bounded by `HubPolicy::establish_timeout` for the spawn and separately for the replay. A failed attempt arms the `HubPolicy::on_demand` retry cooldown. Under `on_demand` the first query establishes; under `explicit` the caller does (startup tsgo, router demands) and queries without a serving engine fail closed. A lazily-ATTACHED external transport (the shared editor attach, `HubPolicy::lazy_attach`) establishes through the re-arm door `ProviderHub::establish_rearming(probe)`: a demand at an UNCHANGED generation discriminant (reconnect nonce / workspace generation — re-probed after a success and retained as the establishment's own) fails closed with no attempt, and any advance re-arms through the same singleflight.
- **Recover** (`ProviderHub::recover`, driven by the per-epoch crash monitor): retire the crashed epoch, quarantine the in-flight killers, respawn within `max_restarts` with bounded backoff, replay, install. A signal naming a retired epoch is inert; a deliberate shutdown advances the teardown generation so the torn-down child's EOF is never a crash, and a shutdown that lands during the restart backoff abandons the respawn before any process is spawned or failure reported. A hub that exhausted its restart budget reports its terminal state ("stays down for this session"), never an eternal "restarting"; only a settlement the serving epoch accepted self-heals a fingerprint's crash strikes. Under `HubPolicy::lazy_attach` a death instead RETIRES the epoch fail-closed (the establisher wires attach liveness into the crash signal): no respawn loop, no exhaustion — re-establishment belongs to the re-arm door alone.
- **Direct-write compensation**: if the live basis changes after a generated-unit write lands, close the written path before refusing settlement and drop its applied receipt on confirmed removal. If close fails, enter the existing exact-epoch recovery lifecycle before returning; an initial shared-overlay injection has no committed marker for a later sweep to withdraw. Successful compensation keeps the healthy incarnation serving. Lazy attachments retire and retain their discriminant re-arm gate; explicit instances use their existing restart policy, while on-demand instances retire for establishment on the next demand.
- **Epochs and receipts**: every install mints a strictly newer `verter_identity::ProviderEpoch` — including the shared editor attach's incarnation (the attach is served by its OWN `ProviderHub<TsgoSharedProvider>`; the former `LazyTransport` cell and its private epoch mint are gone). A query answered by an engine retired before its result settled returns an error, never a result of the replacement; a mutation's `AppliedReceipt` names the epoch that accepted it (`None` = held for replay).
  Direct overlay withdrawals retain the serving read guard from epoch validation through applied-receipt removal. Their detached task owns physical close and settlement even if the issuer cancels; a retired close returns stale and cannot remove a replacement incarnation's receipt for the same path. The fence covers only synchronous settlement, never transport I/O.
- **Start announcements** (`ProviderNotifier::provider_started(pid, EngineStart)`): every engine install is announced to the notifier with its kind -- `Initial` (first serve / re-activation) or `Recovery` (crash replacement). The WIRE policy is per route: the tsgo/tsserver routes announce both (`LspNotifier::new`), while the shared route's managed fallback announces recoveries only (`LspNotifier::recovery_only`) -- that route attests "managed TSGO remains cold until an observed attach failure", the editor-neutral contract asserts it over `$/verter/typeProviderStarted`, and the composite still legitimately activates the fallback for carriers whose generated units are not admitted to their owning project.
- **Actor**: one single-writer actor per hub records desired state then forwards; it stays receptive to retirement/shutdown while a forward or replay is wedged and queues everything else in order. Hubs share nothing, so a held or failed instance never blocks an independent one.
- **Deadlines**: the submitter's ambient request deadline is captured once (`deadline::current`) and re-opened around the forward on the actor task (`with_deadline_at`); the submitter's wait for the settlement is bounded by the same instant.

### Heartbeat Watchdog

Confirmed provider failure interrupts an in-flight provider-hub mutation before teardown. The actor retains that mutation's desired state and buffers later mutations in order, so crash recovery cannot queue behind the provider operation it needs to stop. This is lifecycle cancellation, not a feature latency timeout; healthy slow requests remain pending.

The server sends `$/verter/heartbeat` every 5s from `initialized()` to a client that subscribed (`initializationOptions.subscriptions.heartbeat`); `$/verter/carrierStoreChanged` is likewise sent only under `subscriptions.carrierStoreChanged`. `subscriptions.carrierStoreFill` is the DEMAND half of the carrier-store contract: a client that runs a consumer over the durable carrier store (the VS Code extension wiring its own TypeScript service over the store) subscribes it once at initialize, and the init's scan-arming gate fulfils it exactly where a carrier publish coordinator exists (the editor-owned plugin route, managed tsserver and managed TSGO alike) by arming the same idempotent workspace inventory scan a request's demand uses; a tier with no publisher treats it as inert, and no warm-up request is involved. Unsubscribed clients get no task and no message (`demand_plan::LspDemandPlan` is the one negotiation of client demand). The VS Code extension subscribes to all three and monitors heartbeats -- if none arrive for 30s, it auto-restarts the server. Last-resort safety net for runtime starvation.

### Async Workspace Scanning

During `initialized()`, the LSP spawns a `WorkspaceScanner` background task instead of scanning synchronously. The scanner walks the filesystem, compiles registered framework carriers (`.vue`, `.svelte`, and future registry entries), and publishes them through the engine-specific route in priority order:

1. **Tier 0**: Files opened in the editor (signaled by `did_open`)
2. **Tier 1**: Project source files covered by `tsconfig.json` -- siblings of open files first, then expanding outward
3. **Tier 2**: Remaining carrier files not covered by any tsconfig

The scanner receives priority signals from `did_open` to dynamically re-order its queue. Each carrier unit waits for interactive-handler idleness (with a fairness cap under continuous traffic). TSGO wire sync is additionally throttled; tsserver performs one store-refresh notification after the carrier batch and never receives generated-file protocol opens. This keeps `initialized()` independent of the full scan.

**Configured-project discovery**: `verter_workspace::config::discover_tsconfigs` discovers `tsconfig.json`, `tsconfig.*.json`, AND the JavaScript project config `jsconfig.json` (the configured-project authority for JS-only trees that tsserver/tsgo honor natively). A `jsconfig.json` next to a same-directory `tsconfig.json` is suppressed (TypeScript precedence). `has_configured_ts_project_anywhere` and `is_project_config` treat it identically, and `is_config_file` rebuilds the registry on jsconfig edits. Without the jsconfig arm, carriers under a jsconfig-only directory resolve `NoProject` and the tsgo carrier admission gate fails every feature closed (the js-lax D7 defect family).

**Key module**: `crates/verter_lsp/src/workspace_scanner.rs` -- `WorkspaceScannerHandle`, `spawn_workspace_scanner()`, priority sorting, throttled sync loop.

## Ownership Lifecycle & Bootstrap Sync

The VFS publishes workspace snapshots atomically via `PublishedRoot`. Each snapshot carries an `ownership_ready: bool` flag:

- **Bootstrap** (`ownership_ready: false`): `Engine::new()` eagerly publishes an empty snapshot so basic relative resolution works immediately. Ownership queries return no results. Provider path transforms (`provider_id_for_source`, `provider_ide_id_for_source`) are pure -- they work without ownership.
- **Ready** (`ownership_ready: true`): After `background_init` builds the full project graph, a real snapshot is published. Ownership queries are now authoritative.

**Provider sync state uses typed ownership** (`ProviderOwnerBinding`):

- `Provisional` -- file synced before ownership is known (bootstrap).
- `Owned(String)` -- file bound to a real project (tsconfig path or root).

**Readiness-gated sync rules**:

- `ensure_current_file_synced()`: During bootstrap, provisional sync allowed. With a ready snapshot, only files with a project owner are synced -- unowned files are queued in `pending_snapshot_provider_sync` for later drain.
- `sync_imported_vue_api_lightweight()`: Same rule -- provisional sync only during bootstrap.
- `SyncCoordinator::sync_file()`: Always queues files with no owner for retry. Uses `ownership_ready` for log level (warn vs info).

**Key files**:

| File | Purpose |
| --- | --- |
| `crates/verter_workspace/src/published_state.rs` | `PublishedRoot`, `ownership_ready` |
| `crates/verter_lsp/src/provider_sync.rs` | `ProviderOwnerBinding`, `ProviderSyncState` |
| `crates/verter_lsp/src/server/sync_orchestration.rs` | `PublishedResolverSnapshot`, `ensure_current_file_synced` |

### Carrier Owner Selection (tsgo-faithful, single-winner)

The project-bound external-TS contract has three layers: `ExternalTsProjectResolver` resolves ownership to a `ProjectBinding`, `CarrierRegistry` supplies carrier artifacts, and `EngineBackend::ensure_project` mints the `BoundProject` witness required for production results. `TsgoEngineBackend` lives in `verter_session::external_ts` and is shared by editor and batch engine sessions; live operations belong to the engine session that owns the transport. Host-free consumers read `PublishedEnvDims` from one `PublishedRoot` so ownership and both project-keyed identity tables agree. A missing table row refuses binding. `projection_input_basis` composes the config path, the workspace's virtual-config identity (config chain plus checking paths), and mapper settings through canonical encoding; carrier text revisions remain admission's separate authority.

Builds check every claiming project through `WorkspaceProjectResolver::resolve_in_project(project, source_uri)`, rather than selecting one default owner. This entry preserves bootstrap `NotReady` and the unconditional carrier-path conflict pass, then requires that configured project's own `ConfiguredMembership::contains`; it reuses `binding_for` and reads environment dimensions by project id. Member-based host closures keep their existing behavior through `ProjectEnvDimsSource::env_dims_for_project`'s default method.

Batch checking retains one `api_check::EngineSession` per configured project,
serving the authored config through `augment_tsconfig_bytes_with` and the
adapter's checking paths. Raw diagnostics retain UTF-8 byte offsets and pass
through projection attribution. `ProjectionPublicationAdmission::admit` fences
carrier diagnostics by certification, generation and recorded revisions;
`admit_project` fences config and ordinary-source diagnostics by the same
certification, generation and serving-lease authority without inventing carrier
revisions. Restart requires a rebind, close releases the certification, and a
stale membership lease cannot reopen publication.

Project-level validation uses `resolve_configured_project`, including when a
configured project has no members. It reuses `binding_for` with explicit
`ProjectEnvDimsSource::env_dims_without_member` dimensions from `PublishedEnvDims`;
member-only readers and missing publication rows refuse binding. Carrier reads
still use `resolve_in_project` and its disk-layout conflict check.
Checking config augmentation consumes `config::load_project_membership` through
`VirtualConfigOverrides::effective_membership`: injected companions merge with
inherited files and retain the effective include, including the implicit default.
Projection attribution supplies positive authored provenance through
`TransformLookup::is_authored`: a retained workspace file without a generated
overlay keeps its own path and authored anchor, even at a companion-shaped path.
The batch driver loads the graph before resolving the engine through
`checker::resolve_tsgo_engine`, retaining the observed version with its path.
Only the first non-solution project triggers resolution; a solution-only project
opens no program and needs no engine. Engine and graph failures use rendered
messages, including TS5082 for an unreadable root config.

A project's member carriers come from its membership, but its program also serves
every carrier it reaches by import (vue-tsc gives each reached `.vue` a virtual
file under the importing project's options). After the session opens or advances,
`ProgramInputs::check` reads the engine's `host_reads`: a recorded path that is a
carrier's checking module (`ContentMapperProjectionAdapter::carrier_of_checking_module`)
and is not a real file is an import the engine could not resolve. That carrier, if
it exists, is not a member and passes `resolve_in_project`'s disk-layout conflict
check (a conflict warns as a member's does), is projected for the project and served
as a non-root overlay in `ProjectCheck::imported_carriers`; the program advances
with the new overlay (reported as created) until no new carrier is reached. Imported
carriers are not roots, not part of the virtual-config identity or the projection
input basis, never published as declarations and not counted in `carriers_checked`;
their mapper diagnostics, revisions and engine diagnostics are reported like a
member's (`ProjectCheck::checked_carriers`), as tsc reports a non-root source. The
engine's read set lasts for its session, so a session whose previous check served an
imported carrier cannot tell an import it still has from one since removed: such a
program is opened anew on its next check instead of advanced (the `advance` gate in
`ProgramInputs::check`), and the carriers it serves, with their mapper and engine
diagnostics, are exactly those a fresh run reaches. A program that served no imported
carrier still advances in place, even when the engine looked for a member's checking
module at another dialect's path (a `lang="tsx"` or plain JS member is probed at
`C.vue.ts` first) or for a carrier that does not exist. An advanced session still
holds lookups made for imports since removed, so when discovery in an advanced session
would serve or warn about any carrier, that session is closed and one is opened on the
current state before discovery runs again: a carrier created after its import was
removed is never served, and one created while its import stands is. A watch session counts the imported
carriers, and the carrier of every checking module the engine looked for, among the
project's program reads, so an edit to an imported carrier, or the creation of one an
import names, rechecks the importing project.

The engine's own `-b` build serves no carrier, so this discovery never reaches an
emitting, carrier-less project that `EngineBuild::partition` hands to it, and the
partition has no import data to route it elsewhere. After the build,
`engine_build::refuse_carrier_imports` reads the module specifier at each TS2307 the
engine attributes to a built project (the string literal at the diagnostic's
position, never the message text), resolves it under that project's configuration
with the workspace resolver (`GraphLoad::ownership` +
`resolve_import_from_project_outcome`, the binding declaration output uses), and when
it names an existing carrier replaces that project's check with a refusal naming the
carrier, as a project that references a carrier project is refused: a failure exit,
never a false TS2307 and never clean. A TS2307 that resolves to no carrier keeps the
engine's diagnostic.

The batch graph retains each project's published `ConfiguredMembership` (materialized files and include/exclude specs) and config dependencies. `verter_workspace::config::parse_tsconfig_json_with_dependencies` returns `TsConfigDependencies`: realpath identities captured during the existing extends-aware config and package-manifest reads, plus resolved reference targets, and a separate set of normalized lexical paths for missing reference probes. Capture adds no traversal or reads, and ordinary loader calls leave it disabled. `ProjectWatchProjectionBinding::new(&ProjectGraph)` consumes only that metadata and the latest recorded carrier read sets: config edits reload the graph; creation of a missing reference target reloads the graph and rechecks its referencing project and transitive referrers; carrier and external-source edits reproject readers; membership/root edits and transitive referrers recheck programs. Watch ingress normalizes transport path spellings through the shared path owner without filesystem probes. New files outside the config root are matched through `ConfiguredMembership::contains`; newly matching carriers enter the projection work list and request a graph refresh for the new checking path. The binding's `watched_paths` is the one filter for `--watch` file events: configs and their dependencies, missing-reference probes and anything below them, carriers, materialized members, recorded external reads, and any path a project's membership claims (so files created later count). A path under an excluded directory such as `node_modules` or an excluded output directory is not reported unless a read set names it; there is no path-substring rule. A removed, renamed or moved-in directory reports the named files below it, and a directory arriving where a project's member walk descends (`StaticMembershipSpec::descends_into`, the predicate the snapshot materializer prunes with) reports that project's config, so the graph reload walks its files (an excluded include root is never walked); a plain timestamp change of a directory reports nothing. `FileSystemChangeSource` (`notify`) registers the binding's directories (include walk roots as subtrees, the parents of named files, a missing directory through its nearest existing ancestor, observed the way the directory is needed, so a named file's missing parent never puts a subtree watch on a home directory or the filesystem root) and every ancestor of them up to the filesystem root without its subtree, as a best-effort sentinel that reports the ancestor's removal, rename or replacement, re-registers after a structural change at or above a registered or needed directory (the platform drops the watch of a removed or renamed directory, even when one of the same name replaces it), reports canonical paths stamped with their delivery instant, reports every named path and probe when the platform drops events, and closes with a `WatchError` (also returned by `watch`) when the platform refuses an existing directory. Declaration output stages beside its destination through `NativeFs`, replaces the complete directory on commit with rollback on rename failure, and discards staged files on explicit discard or drop.

`sfc_driver::WatchSession` keeps one live program per project between rechecks: the engine session (`api_check::EngineSession`) and the open mapper project, whose projection cache serves unchanged carriers. `Recheck.changed` carries the changed paths that made something stale. A recheck applies them to the retained `FilesystemWorkspace` as `FileChanged`, re-projects only the listed carriers, restarts admission and rebinds each checked project, and advances its program with `EngineSession::update`: the new overlay is published, then one `updateSnapshot` notifies the changed overlay files, created/deleted checking paths and changed non-carrier sources with `ensurePrograms`, and the superseded snapshot is released. A program is reopened only when its `projection_input_basis` moved (config chain, checking paths or mapper settings) or its previous session failed; a failed project is checked again on every recheck. A config edit, a new carrier or a deleted carrier reloads the graph with the next load ordinal and checks every project of the new graph through the same rule, so only projects whose basis moved start a new engine process. Outcomes are assembled from the per-project checks exactly as a fresh run assembles them. Sources a program reads outside its root and membership come from the engine itself: `TsgoClient::host_reads` lists every callback path the client answered `useOS` (imported files, failed-lookup probes, listed directories) since that client connected. tsgo keeps what it read for its session and re-reads only notified paths, so the set is per engine session, not per check: after each check the watch session gives the binding the current session's set (`record_program_reads`), a change to any of it rechecks the project and its referrers and is notified to the engine, and the set starts over when a new session opens. A removed import keeps triggering while the session still holds its text, so restoring it sees the current file. The binding's `watched_paths` reports program reads as named files (their directory without its subtree), because engine reads include ancestor-directory probes up to the drive root.

In build mode the watch session takes the same engine route as a fresh run (`SfcTypeScriptDriverAdapter::engine_route`): the projects the engine builds on its own are built before any program opens and are never live programs, and the build runs again (unforced; its build info makes an unchanged project a no-op) when one of them is stale or failed or the graph reloaded, after which every live program is told every path it read from disk changed, since a build may rewrite output wherever a built project emits. `sfc_driver::run_watch` drives it: it loads the graph, gives the change source the graph's paths before the first check (so a change while it runs is reported), prints the first outcome and `Found N error(s). Watching for file changes.`, then hands the source the full set after every run through `ChangeSource::rewatcher` (the source blocks in `next` on a reader thread). The reader hands each change to the loop and then, under a lock the loop takes before every run, restarts the admission generation (`ProjectionPublicationAdmission::restart`) of the projects the last run's binding says it makes stale, so a check in flight for one of them is refused when it admits, including its whole engine answer through `admit_project`; such a refusal keeps the live program. A batch (250 ms quiet window on the injected clock) that makes nothing stale is skipped; otherwise `File change detected. Starting incremental compilation...` is printed and the batch rechecked. A run during which changes arrived prints nothing, and the next batch's run prints the outcome under the same change line. Diagnostics never end the loop; an engine that cannot be resolved, or a source that fails, ends it with exit 2. A file outside every project's membership that the engine first reads during a check is watched only after that check, so an edit to it in between raises no event.

A carrier claimed by MULTIPLE configured projects is NEVER a terminal state. `WorkspaceSnapshot::default_configured_owner_for_file` (`crates/verter_workspace/src/workspace_snapshot.rs`) models tsgo `ProjectCollection.GetDefaultProject` + `findDefaultConfiguredProject` (`microsoft/typescript-go` `internal/project/projectcollection.go`):

1. **Claimants** = configured projects that directly include the file (ordered `projects` Vec, never a set). Zero ⇒ `None` (⇒ `NoProject`); exactly one ⇒ that owner; ≥2 ⇒ the walk.
2. **BFS entry** = the nearest ancestor solution — the nearest configured project whose tsconfig BASENAME is the LITERAL `tsconfig.json`/`jsconfig.json` (`computeConfigFileName`), NOT the nearest project root. `tsconfig.app.json` is never an entry; a solution `files:[]` at the same directory is.
3. **BFS** its `references` in DECLARED array order (ordered visited set); the FIRST project that directly includes the carrier wins (stops the search). A `files:[]` solution never wins directly — it fans out to its references.
4. **Climb** to the next ancestor solution (nearest literal config above) unless `compilerOptions.disableSolutionSearching` (default false).
5. **Fallback** = the lexicographically-least `tsconfig_path` among the claimants (tsgo `firstConfiguredProject`) — a name-least ordering DISTINCT from the reference BFS order, drawn from configured claimants only, never an inferred/fallback project.

The winner flows through the SAME `binding_for` → `BoundProject` witness as the unique-owner arm. Only ordered structures decide (no `HashSet` iteration); reference cycles resolve via the visited set. The `external_ts::resolver` REWRITES only its `Ambiguous(ids)` arm to call this selection (the carrier-path-conflict pass stays first and unconditional). This is provider-neutral — the ONE decision tsserver, managed-tsgo, and shared-tsgo all consume.

**Bounded divergence:** `ConfiguredMembership` is include/`files` only and has NO `IsSourceFromProjectReference` data, so every carrier hit is treated as DIRECT (`multipleDirectInclusions` effectively always true). The solution-graph pruning in `configured_owner_resolution_for_file` (leaf-over-referencing-ancestor) is preserved on the `Unique` arm and not unified with the BFS.

**Remaining terminal no-serve states:** ONLY `NoProject` (no configured project's include/`files` covers the extension) and the disk-layout carrier-path conflicts (`carrier_never_shadows_real_user_file` / `same_stem_svelte_component_rune_fails_closed`). `NotReady` is the transient bootstrap retry. Terminal `NoProject` / carrier-path conflicts emit a `verter(project)` warning on `did_open` AND `did_change`.

### One Verter-Owned Diagnostic Set

`server_utils::verter_owned_diagnostics` is the ONE producer of the Verter half of a document's diagnostics, and every publisher calls it: the debounced coordinator (`sync_coordinator::compute_verter_diagnostics` — the `did_open`/`did_change` path), BOTH background-initialization sweeps (`background_init.rs` — post-scan and step 7a), and the pull `textDocument/diagnostic` path (`server::compute_full_diagnostics`). Each publisher REPLACES the client's whole list for the document, so a publisher assembling a narrower set silently erases whatever the others surfaced — last writer wins, with no error anywhere. The version-cached document half (`compute_verter_diagnostics_for_with_views`) is PRIVATE to `server_utils` so a future publisher cannot reach it without the state-derived categories; tests go through the `#[cfg(test)] document_diagnostics_for_test` wrapper.

The document half is cached per `(version, diagnostics generation)`; the categories below derive from workspace/ownership/provider state that moves independently of the document version, so they are recomputed on every publish and never enter that cache.

| Code | Source | Meaning |
| --- | --- | --- |
| `verter(project)` | `project_ownership_diagnostics_for` (`external_ts/carrier_sync.rs`) | terminal `NoProject` / carrier-path conflict |
| `svelte-package-missing` | `svelte_assets::svelte_package_diagnostic` | no `svelte` install governs this document |
| `svelte-package-unusable` | same | a `svelte` install EXISTS but fails validation (wrong name, unsupported major, missing/broken `.` or `./elements` type exports); message names the install and the validator's reason |
| `carrier-provider-unavailable` | `ProjectSync::carrier_preparation_failure` | the carrier's provider surface could not be prepared at all; `carrier_provider_surface` fails closed with `None` and this explains why every provider-backed feature on the file is dark |

**One Svelte owner resolution — WITHIN RUST.** `svelte_assets::resolve_svelte_owner` is the only "is this a usable `svelte` package" answer in the Rust tree, and `SvelteOwnerAnchor` — private, exactly two constructors — is the only way to say where to look. `SvelteOwnerAnchor::document` (the document's own directory, Node's nearest-first rule) anchors BOTH the carrier specialization and the diagnostic, so for any one document the install the Rust carrier acted on and the install the user is told about are the same install. `SvelteOwnerAnchor::project` anchors ONLY the project-global `paths` rows, which TypeScript cannot express per-directory; it makes no per-document claim and never reaches the user. An unusable install is fail-closed like a missing one (`Ok(None)` from carrier preparation, no `svelte` rows) — never an `Err`, which would abort the whole carrier preparation and take every `.svelte` file's provider surface down silently.

**KNOWN GAP — the tsserver plugin is a second Svelte authority.** The guarantee above stops at the Rust boundary. On the editor-tsserver route the carrier reaches tsserver through the publish store (`sync_coordinator.rs`), and `@verter/typescript-plugin` resolves the Svelte JSX shim's own `svelte` / `svelte/*` imports itself, from a `ownerResolutionAnchor` built at the CONFIGURED-PROJECT ROOT (`packages/typescript-plugin/src/index.ts:896`, used at `:1276`ff; present in the loaded `dist/index.js`). That is a project-root anchor, not a document anchor, and Rust does not drive it.

Observable consequence: for a document with a HEALTHY NESTED install under a BROKEN ROOT install, Rust's document anchor resolves the healthy nested one and publishes NO diagnostic, while the plugin binds the broken root — so editor-tsserver serves broken `svelte` types with no Verter explanation. The reverse layout (broken nested, healthy root) disagrees the other way: Rust reports `svelte-package-unusable` while the plugin resolves the healthy root. The Rust tests cover `prepare_managed_tsgo_svelte_carrier` only and structurally cannot observe either case.

Tracked as follow-on work: Rust publishes owner-bound carrier bytes for ALL provider topologies, carrier preparation's `Ok(None)` becomes a closed `NotSvelte`/`Ready`/`Disabled` outcome, and every plugin-side Svelte resolver is deleted.

`ProjectSync` records a carrier-preparation failure under the carrier SOURCE, not the companion path: a first-open failure never commits a provider path, so a companion-keyed record would be unreachable exactly when it matters. It clears on a later successful preparation, on delivery, on a delivered-ledger hit, and on close.

**Rename fail-closed until ownership is authoritative:** hover / definition / completion / references / diagnostics may serve from a single resolved owner, but a provider rename covers only that one project. A symbol that escapes the owner (exported + imported by a sibling configured project) would rename partially; escape detection needs the cross-project fan-out (future block). `handle_rename` / `handle_prepare_rename` therefore FAIL CLOSED (a clear `verter:` error, no `WorkspaceEdit`) through the shared `rename_request_admission` gate (`server/rename_plan.rs`) over the tri-state `carrier_multi_claimancy` snapshot decision (`server/provider_state.rs`). A missing root or a non-authoritative bootstrap root returns `NotReady` without inferring uniqueness from absent claimants. Before classifying initial ownership, both rename handlers await the active initialization producer through its watch channel. `initialize` arms that obligation when it admits workspace roots, before `initialized` can await client operations; authoritative root publication wakes waiters, and producer completion, failure or cancellation releases them to the same fail-closed admission check. A fixture with no initialization producer still refuses immediately. The watch version is observed before reading the root, so a publication between the read and the await cannot be lost. A rebuild leaves the previous ready root published and rename may continue against it while the provider still uses that same generation. Immediately before background init assigns the rebuilt provider authority, `OwnershipGenerationFence` advances the authority-assignment marker; admission then returns `NotReady` until the rebuilt root is republished, while an already-admitted request revalidates its reusable `OwnershipGenerationWitness` after provider work and refuses if the marker/root pair moved. A matching pair establishes only that assignment of that generation's configured-owner authority was observed and that generation's root was republished. It does NOT establish that `resync_open_files` completed successfully or that every open provider file was rebound to that authority: a coalesced follower can return before the sweep finishes, and resync errors are discarded. The fence therefore narrows rebuild windows but does not close the remaining per-file rebinding window; an overlap still returns the terminal multi-project refusal, while a non-overlap merely passes this admission check. No other per-file feature consumes the rename-only classification, but the witness primitive is feature-neutral and reusable by other provider-await proofs.

**Never-ready limitation:** rename admission can observe only whether an authoritative root and the authority-assignment marker name the same generation. `spawn_background_init` records no running/failed terminal state: a background error is logged (and a config-discovery panic also sends a warning), while an init with no roots can return without ever publishing readiness. The gate therefore cannot distinguish "still initializing" from "failed or never started", and the client performs no automatic rename retry. Its refusal states only that authority is unavailable and advises retry after initialization, then reload/log inspection if authority remains unavailable; it does not claim initialization is definitely still progressing.

### One Rename-Plan Owner (prepare + rename)

`server/rename_plan.rs` is the single owner of rename ADMISSION and rename CLASSIFICATION, and BOTH `handle_prepare_rename` (`server/rename_prepare.rs`) and `handle_rename` (`server/nav_features_navigation.rs`) consume it — so the prepare handshake cannot advertise a rename the rename handler would refuse.

- **Admission** (`rename_request_admission` ⇒ `Serve` / `Decline` / `Refuse`): an editor-owned carrier rename and a GENERATED virtual buffer answer nothing (the editor keeps its own behaviour); every carrier under a missing/non-authoritative root or a root/authority-assignment-marker generation mismatch refuses with the authority-unavailable error, while an authoritative multi-claimant carrier refuses with the terminal user-visible error above. Identical for both handlers. A carrier passes this gate only when a ready root says it is not multi-claimant and the assignment marker names the same generation; both handlers revalidate that witness after provider work before returning an offer or edit. This is an assignment/publication witness, not proof that `resync_open_files` completed or that the provider rebound every open file.
- **Classification** (`RenameTargetResolution::resolve`): ONE `classify_rename_target` call over ONE PROVEN-COHERENT document revision, projected into the authored anchor, the same-file completeness proof, the native edit, and the native-CSS exemption — projections of one value, so a mid-flight edit cannot pull them apart. A rename classifies its cursor against three ingredients — `doc.source`, `doc.line_index`, and the analysis — and two independent guards make them describe ONE revision. **The document-commit fence**: `DocumentRegistry::did_change` drops the canonical's validated semantic snapshot and upserts the HOST first, and only after re-compiling the IDE surface writes the new source + line index into `DocumentState`; in between, `get_analysis` has no snapshot to validate and is served by the host, already at the NEW version while `doc.source` still describes the OLD one. Every registry commit (`did_open`, `did_change`, `did_close`) holds `did_change_mutex` across BOTH steps, so taking it here makes the capture atomic with respect to a commit — the same fence the completion path takes for the same triple, released before either caller's provider await. **Fail closed on drift**: the fence orders this capture against registry commits but cannot speak for a host mutation that never took it, so the analysis is used only once the host's source for the canonical is proven byte-identical to the `doc.source` the offsets were measured against — validated AFTER the read, so a host that moved while the analysis was being served is caught too. Any mismatch, or a canonical the host no longer holds, yields `RenameTargetClass::Unavailable`: NO anchor for prepare to advertise and NO range for rename to emit, because version-B spans converted through version-A's line index describe neither revision.
- **Classified public component props refuse before provider rename** (`RenameTargetClass::PublicComponentProp`): a prop cursor is positional, never inferred from provider non-emptiness. Vue macro/runtime prop fields, Options-API prop keys, and component-usage prop-name spans come from the existing shallow analysis; the usage check intentionally does NOT require child resolution, so an unresolved prop-shaped cursor cannot fall through `NotChildProp`. Svelte typed `$props()` members and legacy `export let` names use the existing public-API projector source map, whose mapped runs are byte-verified prop-name anchors only. Prepare projects this class to `Decline`; direct rename returns the clear incomplete-cross-file-proof `RequestFailed` error immediately after the shared resolution, before current-file provider synchronization and before `get_rename_locations`. No `WorkspaceEdit` is constructed. The reason is workspace completeness, not a discovered-parent count: every current reverse edge, open-document set, configured project, and provider graph is a positive cache and cannot prove that no unseen parent exists. The late `gate_cross_file_child_prop_rename` also unconditionally drops any `Confirmed` result as defense in depth.
- **Untyped Svelte `$props()` destructuring is exact-span fail-closed**: the Svelte script-fact producer carries every `$props()` call's exact `public_keys`, `local_bindings`, and `has_rest` inventory into `rename_plan.rs`. A cursor inside an exact public-key span always refuses; a local-only binding refuses only for an open/rest call, so a closed aliased local binding remains renameable. Classification never derives a construct hull from `call_span`, source order, spelling equality, or a widened miss fallback. The same exact public-key spans also guard the EMITTED native transaction: if the native same-name occurrence scan proposes any edit intersecting a public key — for example an unrelated import with the same spelling — the WHOLE rename refuses before a `WorkspaceEdit` is built, so it cannot silently change the component API. `resolve_svelte_script_facts == None` is not itself a refusal because the producer also returns `None` for an ordinary Svelte file whose capture inventory is empty (including a file with no `$props()`); those files retain the ordinary typed rename path.
- **Same-file completeness proof** (`SameFileProof`, `RenameTargetResolution::same_file_proof`): what the EMITTED transaction must prove about the REQUESTED file — a projection of the one resolution, and deliberately DISTINCT from the edit set `native_workspace_edit` emits. `Requires { ranges, enumerates_whole_file }` carries TWO separable facts: the ranges the transaction must overwrite, and whether those ranges are the file's COMPLETE authored occurrence set. Only the second licenses delegating a dropped current-companion location to this gate (see the emitted-transaction gates below); a required-but-incomplete set proves the ranges it names and vouches for nothing else. Native/CSS ⇒ requires every same-file occurrence Verter's own typed analysis proved (by construction the set Verter itself emits), and claims the whole file exactly when the classifier's `SameFileEnumeration` witness grants it. A PROVIDER-ONLY instance member ⇒ requires the AUTHORED TOKEN under the cursor and claims NOTHING more: Verter owns no occurrence of its own there (claiming one would rewrite a same-named script declaration, a DIFFERENT symbol) and emits nothing, but a transaction that does not overwrite the requested token renamed something the caller did not ask for — so the anchor is required, and it is the same exact range prepare requires a provider location to map back onto before offering anything. That class with no convertible anchor ⇒ `Unprovable`, which refuses. `Unavailable` ⇒ requires NOTHING and claims nothing: it must not suppress a provider-owned result at a position Verter cannot classify at all, and it must not vouch for one either.
- **The completeness witness** (`SameFileEnumeration`, `features/rename.rs`): whether a claim is the file's WHOLE authored occurrence set. Two conjuncts, each a POSITIVE fact. SCRIPT is always enumerated — every `<script>` block's content is searched exhaustively for the identifier, so no script spelling can be missing. MARKUP is enumerated only when the owner GRANTS it (`RenameTarget::grant_markup_occurrence_enumeration`); the classifier leaves that conjunct ungranted, so the DEFAULT is fail-closed and a caller that never resolves the carrier capability holds a strict-subset claim. A `<style>` `v-bind()` expression naming the identifier is a TERMINAL `Partial` (`style_vbind_roots` names those roots exactly) that no grant can clear. What is deliberately NOT the witness: the mere EXISTENCE of a template snapshot (a Svelte carrier HAS one with `binding_occurrences` / `unresolved_bindings` permanently empty, so `is_some()` would vouch for markup that was never modelled) and a lexical scan of the source (false NEGATIVES on exactly the framework spellings that matter — `$count` and `:my-prop` are different words from `count` and `myProp`, so a scan would report every spelling accounted for while the authored occurrence sits unclaimed).
- **The markup capability** (`markup_occurrence_inventory`, `server/rename_plan.rs`): the one place the grant is decided, resolved from the file's carrier row so the classifier never learns which framework it is looking at. A SVELTE carrier models no markup occurrence, so its claim can never be the whole file and its rename REFUSES a dropped current-companion leg rather than shipping a script-only partial that leaves an authored `$count` bound to the old name — restoring the "fails closed, never wrong" property of the empty-markup-inventory gap instead of voiding it. A non-carrier file claims nothing (its provider buffer is its own, and rename is deferred for a self-file projection, so no companion drop can arise). DURABLE HOME: a capability column on the framework adapter descriptor; until it exists the polarity here follows the carrier-routing architecture guard (reference carrier is the default, a deviating carrier is named), so a NEW carrier that does not model markup occurrences must declare itself.
- **Prepare projection** (`RenamePlan`): `Offer(range)` where Verter's native or CSS analysis is the authority; `ProbeProvider { anchor }` where the TypeScript provider is the SOLE authority, in which case prepare ASKS the provider and offers the anchor only if a returned location maps back exactly onto the authored token (provider absent, self-file rune projection, unmappable cursor, incomplete carrier frontier, error, empty answer, superseded surface, or geometry that misses the anchor all offer nothing); `Decline` for a public component prop and otherwise unavailable positions. Because the server advertises `prepareProvider: true`, a `null` prepare means the editor never sends `textDocument/rename`. Public props deliberately decline without asking because no provider available today is a completeness authority; ordinary provider-only positions still probe.
- **Per-request, never transferable**: a resolution is never cached across requests. `handle_rename` re-resolves, re-queries, and re-validates its own captured surface; a yes-prepare licenses none of its gates.
- **Emitted-transaction gates**: three fail-closed proofs over the `WorkspaceEdit` the editor receives, each asserting exact ranges and never provider counts. (1) **Unguarded drops** — `merge_rename_locations` returns a `RenameMergeOutcome`: the transaction PLUS every provider location it could not map to a source edit, each as a `DroppedRenameLocation` carrying its own path and a typed `RenameDropReason`. `unguarded_rename_drops` (`server/nav_features_navigation_rename_gate.rs`) refuses the WHOLE rename — no partial, not the same-file half, not the verter-only remainder — when any drop names a file this transaction does not edit: a FOREIGN carrier companion, a carrier PUBLIC-API surface, or a real `.ts`/`.js`. The provider computed those offsets from that file's own content, so the occurrence is real and shipping the remainder leaves that file bound to a name which no longer exists. A drop on the CURRENT request's own companion is delegated to gate (3) — but ONLY when gate (3)'s proof claims the WHOLE file (`SameFileProof::enumerates_whole_file`). The delegation's justification is that an unmapped offset in the generated projection is what SYNTHETIC generated code looks like there: the IDE surface deliberately re-spells authored bindings in unmapped constructs (the setup-return shim emits `doubled: doubled as unknown as typeof doubled`), a real provider reports every one of them on every rename, the mapper cannot tell "synthetic" from "authored but mis-mapped", and refusing on any such drop would refuse essentially every real rename. That justification holds only where gate (3) is a strictly better oracle — where it re-requires every authored occurrence in the file, so an authored occurrence behind the drop resurfaces as a missing REQUIRED range. With a strict-SUBSET proof the delegation covers nothing and the drop is UNGUARDED: a provider-only instance member (whose proof is the cursor token alone, so the file's other spelling of the same member is behind neither gate), an `Unavailable` position (which requires nothing), and a carrier whose markup occurrences are modelled nowhere (every Svelte carrier) each refuse the whole rename instead. Path identity alone never decides it. The signal is per-location provenance rather than an edit count because the merge's `(uri, range.start)` dedup legitimately collapses two locations onto one edit, so a count could not tell a complete transaction from a partial one. (2) **Cross-file child-prop defense** (`gate_cross_file_child_prop_rename`) — every `Confirmed` result is dropped unconditionally. A declaration plus the initiating parent are positive occurrences, not proof that sibling parents do not exist. The early public-prop class normally makes this defense unreachable. (3) **Same-file** (`same_file_rename_is_complete`) — every range the proof above claims must be overwritten with the new name, the file matched by canonical path rather than URI spelling.

The positional instance-member rule (`offset_is_instance_member_access`, `features/rename.rs`) has exactly ONE definition: `classify_rename_target` reads it for rename, and `features/references` consumes that same predicate for the references half of the identical symbol-identity question.

### Editor-Liveness Provider-Sync Invariant (CRITICAL)

Open-document provider-sync state is an editor-liveness invariant. An OPEN `.vue` document must keep a usable IDE TSX (`{src}.vue.tsx` / `.jsx`) live in the type provider so hover / completion / diagnostics keep working — regardless of ownership. Every `.vue` IDE/API provider sync, in every context (snapshot drain, aliased-import resync, barrel Vue-dependency pass, foreground `ensure_current_file_synced`, debounced `SyncCoordinator`, background API twin, workspace scanner), obeys the same discipline:

- **Ownership None / ambiguous never removes an open `.vue`'s state nor closes its IDE TSX.** A ready snapshot that resolves no owner for an OPEN document converts the committed state to `Unresolved` (preserving the owner-independent IDE TSX) and keeps the file QUEUED for a future owner — it does NOT clear state or close the TSX. Only a genuinely non-open import is removed + closed.
- **Owner transitions sync-new → commit → close-stale, per kind (never close-before-sync).** On an owner change the new paths are opened/updated FIRST; only after a kind's replacement sync succeeds is its genuinely-stale path closed (`genuinely_stale_after_sync` gates on synced-kind AND non-active). A kind whose replacement sync FAILS reverts to its previous live path (`revert_unsynced_kinds`) and that path stays open — a failed reconciliation leaves the prior path alive. On total failure nothing is committed or closed.
- **Owner mismatch / loss forces reconciliation, not only `is_unresolved()`.** A previously-`Owned` open `.vue` whose owner changed or disappeared must be reconciled even when its IDE is already synced (`committed_binding_matches_current` / `current_owner_binding_for_source`); a fully-loaded import is only short-circuited when its committed binding still matches the live resolution. The owned→unowned conversion drops the owner-derived `.vue.ts` API path AND closes it (`dropped_api_path_on_unowned_conversion`) — that path is invalid once unowned — while never closing the IDE TSX.
- **Partial sync stays queued for retry.** A drain pass that syncs one kind but fails another returns `SyncOutcome::Partial`; the drain dequeues only on `FullyReconciled`, so a failed kind is retried rather than permanently suppressed.
- **`active_ide_path_for_uri` is state-backed only.** Interactive routing reads the committed `ProviderSyncState`, never re-derives a path from ownership at request time.

**Document delivery ownership.** `DocumentSyncLanes` owns one lane per canonical
and open generation. Interactive repair and close wait for that lane; coordinator,
scanner, and drain writers try it once and requeue on contention without consuming
retry budget. Nested locks follow document lane → lifecycle mutex → provider-path
lock → provider actor. A writer already holding the document lane calls the shared
transaction body directly; it must release the lane before entering another lane-owning
writer. Edits can advance the source while a provider call is pending, so each writer
also pins the document snapshot and refuses stale recording/admission.

Generation establishment uses the lifecycle lane too. A delivery probe made
after registration but before `did_open` mints its generation yields; it cannot
create a second lane. A closed-start compile is current only while the carrier
stays unregistered (`DocumentRegistry::compile_pin_is_current`), including the
final check under the provider-path lock. Completion recovery republishes through
`publish_open_carrier_to_external_ts`, which waits on the same generation-bound
lane and revalidates it before publishing.

The coordinator maps API-leg contention to `SyncFileOutcome::LaneBusy`, just as
IDE-leg contention does, so its serial loop preserves the retry budget. Imported
carrier sync waits for the lane again between legs; the unresolved API helper
also queues refused work for a later snapshot drain. Open and request repair
check IDE freshness before rearming or republishing; tsserver checks store
publication, recorded surfaces and membership rather than companion-buffer bytes.

The provider-free `verter_lsp` library nextest lane runs the regression proofs:

- `document_sync_lane::tests::a_writer_probing_mid_open_yields_instead_of_minting_a_second_lane`
  pins lane identity across the registration window.
- `server::server_tests::a_scanner_started_closed_is_refused_when_the_document_opens_after_its_lane_probe`
  checks the delivery fence after a successful open.
- `server::server_tests::the_open_carrier_republish_waits_for_the_document_lane`
  drives the production completion recovery path and proves it reaches the
  fenced wrapper. The oracle is which of two test-owned fence points the arm
  parks at — the wrapper's pre-lease point (only the lane-taking entry has one)
  or the shared publish's post-compile seam (a lane-bypassing arm lands here
  without ever taking the lane) — so lane exclusion is an observed ordering
  event, not a deadline, and a slow-but-correct arm still passes.
- `server::server_tests::an_api_leg_yielding_to_an_interactive_request_is_a_lane_yield_not_a_retry`
  checks the coordinator's API contention disposition.
- `server::server_tests::did_open_rearms_the_interactive_repair_only_when_the_ide_leg_is_owed`
  and `server::server_tests::a_tsserver_revision_already_published_is_not_published_again`
  check freshness, with engine-loss and edit controls.
- `server::server_tests::an_unresolved_api_leg_waits_its_turn_behind_the_lane_holder`
  checks that imported unresolved API work survives contention.

IDE delivery completes and commits before API delivery starts. API transactions
capture source revision, open generation, projection, owner and workspace publication,
release the document lane for background provider I/O, then try to reacquire it and
revalidate the captured basis. API-only admission patches the current state under the
coordinator's entry lock, preserving IDE/declaration work committed during that I/O.
API surface recording uses the pinned document's source inside the same identity
closure; it must never fetch a second live source to pair with older delivered bytes.

Each successful write returns its own typed delivery receipt. IDE recording and
readiness consume that receipt's exact projected bytes and mapper; reading the path's
latest delivery ledger cannot attest an earlier operation. Already-current legs skip
provider writes independently, using committed owner/path, the provider's exact applied
bytes, and recorded source/map identity. A current IDE leg therefore does not suppress
an owed API leg, and a provider restart makes its missing bytes owed again.

Tsserver membership-only delivery retains its own prepared coordinate model for
fenced recording. Preparation never becomes an engine application receipt; the
gateway's membership authorization remains the commit authority. Superseded
unresolved IDE work applies and records nothing, requeues, and releases the lane
before a separate transaction compiles the new revision.

An IDE companion whose compile pin moved must stop the entire companion publish
before the membership store is written. An open compile without a pin or any
companion whose source is unavailable also refuses the pass; a fallback version
cannot authorize unrecorded bytes. Returning to previously published bytes
can otherwise make interactive repair trust an unchanged surface while the
plugin serves an intermediate revision. The refused pass stays queued; every
refusal that stops a publication (a moved pin, an open carrier compiled without
a pin) logs its discard at INFO so normal CI logs retain that ordering evidence.

**Guards**: `sync_file_retains_stale_paths_when_owner_change_sync_fails` (`sync_coordinator_tests.rs`) + `scanner_sync_retains_stale_paths_when_owner_change_sync_fails` (`workspace_scanner.rs`) — the close-AFTER-successful-sync ordering proofs: on an owner change whose replacement sync FAILS, the prior path is NOT closed. The per-kind close-after-sync helpers (`revert_unsynced_kinds`, `genuinely_stale_after_sync`, `dropped_api_path_on_unowned_conversion`, `committed_binding_matches_current`) and their integration paths are pinned by the discriminating drain / aliased-resync / barrel / foreground regression tests in `provider_sync.rs` + `server_tests.rs`.

## Multi-Root Workspace & Per-Project Configuration

In monorepo / multi-root VS Code workspaces, different packages have different `tsconfig.json` paths aliases, `.verterrc.json` lint rules, and `vite.config` resolve aliases. The LSP stores all workspace folders (`workspace_roots: Mutex<Vec<String>>`) and builds a `ProjectRegistry` grouping per-project config.

**Key types** (`crates/verter_lsp/src/config.rs`):

- `ProjectConfig` -- per-project: root path, `ResolvedLintConfig`, `Linter` instance, optional `vite_config_path` and `vite_config_deps`
- `ProjectRegistry` -- sorted by root length (longest prefix first), provides `find_project()`, `find_project_root()`, `linter_for()`
- `RegistryBuildResult` -- returned from `from_workspace_roots()`, contains `registry` + `trust_required` list

**Import resolution** (single VFS authority): All LSP import resolution goes through `WorkspaceAccess::resolve_import()` via the VFS `FilesystemWorkspace`. The workspace is created in `initialize()` with an empty project graph (enabling relative/node_modules resolution immediately), then `background_init` populates the full project graph via `set_project_graph()` for alias resolution. The host's internal `project_resolver` (set via `set_internal_resolver()`) is used only for compilation -- never for LSP resolution. `preferred_specifier()` provides reverse-alias lookup for auto-imports.

**Tsconfig/vite config discovery** delegates to `verter_workspace::config` -- all tsconfig parsing, membership, references, and `raw_paths_json` live in VFS. Fallback projects (no tsconfig) get Vite aliases via two-tier analysis in `vite_config.rs`:

1. **Static analysis** (OXC): Parses `vite.config.{ts,js,mjs,cjs,mts,cts}` without executing code. Handles object/array alias forms, `defineConfig()`, template literals, `path.resolve()`, `new URL()`, `fileURLToPath()`. Returns `Complex` for configs using env vars, dynamic imports, or non-allowlisted packages.
2. **Trusted execution** (opt-in): For complex configs, spawns Node.js with `loadConfigFromFile` if the file is in `verter.viteConfig.trustedFiles`. Includes env sanitization, 10s timeout, last-known-good caching.

The server sends `$/verter/viteConfigTrustRequired` notifications for complex configs not yet trusted, and the extension shows a trust prompt. Config file changes (detected via file watcher) trigger a full registry rebuild.

**Type provider integration**: TSGO receives `workspace/didChangeWorkspaceFolders` notifications. tsserver uses per-file `projectRootPath` from the project registry. The provider hub stores workspace folders for replay into every establishment.

**Per-file project-binding authority**: a provider that stamps a per-file project binding takes it from `TypeProvider::set_project_ownership(Arc<dyn ConfiguredOwnerAuthority>)` (`verter_type_runtime::traits`), installed by `background_init` from the published snapshot before any folder sync or file re-open. The authority answers a three-state `ProjectOwnership`: `Owned(ConfiguredOwner { root, config_path })` or the terminal `NoProject`, with the TRANSIENT bootstrap state expressed by the absence of an authority (`Option<Arc<dyn ConfiguredOwnerAuthority>>` on the provider) — three distinct states, never two, because "no authority yet" licenses a last-resort binding and "no configured project claims this file" forbids one. Both halves of `ConfiguredOwner` are load-bearing and neither derives the other: the root is where the project's `node_modules` live, the config is the project's identity and options. One directory routinely holds several configured projects (`tsconfig.app.json` + `tsconfig.node.json`), and a project may be configured by `jsconfig.json` or any `tsconfig.*.json`, so a consumer handed only the root must guess which config applies. The single implementation, `verter_lsp::configured_owner::SnapshotOwnerAuthority`, delegates to `WorkspaceSnapshot::default_configured_owner_for_file` (reverse-mapping a generated companion to its carrier source through `classify_carrier_companion` first) and answers `NoProject` when that names no owner — it never substitutes a nearest-ancestor configured project, whose `include`/`files` by construction do not cover the file. Workspace FOLDERS are never the answer either: one folder can hold many configured projects, and a folder-derived root makes a nested package's own `node_modules/typescript` look absent. `ExtensionTypeProvider::project_binding_for` maps the three states onto `FileProjectBinding::{Configured, Bootstrap, Unowned}`: `Configured` stamps root + config; `Bootstrap` (pre-snapshot only) stamps `longest_project_root` over folders and declares NO config rather than guess one (the consumer then discovers a config itself — `tsconfig.json` then `jsconfig.json`, parsed against THAT config's own directory, failing closed if it exists but cannot be read); `Unowned` fails closed with a typed provider error and declares nothing.

**Rebinding after the authority lands**: `background_init` installs the authority and then calls `resync_open_files`, which providers that stamp a per-file binding MUST implement — `ExtensionTypeProvider` closes and re-declares every live file against the current authority (dropping a file that is now `Unowned`). Nothing else can repair a bootstrap binding: an ordinary `update_file` on an open file sends `changedFiles`, which carries no root and no config, so no number of edits can move a file between projects.

**Lock ordering** (prevents deadlocks): `workspace_roots` (async) -> `project_registry` (sync read) -> release -> `fallback_linter` (sync read). Never acquire `fallback_linter` while holding `project_registry`.

## Async File Scheduler (`verter_scheduler`)

Per-file async staging with priority queuing. Files progress independently through **Source -> Analysis -> Artifact** stages. Cross-file blocking (macro type deps, external `src`) is declarative -- the scheduler manages wakeups.

**Key types** (`crates/verter_scheduler/src/`):

- `FileNode` (`node.rs`) -- per-file: ArcSwap snapshots, AtomicU64 generation, pending requests
- `Scheduler` (`scheduler.rs`) -- DashMap of FileNodes, JobIndex, SubmissionInbox, driver thread
- `CompletionHandle<T>` (`job.rs`) -- request-scoped, resolves to Ready/Failed/Superseded/Shutdown
- `StageExecutor` (`executor.rs`) -- trait for plugging host parse/analysis/compile logic
- `Priority` (`stage.rs`) -- 4 tiers: Critical > Interactive > Background > Maintenance
- `EdgeManager` (`edges.rs`) -- ReverseIndex + BlockerRegistry (both DashMap-sharded)
- `OverlayMap` (`overlay.rs`) -- concurrent editor buffer storage (DashMap)
- `SourceLoader` (`source_loader.rs`) -- MemorySourceLoader (tests/WASM) + DiskSourceLoader (native)
- `IoPool` (`pool.rs`) -- bounded I/O thread pool, separate from rayon CPU pool

### Snapshot Model

All stage outputs are immutable `Arc`-wrapped. Replacement is atomic via ArcSwap. Generation fencing ensures coherence: `source.gen == analysis.gen == artifact.gen == node.gen`. Stale snapshots (gen mismatch) return `None` from `current_*()` methods.

### Host Integration

Feature-gated (`scheduler`): `VerterHost` holds an `Arc<Scheduler>`. During `upsert()`, the host submits to the scheduler, awaits the `CompletionHandle`, reads back the result, populates the compile cache. The `HostStageExecutor` calls real `parse_vue_snapshot`/`parse_non_sfc_snapshot` for the Source stage. Host-specific data is stored in snapshots via the `SnapshotData` trait (opaque `Arc<dyn Any>`), avoiding circular dependencies between scheduler and host.

### Batch Compile & Concurrency Model (current state)

`VerterHost::upsert_many_for_compile` is also the public source-registration
boundary for bulk consumers that need only admission status. It returns one
`UpsertStatus { canonical_id, result }` per input in input order, on native and
WASM. Inputs must have unique canonical identities; duplicates fail before any
registration. `verter_session::canonicalize_id` exposes the existing host
normalizer for caller-side identity preparation, borrowing unchanged spellings.
It uses the same `StatusOnly` projection and atomic scheduler
transaction as compile batches. Scalar `upsert` continues to return its full
changeset. Typed compile-request batches and the command-line checker's project
open use this status projection too.

Changed-file ingestion first selects relevant inputs from configured membership
and the existing per-program discovery records. An unrelated input does no
project-library work. New members, configuration identities and library-registry
changes retain eager discovery. Existing members refresh their inclusion edges
without reconstructing libraries unless their cached parser inventory names
library references. The current snapshot, registry and source-transition fences
still gate discovery reuse and publication. Root discovery precedes pending
declaration draining so a bulk open publishes its declaration and script
contributors together. The counter regressions in `program_order_tests.rs`
cover library reconstruction and the single completed bulk publication.

`compile_many(inputs, CompileBatchOptions)` is the host-backed parallel SFC batch compile. Concurrency is **construction-time**, not per-call:

- **Worker count fixed at host construction** via `HostConfig::host_cpu_threads`. The host owns a `verter_scheduler::HostCpuPool` coordinator (shared by every host batch API); never resized per call. `CompileBatchOptions` carries only `priority` + `default_mode` — there is **NO** `threads` / `thread_count` / `num_threads` field (locked by `compile_batch_options_has_no_thread_field` static guard). A per-call concurrency cap (`CpuConcurrencySemaphore`) is a Block-7 design concept, not on the tree.
- **Scheduler stage pools are configured independently at native host construction.** NAPI `HostConfig.schedulerCpuThreads` and `schedulerIoThreads` feed `SchedulerConfig::{cpu_threads,io_threads}` for both `VerterHost` and `ComponentMetaHost`; absent or zero values retain the scheduler defaults. They never resize or alias the host-owned outer coordinator pool above.
- **Source upserts route through the one upsert engine.** `compile_many`'s source-updating stage calls the status-only `upsert_many_for_compile` projection of that engine, landing ONE `Scheduler::submit_batch_atomic` + ONE `wait_batch` for the whole batch (atomic admission — no per-file upsert fan-out) while skipping the full `HostUpdateResult` payload that compile admission never reads. Public/single-file `upsert` retains the full result projection. Successful changed canonicals then publish through ONE workspace overlay batch and ONE parsed-edge batch: the overlay batch shares one session-root publication/content generation, and the edge batch shares one captured resolution world + edge-store lock. Relative edge results are request-locally reused only for the exact `(joined stem, resolver scope, phase, kind)` tuple. Resolver scope is the selected context for ordinary sources but the full importer identity for package-backed `node_modules` sources, whose package-boundary guard is importer-dependent. This is not a persistent cache, and a refused batch falls back to the ordinary per-owner recorder. `compile_many` has no lint stage: Stage B admits sources and Stage C compiles; lint runs only through the explicit lint APIs.
- Session compile outputs share a per-file least-recently-used profile limit. `HostConfig::max_profiles_per_file` defaults to eight and accepts an effective minimum of one. Serving an output refreshes its recency. A warmth probe leaves the order intact. Cached runtime refusals and historical scheduler fallbacks share the same limit. Each fallback retains the profile's last serve time across source edits.
- **Per-input requested mode, classifier-owned actual mode.** Each input carries a `requested_mode` (`CompileBatchInput.requested_mode`, defaulting to `CompileBatchOptions.default_mode` → `Session`). The `compile_cache_mode` classifier is SOLE authority for `actual_mode`: `Session` stays `Session` under every eligibility reason (its fact rail handles them); `Content` downgrades to `Stateless` on any reason (its pure key cannot represent cross-file / session-scoped input); `Stateless` is the floor. Compile dedup keyed by `(canonical, effective requested_mode)`.
- **Svelte `cssHash` override — cache identity + fail-closed content admission.** A resolved Svelte `cssHash` override (the callback is resolved OUTSIDE the compiler; only the resolved `Option<String>` threads in) is COMPILE-OUTPUT PROFILE identity, carried on `CompileProfile.svelte_css_hash_override`. It participates automatically in BOTH cache keys — `compile_profile_hash` (the session slot u64) and `content_mode_profile_hash` (the Content pure key). Because the session slot addresses on the u64 alone, `CompileOutputNodeFactValidatedSession::lookup` ALSO re-checks the exact `Option<Arc<str>>` override on the slot against the live value (`slot.css_hash_override != live` misses), so a u64 collision can never serve a result with a different scope hash ("never wrong"). A user-supplied override is not provably content-deterministic, so `classify_compile_mode` pushes `DowngradeReason::CssHashOverridePresent` when one is present ⇒ a requested `Content` compile fail-closes to `Stateless`; `Session` caching stays safe via the profile identity + the exact slot check. The override never overloads Vue's `component_id`; a static guard bans `component_id` reads from Svelte CSS hashing.
- **Session-only compile-tier prefetch.** The cold compute installs `prefetch_compile_tier_observation_targets` (cross-file import-route cache + dependency `IndexedReady` pre-population) ONLY for `actual_mode == Session`, because the compile-tier fact tracer it feeds is installed only for `Session`. `Content` / `Stateless` compile correctness (external `src=` resolution, macro-type collection, dep sync) is produced independently by `compile_entry`.
- **Target-sensitive macro demand.** `compile_entry` requests runtime, TSC, or both from the TypeInfo producer based on `CompileTarget`. Empty output still replaces the semantic transitive-dependency axis with an empty set.
- **Typed macro degradation.** Producer entries carry `Complete`, `Partial`, `Unresolved`, or `Unsupported` outcomes. The compiler accepts only a complete projection with the expected role; missing bundles, degraded entries, or role mismatches fail closed at the authored macro/type anchor. No member is silently reconstructed from parser semantics.

### Canonical Typed Request Seam (`compile_request` / `compile_request_many`)

`VerterHost::compile_request(canonical_id, CompileRequest)` executes a
caller-supplied canonical compile request against a source the caller
already registered. It is the typed alternative to the profile-derived
routes above, and the two differ in WHO owns the demand:

- **The request IS the demand document.** No `CompileProfile` is built from
  it and none is consulted: the products the caller listed are the products
  executed, in request order. An axis the bound execution cannot honour
  refuses typed at construction or admission — never a silent default.
- **Complete-only results.** A `CompileRequestResponse` carries the canonical
  id, one diagnostics set for the whole transaction, and one
  `CompiledProduct` row per requested kind. An admitted product whose payload
  the carrier did not publish fails the WHOLE request as
  `CompileRequestFailure::ProductNotProduced`, naming the kind — never a
  partial response the caller has to inspect for holes.
- **The artifact set rides the response.** `CompileRequestResponse.artifact_set`
  holds the compile's `CompileArtifactSet::to_json()`, present exactly when
  the Vue backend published a set (`BoundCompiledProducts::artifact_set`);
  NAPI and WASM project it as `artifactSet`. A compile that needs a style
  block at an external stage (`VueHostCompileRefusal::NeedInputs`) refuses
  with `HOST_BLOCK_CONTENT_RUNTIME_UNAVAILABLE`, naming the block and stage.
- **Runtime products publish addressed nodes.** `CompiledProduct::Runtime`
  carries `CompiledVirtualNode` rows (`node`, `code`, `source_map`, `lang`,
  `meta`) in stable node order. Those five fields are the equivalence
  contract against `get_virtual_file`: `lang` is what a consumer routes on
  and `meta.scope_id` is the scoped-CSS linkage, so both are compared, not
  just the bytes.
- **`compile_request_many(inputs, CompileRequestBatchOptions)`** registers each
  canonical's source EXACTLY once for the whole batch and then executes each
  input's own request, returning one entry per input in ORIGINAL input order.
  Two inputs may name one canonical with different requests (one
  registration, two executions); two inputs naming one canonical with
  different BYTES is a conflict reported on both entries — the batch never
  picks a winner. A per-input failure isolates to that entry. Every input
  id is canonicalized at the boundary
  (`VerterHost::resolve_alias_or_canonical`) before it becomes a
  registration key, an execution key or an entry's reported id, so a
  binding that correlates its own inputs against the returned entries must
  canonicalize through that same resolver rather than compare the caller's
  raw spelling — a Windows path, an alias or a `?`-suffixed id is not the
  id the entries carry.
- **No compile cache slot.** This route consults and publishes none, so
  distinct requests for one canonical are distinct compiles.
- **Refusals name the caller's field, not a Rust spelling and not the
  official framework's own option surface.** A
  `CompileRequestError::UnsupportedOption` / `MalformedOptionValue` renders
  its option through `FrameworkOption`'s `Display`, which emits
  `{framework}:{request_field}` — the REQUEST SCHEMA's own flat, camelCase
  field path (`VueOption::request_field` / `SvelteOption::request_field`,
  resolved against `packages/native/host-compile-request.generated.ts`).
  So `vue:hoistStatic`, `svelte:accessors`,
  `svelte:customElementDescriptor.props.*.propType`. Two wrong sources are
  ruled out by `crates/verter_compiler/tests/cases/framework_option_wire_paths.rs`:
  - the variant's `Debug` spelling — the variants are `Surface_option`, so
    a case-lowered `Debug` names a field (`vue:transformOptionsHoistStatic`)
    that no schema and no caller has;
  - the committed option inventories
    (`packages/framework-conformance-harness/evidence/{vue,svelte}-options.tsv`,
    read by `VueOption::tsv_row` / `SvelteOption::tsv_row`). Those rows are
    faithful to the OFFICIAL frameworks' surfaces, which is a different
    namespace: `compatConfig.MODE` is the request's `compatConfigMode`, and
    the inventory records `compatConfig` on two surfaces where the request
    carries the two distinct fields `compatConfig` and
    `transformCompatConfig` — reading from there tells one of those two
    callers to remove a field they never wrote. `tsv_row` survives only as
    the `Display` fallback for an option the request carries no slot for,
    and no refusal may name one: a presence refusal can only name a row of
    `PRESENCE_REFUSED_VUE_SLOTS` / `PRESENCE_REFUSED_SVELTE_SLOTS` (the
    refusing loop IS that table, each option paired in place with the field
    probe that decides it), and a value refusal is constructed only through
    `CompileRequestError::malformed_option_value`, which asserts its option
    against the declared `VALUE_REFUSED_VUE_OPTIONS` /
    `VALUE_REFUSED_SVELTE_OPTIONS` set.
- **One shared per-diagnostic projection.** Every FFI diagnostic is
  projected by `verter_ffi::convert::host_diagnostic_to_ffi`, the sole
  per-diagnostic hop both bindings take, so severity spelling and UTF-16
  span mapping cannot fork between the native and browser surfaces.
  `FfiDiagnostic` carries exactly `severity`, `code`, `message`,
  `span_start` and `span_end`: a diagnostic publishes no argument list,
  so a consumer that needs a rendered value reads it out of `message`.
- **Missing inputs are typed rows on the native wire.** A
  `CompileRequestFailure::DependenciesIncomplete`'s gaps convert through
  `verter_ffi::convert::compile_dependency_gaps_to_ffi` (exhaustive, no
  wildcard) into `verter_protocol::compile_response::FfiMissingInput` rows
  (`route` / `file` / `lookup`), which the native binding publishes as the
  failure's `missingInputs` — on the thrown `Error` and on a
  `compileRequests` entry's `failure` alike. The browser binding still
  throws its failures as strings.
- **The response declarations are rendered, not written.**
  `crates/verter_napi/src/host_compile_request_ts.rs` renders
  `packages/native/host-compile-response.generated.ts` from the unions and
  objects the native binding serialises (declared through
  `js_object_union!` in `crates/verter_napi/src/compile_request_response.rs`),
  and `packages/wasm/src/compile-response.generated.ts` from the `Browser*`
  declarations in `verter_protocol::compile_response` that the browser
  binding serialises. A new product arm is one more row in that union's
  declaration list, which is its serialisation and its declaration at once;
  regenerate with `pnpm gen:host-request-ts`, and the freshness pins in
  `crates/verter_napi/tests/cases/host_compile_request_ts_freshness.rs`
  byte-compare every generated file.

`compile_request` is available on native and `wasm32`; the browser binding
calls it synchronously after decoding one typed request. `compile_request_many`
and its source-registering batch coordinator remain native-only.

### LSP Integration

LSP file ingestion goes through the one shared upsert engine: `did_open`/`did_change` call `VerterHost::upsert` (→ `upsert_many_with_priority` → one `Scheduler::submit_batch_atomic`), which owns generation tracking, request-context propagation, post-commit cache invalidation, and the canonical-uniqueness contract. No separate LSP-side `submit_request` shim — a file is never source-updated outside the engine (the sole direct `submit_request` is `host_lifecycle.rs` disk-reload with `source: None`, a read). `compile_blockers.rs` is deprecated -- the scheduler's blocker model replaces imperative hydration.

### Authority Chain (Final State)

1. **Scheduler** = sole parser, raw source + analysis authority (`HostSourceData`, `HostAnalysisData`). `HostSourceData::source_type` is the authoritative `oxc_span::SourceType` for downstream cache-key sites -- computed once at `execute_source` time from the framework-neutral parse artifact (`HostSourceData::framework_parse: Option<Arc<FrameworkParseArtifact>>`, the carrier payload every host parse slot stores; Vue's `ParsedSfc` sits behind it, reachable only via the blessed `vue_parse()` accessor). Cache-key callers read via `VerterHost::authoritative_source_type_for(canonical)` or the higher-level `imported_eval_source_type_for(...)` helper.
2. **compile_cache** (`DashMap`) = profile state authority (compile_slots, overrides, diagnostics, deps, resolved_type_hashes). `CompileCacheEntry.evicted_whole_hash: Option<Hash16>` carries the pre-evict hash; `ensure_loaded` compares it to the post-reload hash and skips `bump_store_view_epoch` on no-op reloads so thread-local caches stay warm.
3. **files** (`Shared<FxHashMap>`) = WASM-only primary store. Not used on native (scheduler) path. Gated `#[cfg(target_arch = "wasm32")]` / `#[cfg(any(target_arch = "wasm32", test))]` after the Phase 1 cleanup.

Architectural target for the project-global cache overhaul:

- scheduler remains the sole source and parse authority
- the canonical post-parse artifact above scheduler is `IndexedReady`
- `IndexedReady` owns canonical imports/exports and the owned lowered shallow symbol representation needed by later resolver work
- `AnalysisReady` should build on and enhance `IndexedReady`, not replace it with a parallel file-understanding path
- component-meta and analysis-triggered symbol expansion should populate the same host-owned resolver caches

### Host Store View (Post-Request-View Cutover)

The `CURRENT_REQUEST_VIEW` thread-local, `EffectiveView`, and `*_in_view` helpers are retired; `RequestStoreView` (`crates/verter_session/src/resolver_core/request_store_view.rs`) itself remains a live `pub(crate)` overlay `StoreView`. Resolver-path helpers take `&HostStoreView` (or use the host's live probes directly). `HostStoreView::from_host(self)` snapshots a cheap immutable view of the host's current state; its cache-validation identity is the complete `StoreViewValidationToken`, while `StoreView::compat_token` returns the narrower `StoreViewCompatToken` lane identity (epoch + session + `validity_fingerprint` = the external-supersession fold) — see "Store-View Token, Lane Identity, and Singleflight" below.

Key rules:

- Resolver-path helpers read state directly from the host and `ProjectTypeStore`. No request-private extension store — canonicals loaded mid-request via `ensure_loaded` publish to `ProjectTypeStore` / `FileArtifactStore` and become visible to all readers.
- `VerterHost::is_evalable(canonical)` is the canonical shallow-probe API; it calls `get_whole_hash(canonical).is_some()` directly.
- `ensure_loaded` publishes to the scheduler + `FileArtifactStore`; no extension-store plumbing.
- Cache-validation staleness is enforced by the `ReadSetSignature.facts` path-precise fact signature on cache entries. Warm hits revalidate every recorded fact against the live `StoreView` before returning; stale entries miss and force a cold rebuild.
- Host-scoped caches (final `ComponentMetaResultDb`, `OwnerImportSurfaceDb`, `SemanticGraphStore`) validate through dep-signatures; transient `TypeSurfaceDb` writes only happen through `publish_with_facts` which attaches dep-signatures.

Native canonical loading goes through `ensure_loaded` — the scheduler is the sole source authority. Disk-read fall-throughs were deleted on native. WASM keeps the `files` map + workspace fallback.

### Store-View Token, Lane Identity, and Singleflight

`HostStoreView` is Arc-backed by an immutable `StoreViewSnapshot`: `VerterHost::store_view_manager()` hands out ONE shared snapshot per `StoreViewValidationToken` generation by cheap `Arc` clone; `with_session_overlay` re-roots overlay/tombstone canonicals via copy-on-write so the shared base is never mutated in place. `RequestStoreView` (`resolver_core::request_store_view`) is the LIVE request-scoped read-through wrapper: it chains a `CanonicalCompletionOverlay` in front of the request-entry `HostStoreView` so mid-request additive loads (`ensure_loaded`/`ensure_indexed_ready_serve` successes the entry snapshot did not track) validate without a false miss. The `CanonicalCompletionOverlay` also carries the request-world prepared-decl bundle memo (`RequestBundleMemo`, reached through `CanonicalCompletionOverlay::bundle_memo()` and threaded explicitly into `prepared_decl_bundle_with_store_view` / consulted by `prepared_decl_bundle_with_context` via `ResolverContext::request_completion_overlay`). It is ONE memo covering the base, session-overlay and `RequestOnly` worlds, keyed `(canonical, BundleMemoWorld)` with the `StoreViewCompatToken` on the entry: `BundleMemoWorld::{Base, Overlay(content hash)}` keeps the base and session namespaces distinct (R17 keeps overlay-bearing bundles OUT of the shared `prepared_decl_bundles` cache, and the shared slot is keyed by canonical alone), while the token pins entries to ONE externally-coherent world so a stability-retry attempt under an externally-moved view misses and re-materialises. Admission is STRUCTURAL: `RequestBundleMemo::insert` itself refuses anything that is not `ReuseClass::is_request_reusable`, so a cancelled, partial, lease-missed or mutation-unstable materialisation never enters it, and a `RequestOnly` entry replays its stored refusal on EVERY hit so reuse cannot launder the taint (provenance counter `bundle_request_memo_hits`; regressions in `crates/verter_session/src/request_bundle_memo_tests.rs`).

**Reuse/validity oracle = the complete `StoreViewValidationToken`:** `store_view_epoch` + `project_generation` + `FileArtifactStore.artifact_generation` + `load_generation` + the workspace `content_generation` + `strict_self_root_generation` + `resolution_fact_generation` + folded env hashes + project identity + frozen overlay identity. `store_view_epoch` is an INPUT to the token, not the oracle by itself. Equal tokens imply equal validation outcomes for every fact kind; eligible fully strict positive verdicts may reuse that proof as described in `/type-cache-architecture`. Token-advance rules — the token advances on EVERY state change a base view snapshots by value:

- Every `FileArtifactStore` keyed insert/replace/evict/GC/per-canonical-retention sweep and every augmentation-index mutation bumps `artifact_generation`. `IndexedReady` is the single per-file artifact: route facts come from the current-content `IndexedReady` surface (no separate route-owned artifact), gated by `indexed_surface_is_current` and exact resolution facts/store-view fencing. `project_generation` identifies project configuration, environment, identity, and authority resets; route publication/restoration advances its exact resolution witnesses without changing project shape. A route-resolution mutation drives an edge-refresh materialise that reuses the content-addressed payload and rebuilds the route surface.
- A successful FIRST-TIME additive `ensure_loaded` bumps the dedicated `load_generation` (as does a positive import-route admission via `cache_positive_import_route_result`): it adds a scheduler node + `derived_raw_cache` state the build folds into `whole_hashes`/`derived_hashes` but does NOT publish into `FileArtifactStore`, so `artifact_generation` alone would not cover it. It deliberately does NOT bump `store_view_epoch` — a cold compute's own dependency loads stay EXCLUDED from the publish fence's `externally_superseded_by` check and never self-fence promotion.

A completion that adds no validation data to a current base view leaves an
empty completion overlay empty. The writer requires the unchanged full token,
the same captured whole hash and `FileFacts` allocation, and an already
matching route hash when one would be promoted. It makes the no-op decision
under the existing revision writer lock, only while all shadowing maps remain
empty. A missing or changed base input, any existing shadowing, or a session
population keeps ordinary completion publication. This preserves the base
population for strict positive validation without reclassifying a nonempty
overlay or weakening any fact check.

**Singleflight LANE identity is NARROWER than the reuse oracle.** The coalescing-lane identity is `StoreViewCompatToken`, whose `validity_fingerprint` is the `lane_fingerprint` — delegating to `external_supersession_fingerprint`, the SAME oracle the promotion fence `is_stable` applies. The fingerprint folds ONLY the external-supersession dimensions: `store_view_epoch` + `project_generation` + workspace `content_generation` (file-set mutations — watcher recovery / dependency appearance — advance it without any host-side epoch; a snapshot's edge-currency gates evaluate against it at build time, so a cached snapshot MUST miss once it moves; a cold compute's own loads never advance it, so it cannot self-fence) + folded env hashes (`env_hash_fold`) + `project_identity` + frozen overlay identity. The additive generations (`artifact_generation` / `load_generation`) are DELIBERATELY EXCLUDED from the lane identity: a cold compute advances them through its OWN work (materialising content-addressed caches gated by `store_view_epoch`, loading its dependencies, admitting its own routes), so two identical concurrent requests snapshot at slightly different points in the load sweep — folding those generations would split them across separate lanes and spawn multiple cold winners instead of one leader + N-1 dedup-joining followers. Because the lane oracle IS the promotion oracle, a follower that joins a lane shares exactly the external dimensions the leader's promotion was gated on, so the leader's dedup-joined result is validation-equivalent for it; and a request whose snapshot externally-supersedes the leader's (an epoch / project / env / identity / overlay change, even at an equal `store_view_epoch`) gets a different lane key and forks its own lane — it never receives a result computed under a different external view. The complete `StoreViewValidationToken` (including the additive generations) REMAINS the store-view reuse/validity oracle — the `StoreViewManager` rebuilds its base snapshot on any additive-generation change; lane identity and exhausted request-bound query handoff currentness use the external predicate, while ordinary reuse still requires the full token.

**Base-view build:** no-torn-return (a coherent capture or `Superseded`, never a torn publishable view) and SINGLEFLIGHTED — on a token miss exactly one caller sweeps while concurrent token-miss callers subscribe to its physical claim release and recapture the winner's `Arc<StoreViewSnapshot>` (no N-way parallel sweeps). The component-meta cold publish fence rechecks the computed-under token against the live host before promotion (mismatch → return-only, no shared-cache warm), keying off `externally_superseded_by` so the compute's OWN artifact publications do not self-fence.

**Captured resolution root (C5a).** The snapshot also stamps the workspace's immutable published resolution world (`Option<Arc<verter_workspace::CapturedResolutionWorld>>`, captured O(1) in the same `PreBuildTokenInputs` read window via `WorkspaceRead::capture_resolution_world`: the current base root plus, for a session population, that session's overlay root). It is the SOLE authority for the `ResolveImportsFactRef::Resolution` arm — `HostStoreView::validates_resolution_fact` (shared by `validates_resolve_imports_domain` and its overlay-aware `_for_content_hash` sibling; `RequestStoreView` routes resolution facts straight to the base view because the completion overlay carries no resolver observations). A view with NO captured world validates no resolution fact. It stays OUT of the token because validity is fact-precise (world IDENTITY is barred from being a cross-root warm-validity oracle) and because a cold compute publishes replacement worlds through its OWN work (a first observation of any path records an evidence baseline), which would self-fence exactly like the additive generations. Residual, owned by C4/C5b: a view captured between a content mutation and the reader-driven evidence refresh holds a root that has not yet observed the change, so it keeps validating the pre-mutation witness until the refresh advances the fact. On a SESSION view, `with_session_overlay` replaces the root with the request overlay's effective world (`ResolutionOverlaySnapshot::effective_world` over the captured one) and keeps the snapshot itself in `StoreViewRoots::resolution_overlay`, so the session context resolves through, and the view validates against, one snapshot built once per request.

**Handle-backed dimensions stay out of the token for DIFFERENT reasons:** `ResolvedImportFactsDb` is content-addressed — its key carries `content_hash`, so a new version is a new key and a fixed handle reads correctly (immutable-by-key). `RouteDb` is NOT content-addressed (its keys carry no content hash, and evict/clear/replace reuse the same key) — it stays out because every value it hands out is validated per candidate against the reading view through the candidate's own recorded `fact_dep_signature`, so an evict/replace yields a conservative fail-closed MISS, never a stale positive. The per-candidate signature comparison IS the validity rail, so the token needs no `RouteDb` generation. The route-surface FACT domain does not read `RouteDb` at all: its sole arm (`StoreView::validates_route_surface_domain`) compares the recorded `expected_hash` against the augmentation-index fingerprint snapshot captured on the view's artifact root.

### Non-Current Store-View Contract — Capability Split (CRITICAL)

The general store-view accessor `VerterHost::resolver_store_view()` returns the capability-split `StoreViewRead`, never a raw `HostStoreView`. The raw unwrap that erased the non-current proof is gone: every caller must compile-choose one of two capabilities, so no caller can validate (warm) or return (query) against a known-stale snapshot by accident.

- `StoreViewRead::current()` → `CurrentHostStoreView` — the `StoreViewManager` proved this view was not externally superseded at handoff. Request-bound queries may accept a settled view with additive lag once their retry budget is spent. The view and manager cache retain the real full token; an ordinary warm read still requires full-token equality and rebuilds on additive changes. Missing lazy publications cause conservative fact-validation false misses, as described by `FileArtifactStore`'s artifact-generation rationale.
- `StoreViewRead::into_cold_seed_view()` → `ColdSeedHostStoreView` — usable ONLY for a fenced cold builder. It exposes NO `validates*` surface, so a stale seed cannot reach a fact validator by construction. It carries the read's currentness so a derived context fails closed.

Concrete contract:

- **Warm validators require `&CurrentHostStoreView`.** The top-level warm-validation entry points with no outer publish fence (`try_get_cached_meta_payload`, `ComponentMetaResultDb::get_with_view`, the imported-root / owner-import-surface warm reads) accept ONLY a proven-current view. A `ReturnOnly` read is a cache MISS, not a validation — the caller falls to the cold path whose own `is_stable` / publish fence gates promotion.
- **typeinfo query-returners do bounded-retry-then-supersede.** `resolve_named_symbol`, `evaluate_type_expression`, `project_node_to_type_expr_json_bytes` (the session-owned bytes FFI facade that mints the `OutputProjector` capability + materializes + serializes internally), `resolve_shallow_surface`, `resolve_vue_macro_surface`, `resolve_vue_public_type`, and `resolve_type_with_audit` build a request-bound dispatch context and RETURN the resolved node with NO outer fence. They acquire a `CurrentHostStoreView` via `typeinfo::current_store_view_for_query` (bounded retry, default 3), which explicitly marks its manager read as a request-bound query because its callers bind a `RequestStoreView` with a completion overlay. Only once the handoff budget is spent may the currentness gates use the existing `externally_superseded_by` predicate to accept additive lag; the build post-check also waits for its final inner attempt and always requires a settled artifact root. Joins consume the same handoff rounds, and an exhausted waiter may accept an already-published settled view under the same predicate. If its last round was a join and the cache probe accepts nothing, it gets exactly one lag-accepting attempt: build under its own claim or join the current claimant and judge the published cache with the lag filter, then terminate. A final-round producer already counts as that attempt. Lag acceptance only widens currentness: the existing externally superseded cache exits in the exhausted phases still return `ReturnOnly(Superseded)` immediately. An exhausted join that publishes nothing also terminates, even with an empty cache and another competing claimant. Sustained external churn still surfaces `UnstableState`; a non-current evaluation must NOT warm the `scratch_cache`. The full token remains the reuse oracle, and no view is relabelled with the live token. The retry is bounded — it terminates, never spins.
- **Every branch of a cache-presence-selected lane binds a REQUEST-BOUND context.** `VerterHost::build_template_class_semantic_facts` (`host_manage/analysis_io.rs`) picks its resolver context from artifact presence: the base-publishable + `IndexedReady`-present branch builds a `HostResolverContext::from_cold_seed`, the other composes a `SessionResolverContext::from_cold_seed`. The resolver-tier builder takes `&dyn RequestBoundResolverContext` — the sealed marker implemented for those two contexts and NEVER for `VerterHost` — so a bare-host binding is a COMPILE error, not a cache-presence-dependent runtime abort. The rail matters because `classify_binding` demands `prepared_value_decl` for every template `:class` script binding, and only a request-bound context can serve a prepared declaration. Regression: `template_class_lane_context_tests.rs` (indexed-present assertion + cold-seed control).
- **Cold contexts carry `Current` vs `ColdSeed`.** `HostResolverContext::<M>::from_current_in(&CurrentHostStoreView)` vs `HostResolverContext::<M>::from_cold_seed(&ColdSeedHostStoreView)` — and the session-bound counterpart `SessionResolverContext::<M>::from_cold_seed(&ColdSeedHostStoreView)`. These constructors carry the root-selected execution mode `M`; the unit-test `from_current` convenience chooses `Uncaptured`. The cold-seed constructor marks the request-bound `RequestStoreView` non-current iff the seed was `ReturnOnly`; its `validates*` family then fails CLOSED, so every nested warm-cache probe inside the dispatch MISSES rather than validating against the stale seed. This is the single-chokepoint enforcement — no individual nested validator knows about currentness.
- **Cold-seed currentness is INTRINSIC to its read — never a separately-sourced flag.** A cold-seed view's `is_current` comes from the SAME read that produced its raw view: `StoreViewRead::into_cold_seed_view()` derives it from the read's arm (`Current` vs `ReturnOnly`). There is no constructor that pairs a raw view with a caller-supplied bool — the retired `ColdSeedHostStoreView::from_raw_for_compute(view, separate_flag)` was exactly such a footgun, letting a view from one read be re-bound with a currentness flag from ANOTHER read (a stale second read marked current). Two valid sources of a cold-seed in a validating cold compute:
  - **A helper that does its OWN fresh read** takes the cold-seed straight from that read: `self.resolver_store_view_read().into_cold_seed_view()` (then `.with_session_overlay(..)` for the session path). The view-bound component-meta cold compute (`VerterHost::view_bound_cold_seed` → `compute_component_meta_state_with_view` / `_from_captured_with_view`) and the bare-host overlay entries (`compute_component_meta_state_with_overlay` / `_from_captured_with_overlay`) use this — currentness and view come from one read, no flag to mismatch.
  - **A helper that holds the EXECUTOR's single-read `(view, is_current)` pair** re-binds it via the SOLE pairing constructor `StoreViewRead::from_executor_snapshot(view, is_current)` (returns the intrinsic-currentness enum, consumed via `.into_cold_seed_view()`), confined to the executor boundary where the pair provably came from one read. The fallthrough cold compute (`compute_fallthrough_surface_uncached`) and the component-meta `*_with_view_arg` entries use this — the executor's `snapshot_view` destructured one `StoreViewRead` and threaded both into `compute`. The executors (`ComponentMetaRequestExecutor`, `FallthroughRequestExecutor`) track `snapshot_view_current` and thread it into `compute(.., base_is_current)`.
- **The cold-seed escape hatch (`ColdSeedHostStoreView::into_inner`) never feeds a validating context (INDIRECT-validation seam).** The raw unwrap `.into_cold_seed_view().into_inner()` DROPS the `is_current` flag. It is confined to NON-validating consumers: the request-driver `snapshot_store_view()` accessors, the overlay-priority `capture_component_meta_inputs_with_view` (builds `CapturedComponentMetaInputs` only), and `#[cfg(test)]` direct-`host` wrappers. The fallthrough resolver validates its per-element / per-child / per-root node-cache entries through the request-bound `ctx.store_view()` (currentness-gated), not a separately-rebuilt raw `HostStoreView`.
- **Fenced cold seeds remain correct.** A real fenced cold builder (`cold_seed_view_and_fence` + `ColdSeedFence`, the request-driver `compute` path) may compute from a `ReturnOnly` coherent seed to avoid blocking, but re-checks currentness before publishing: a non-current seed's result is non-cacheable and surfaces as superseded/degraded, never warmed into the shared cache. Cold builders are NOT forced to `Current` (that would needlessly block cold progress under churn).
- **The raw-view escape hatch is allowlisted.** `StoreViewRead::into_owned_view()` yields a raw `HostStoreView` ONLY for the bare-host owned-view rail (`ResolverContext::resolver_store_view`, reachable when no request-bound context was installed), the request-driver owned-view snapshot accessors (currentness gated by `snapshot_view_is_current`), and `.into_cold_seed_view().into_inner()` fenced cold seeds.

Pinned by the static guards in `crates/verter_session/tests/cases/architecture_guards.rs`: `resolver_store_view_returns_store_view_read` (return type is `StoreViewRead`), `cold_seed_store_view_exposes_no_validation_surface` (no `validates*` on `ColdSeedHostStoreView`), `warm_validation_entry_points_require_current_store_view` (warm validators keep `&CurrentHostStoreView`), `resolver_store_view_into_owned_view_is_allowlisted` (raw-view escape hatch confined to the allowlist), `cold_seed_into_inner_confined_to_non_validating_allowlist` (the `into_cold_seed_view().into_inner()` raw-unwrap that drops currentness is confined to non-validating consumers — the INDIRECT-validation seam), `cold_compute_context_constructors_carry_currentness` (cold-compute context constructors are the currentness-carrying `from_cold_seed` form rooted on `RequestStoreView::new_cold_seed`; the footgun `from_raw_for_compute` stays retired; `from_executor_snapshot` is the sole executor-boundary re-bind), and `cold_seed_currentness_is_intrinsic_to_the_read` (the `(view, flag)` re-bind `from_executor_snapshot` is confined to the executor-boundary allowlist, and a fresh `resolver_store_view_read()` may never feed it — closing the view+flag divergence the constructor-shape guards missed), plus the discriminating regressions in `crates/verter_session/src/store_view_non_current_contract_tests.rs` (`session_cold_seed_context_fails_warm_probes_closed`, `view_bound_cold_seed_currentness_comes_from_its_own_read`, `fallthrough_cold_compute_node_cache_validation_fails_closed_under_churn`).

### Key Files

| File | Purpose |
| --- | --- |
| `crates/verter_scheduler/src/node.rs` | `FileNode` -- per-file state container |
| `crates/verter_scheduler/src/scheduler.rs` | `Scheduler` -- DashMap of FileNodes, driver thread |
| `crates/verter_scheduler/src/job.rs` | `CompletionHandle<T>` -- request-scoped result handle |
| `crates/verter_scheduler/src/execution/executor.rs` | `StageExecutor` trait |
| `crates/verter_scheduler/src/stage.rs` | `Priority` enum |
| `crates/verter_scheduler/src/edges.rs` | `EdgeManager` -- reverse index + blocker registry |
| `crates/verter_session/src/lib.rs` | `VerterHost` -- holds `Arc<Scheduler>`, `compile_cache` |
| `crates/verter_session/src/host_upsert.rs` | Scheduler-driven upsert path |
| `crates/verter_lsp/src/server/mod.rs` (+ 8 siblings) | LSP message loop, request dispatch (Phase 11e split) |
| `crates/verter_lsp/src/sync_coordinator.rs` | Debounced type provider sync |
| `crates/verter_lsp/src/workspace_scanner.rs` | Async priority-based workspace file scanner |
| `crates/verter_lsp/src/provider_sync.rs` | `ProviderOwnerBinding`, `ProviderSyncState` |
| `crates/verter_lsp/src/config.rs` | `ProjectConfig`, `ProjectRegistry`, `RegistryBuildResult` |
| `crates/verter_lsp/src/tsgo/traits.rs` | `TypeProvider` trait definition |
| `crates/verter_lsp/src/tsgo/ipc.rs` | TSGO LSP client, `LspTransport`, hang detection |
| `crates/verter_type_runtime/src/provider_hub/` | `ProviderHub`: the ONE provider lifecycle owner (establish, recover, replay, serving `ProviderEpoch`, receipts, `bind_project`/`admit_request` admission and the lazy-attach re-arm door) |
| `crates/verter_lsp/src/tsgo/resilient.rs` | Owned tsgo establishment strategy (`establish_owned`) |
| `crates/verter_lsp/src/type_provider/project_sync.rs` | `ProjectSync` (batched provider file ops) |
| `crates/verter_lsp/src/tsserver/ipc.rs` | `TsserverTypeProvider`, newline-delimited JSON transport |
| `crates/verter_lsp/src/tsserver/resilient.rs` | tsserver establishment strategy (`hub`) |
| `crates/verter_workspace/src/published_state.rs` | `PublishedRoot`, `ownership_ready` |

### Template class fact lanes

Normal compile, content override, and lazy raw-template conversion must all
build `TemplateClassSemanticFacts` from the exact source `whole_hash` and the
same script snapshot used by conversion. `CompileInput` and
`VueTemplateInputs` carry that hash. Base-current computations may retain
complete facts only with their validated dependency `ReadSetSignature`;
overlay, missing/cyclic, or otherwise `ReturnOnly` computations never populate
base-only caches. Content publication is owner-only, so dependency-derived
class facts are served fresh without entering the pure-content store.

`template_converter_inputs` is linkage-only. Semantic class domains flow
through the opaque, revision-checked `TemplateClassDomainIndex`; callers must
not manufacture raw class-domain tuples or recover domains from display text.

## Injected ambient-root ingestion

Contributor publication follows the existing host upsert batch and ambient,
configured-program and library ingestion passes. Each pass flushes the same
index's dirty keys when its guard drops, under the existing fully-applied
artifact-membership fence, even while nested or overlapping passes remain open.
A completed upsert's contributions are visible to a subsequent cold query;
an unrelated open pass cannot suppress them. An inner pass may publish its
outer pass's already-inserted artifacts too. An unchanged outer close needs no
additional snapshot swap. An open pass alone does not reject warm validation:
the index checks the requested target/name in its existing dirty-key set across
type, value and namespace spaces, then uses the unchanged published fingerprint.
Dirty names reject until publication; an unclassified pending contributor still
rejects every name because its declarations are not yet known. Dirty-key clearing
and snapshot publication share the grouped-state lock, including reset, so a
validator cannot accept an old population after its dirty keys were cleared.
Artifact membership epochs still fence individual artifact mutations
independently of this batching.

Each symbol's unpublished contributors stay sorted by canonical, lexical owner
and symbol-space tag. Insertion goes after equal keys, preserving the stable
tie order of publication-time sorting. Publication copies each changed symbol
once per batch and performs no contributor sort. Declaration-file draining
selects pending entries under their existing lock before copying them; pending
scripts remain cold without being cloned on every upsert. Source loading runs
after that lock is released, and settlement still checks each entry's note.

Configured-opening linearity is checked by changed-member visitation counts
over four doubling populations that each span every directory bucket. Visits
are bounded by twice the member count and grow by at most twice the preceding
row. Exact global contributor counts and the never-upserted ambient-library
contributor remain required; scheduler wait time is not the growth oracle.

`MemorySnapshot::changes_since` captures a revision and the latest transition of
only members changed after a workspace-local cursor. Both concrete workspaces
expose it through `WorkspaceRead::snapshot_changes_since`; transaction readers
forward it. Each consumer retains its own cursor, so sharing a workspace does
not let one host consume another host's changes. Repeated edits replace the old
transition; removal tombstones retain only the canonical and latest revision,
not source bytes. Storage is proportional to distinct canonicals seen by the
snapshot, rather than the number of edits.

The global-contributor index serializes snapshot classification and owns its
cursor, reset when the host store is cleared or its workspace replaced. Upsert
classifies its own source; injected-root ingestion skips that canonical and
classifies only the remaining changed members. Ordinary TypeScript ambient and
script globals stay pending until contribution collection makes them
IndexedReady. A snapshot-only edit evicts stale host content using
`evict_loaded_content`, preserving the workspace overlay; removals retract
pending and indexed contributions only when the workspace has neither an
active overlay nor a backing file. A filesystem snapshot tombstone may merely
invalidate its disk cache on editor close. Custom
workspaces without incremental membership use the existing revision/listing
contract. Semantic lookup never enumerates all concrete-workspace members.

### Internal node roots and current ownership counts

Internal semantic reads carry a `SemanticDeliveryLease`; scratch entries,
materialized shape values, macro mirror products and delivered flow-return
results retain their node operands. Counted ownership is the sole lifetime
authority: a node is destroyed by its last owner's release, and a close never
revokes a held one. There is no canonical sweep, watermark or activity gate.

A consumer observes a delivered flow return through `FlowReturnResult::return_root()`: an owning `NodeRoot` of the return node taken from the
result's own lease (never from a raw ordinal), fed to the host's bounded `project_node_to_type_expr_json_bytes`. It reuses the delivered
value and lease, so it runs no second evaluation and keeps no separate accounting; `degradation()` still distinguishes exact from degraded, an
undelivered result yields `ForeignSemanticOperand`, and another host's graph projects nothing.

`HostRetentionSnapshot::semantic_node_ownership` reports current live nodes,
root acquisitions, retained child occurrences and permanent nodes. Statistics
expose `semanticNodeRoots`, `semanticNodeInternalEdges` and
`semanticNodePermanentNodes`. These required current counts add no observation
history. See the [ownership reference](../type-resolution/references/counted-node-ownership.md)
for the ownership contract, the close and the sidecar cleanup.

## Workspace source capture

A scheduler file stage binds source capture once from its submitted request,
falling back to the DAG waiter group's winner context. Synchronous jobs use
the same owner even when caller TLS is empty. The bound loader forwards request identity and timing to
`WorkspaceRead::read_file_captured`; ordinary reads use the uncaptured
specialization and never consult optional context state or the sink registry.
Session dependency-source reads use their existing typed capture receivers.
Both entries execute the same overlay/snapshot/disk read algorithm.
