#![allow(clippy::too_many_arguments)]
//! # verter_session â€” In-memory virtual file host for Vue SFC compilation
//!
//! Manages the lifecycle of Vue Single File Components in a stateful,
//! in-memory store. Each `.vue` file (or non-SFC dependency) is parsed,
//! hashed, cached, and compiled on demand. The host is the primary API
//! surface consumed by both the Vite bundler plugin (via `verter_napi`)
//! and the browser playground (via `verter_wasm`).
//!
//! ## Resolution
//!
//! All import resolution goes through `verter_workspace::WorkspaceAccess`. The host
//! does NOT perform any heuristic resolution (no extension guessing, no alias
//! maps, no basename matching). `resolve_via_vfs()` is the sole resolution path.
//!
//! ## Dependencies
//!
//! - **`verter_workspace`** â€” sole authority for file access and import resolution
//! - **`verter_compiler`** â€” SFC tokenizer, parser, and template/script/style codegen
//! - **`verter_semantic::analysis`** â€” static analysis (imports, bindings, macros, style analysis)
//!
//! ## Key types
//!
//! | Type | Purpose |
//! |------|---------|
//! | [`VerterHost`] | Main entry point â€” owns the file store and compile cache |
//! | [`HostConfig`] | Per-host configuration (dev mode, error policy, analysis level) |
//! | [`CompileProfile`] | Per-compilation variant (production, SSR, HMR strategy, etc.) |
//! | [`HostUpdateResult`] | Result of [`VerterHost::upsert`] â€” lists changed/removed virtual nodes |
//! | [`VirtualFileResponse`] | Result of [`VerterHost::get_virtual_file`] â€” compiled code + metadata |
//! | [`ResolvedId`] | Result of [`VerterHost::resolve`] â€” canonical + virtual IDs |
//!
//! ## Caching
//!
//! Each file stores per-profile compile slots keyed by a hash of the
//! [`CompileProfile`]. Slots are invalidated when the file's semantic hash
//! changes, and evicted LRU when the per-file profile cap is exceeded.
//! Smart dependency invalidation (tiered: Tier 1 full, Tier 2 export-level,
//! Tier 3 cross-file type resolution) minimizes unnecessary recompilation.
//!
//! ## Internal modules
//!
//! - [`cache`] â€” virtual node diffing, compile slot invalidation, LRU eviction
//! - [`compile`] â€” external source merging, main module assembly
//! - [`deps`] â€” dependency tracking, tiered smart invalidation
//! - [`hash`] â€” xxh3-based content hashing, profile hashing, semantic hashing
//! - [`id`] â€” canonical ID normalization, virtual ID rendering, import resolution
//! - [`parse`] â€” SFC tokenization â†’ [`ParseSnapshot`](types::ParseSnapshot), non-SFC hashing
//! - [`shared`] â€” feature-gated `RwLock`/`RefCell` abstraction
//! - [`upsert`] â€” change detection, result building, export signature diffing
#[cfg(any(feature = "soak-support", feature = "semantic-observe"))]
pub use crate::meta_provenance::HostWorkSnapshot;
use crate::meta_provenance::MetaProvenance;

#[macro_use]
extern crate verter_debug_assert;

pub mod app_config_proof_db;
#[cfg(test)]
mod audit_caps_truncation_tests;
#[cfg(all(test, feature = "semantic-observe"))]
mod audit_warm_cache_tests;
#[cfg(feature = "semantic-observe")]
pub mod audited_request;
#[cfg(all(test, feature = "semantic-observe"))]
mod audited_request_tests;
mod authored_evidence_producer;
pub mod binder_identity_facts;
mod block_content;
mod cache;
pub mod capture;
pub mod carrier_artifact_cohort;
#[cfg(test)]
mod carrier_fixture_tests;
pub mod carrier_publication_store;
#[cfg(test)]
mod carrier_publication_store_tests;
#[cfg(test)]
mod cold_artifact_dedup_tests;
mod compile;
mod component_meta_delivery;
mod heap_size_foreign;
#[cfg(test)]
mod request_view_reuse_tests;
#[cfg(test)]
mod request_view_verdict_tests;
pub use compile::VueMainAssemblyFailure;
pub use compile::{assemble_vue_main_module, AssembleMapFailure, AssembledVueModule, MapFragment};
pub use compile::{SfcRewriteRefusal, UncomposableCode, UncomposableFamily};
pub use component_meta_delivery::ComponentMetaDelivery;
mod root_continuation;
pub use root_continuation::{
    CompileRequestAnswer, CompileRequestRoot, ComponentMetaOutputAnswer, ComponentMetaOutputRoot,
    RootWork,
};
#[cfg(test)]
mod compile_blockers_snapshot_generation_tests;
#[cfg(test)]
mod compile_content_publish_fence_tests;
#[cfg(test)]
mod compile_session_fenced_serve_admission_tests;
#[cfg(test)]
mod compile_style_vbind_source_snapshot_tests;
#[cfg(test)]
mod compile_template_slot_admission_tests;
pub mod component_meta_audit;
#[cfg(test)]
mod component_meta_cache_discipline_tests;
#[cfg(test)]
mod fallthrough_admission_tests;
#[cfg(feature = "semantic-observe")]
pub mod host_audit_runtime;
#[cfg(test)]
mod host_freshness_evidence_tests;
#[cfg(test)]
mod host_lifecycle_cascade_tests;
#[cfg(test)]
mod lazy_decl_body_tests;
#[cfg(test)]
mod lower_locator_tests;
#[cfg(test)]
mod narrowed_scope_snapshot_generation_tests;
#[cfg(test)]
mod nextest_tier_policy_tests;
#[cfg(test)]
mod overlay_promotion_isolation_tests;
#[cfg(test)]
mod overlay_resolution_snapshot_tests;
#[cfg(test)]
mod overlay_template_conversion_isolation_tests;
#[cfg(test)]
mod prepared_decl_import_route_witness_tests;
#[cfg(test)]
mod raw_snapshot_template_source_move_tests;
#[cfg(test)]
mod request_store_view_derived_hash_tests;
#[cfg(test)]
mod scale_gate;
#[cfg(test)]
mod template_slot_generation_rail_tests;
#[cfg(test)]
mod unrootable_route_admission_tests;
// tests/cases/g_misc0/invalidation_perf.rs — InvalidationByCanonical impl on ImportedRegistryDb is exercised by the §12.A12 perf gate.
#[cfg(test)]
mod cache_runtime_tests;
pub(crate) mod compile_cache_mode;
pub(crate) mod compile_fact_emission;
#[cfg(test)]
mod component_meta_abort_tests;
#[cfg(test)]
mod component_meta_caches_tests;
#[cfg(test)]
mod component_meta_canonical_reuse_tests;
#[cfg(test)]
mod component_meta_component_config_fast_path_tests;
#[cfg(test)]
mod component_meta_concurrency_tests;
#[cfg(test)]
pub(crate) mod component_meta_flow_return_admission_tests;
pub mod component_meta_host;
#[cfg(test)]
mod component_meta_indexed_access_early_out_tests;
#[cfg(test)]
mod component_meta_invalidation_tests;
#[cfg(test)]
mod component_meta_no_cache_promotion_tests;
#[cfg(test)]
mod component_meta_owner_local_registry_route_tests;
#[cfg(test)]
mod component_meta_pathological_recursion_tests;
#[cfg(test)]
mod component_meta_pick_omit_tests;
#[cfg(test)]
mod component_meta_publication_demand_tests;
#[cfg(test)]
mod component_meta_publication_fence_tests;
#[cfg(test)]
mod component_meta_read_once_tests;
#[cfg(test)]
mod component_meta_repo_first_pass_diagnosis_tests;
pub mod component_meta_resolution_policy;
#[cfg(test)]
mod component_meta_resolve_owner_route_strip_tests;
pub(crate) mod component_meta_result_admission;
pub mod component_meta_result_db;
#[cfg(test)]
mod component_meta_slot_binding_skip_tests;
#[cfg(test)]
mod component_meta_surface_equivalence_tests;
#[cfg(test)]
mod component_meta_terminal_mode_tests;
#[cfg(test)]
mod component_meta_warm_invalidation_oracle_tests;
/// The content-mapper projection plane: one carrier surface's projection
/// into retained mapping products, and the fail-closed wire semantics for
/// asking that projection a position question.
pub mod content_mapper;
/// Cooperative drive adapter over the existing scheduler execution
/// contracts: cancellation and yield points for nonthreaded workers,
/// preserving scheduler outcomes when not cancelled.
pub mod cooperative_scheduler;
pub mod cross_file;
#[cfg(test)]
mod cross_file_augmentation_merge_equivalence_tests;
#[cfg(test)]
mod decl_body_dispatch_equivalence_tests;
#[cfg(test)]
mod decl_body_memo_tests;
// Reads the optional decl-lowering counters: runs in the instrumentation lane.
#[cfg(all(test, feature = "semantic-observe"))]
mod component_meta_wide_props_tests;
pub mod fact_emission;
pub mod framework;
pub mod global_contributors;
pub(crate) mod host_source_demand;
#[cfg(test)]
mod materialized_structure_equivalence_tests;
#[cfg(test)]
mod mutation_stability_tests;
mod program_order;
#[cfg(test)]
mod root_continuations_tests;
#[cfg(test)]
mod value_symbol_depth_equivalence_tests;
// `fact_signature_helpers` is `pub(crate)`: the module's internals are
// implementation detail. The only externally-needed type is
// `ReadSetSignature` — the return type of the public inspector
// `compile_slot_fact_dep_signature` — selectively re-exported below.
#[cfg(test)]
mod fact_policy_test_support;
#[cfg(test)]
mod fact_signature_helpers_host_tests;
pub use verter_session_query::facts::fact_cache::ReadSetSignature;
#[cfg(test)]
mod error_propagation_lattice_tests;
pub mod external_ts;
pub mod file_artifact_store;
#[cfg(test)]
mod flow_completion_inventory_tests;
#[cfg(test)]
mod flow_slice_content_tests;
mod hash;
pub mod member_display_fact_store;
pub mod member_semantic_fact_store;
pub mod parse_stable_hash;
#[cfg(test)]
mod project_semantic_dispatch_invariants_tests;
pub mod resolved_import_facts;
pub mod resolved_import_facts_producer;
#[cfg(test)]
mod typeinfo_guard_bindings_tests;
// `host_compile` is the host-backed parallel SFC batch compile module.
// It is bundler/runtime-only and uses Rayon, which is not available on
// WASM, so the module is gated to native targets. WASM continues to use
// single-file `upsert` + `get_virtual_file`.
#[cfg(test)]
mod cache_identity_invariants_tests;
// The Svelte vertical: parse + shallow + synth + api-content behaviour.
#[cfg(test)]
mod svelte_vertical_tests;
// Content-pinned artifact-read discriminators.
#[cfg(test)]
mod artifact_reads_pinned_tests;
#[cfg(test)]
mod program_analysis_fact_tests;
#[cfg(test)]
mod request_bundle_memo_tests;
// `SessionView::content_hash_for` is a view-authoritative current-
// content oracle, consistent with `source()` — base + overlay
// fallthrough route through the scheduler authority, never a
// content-agnostic `FileArtifactStore` scan; the overlay materialiser
// derives source + hash from the view itself.
#[cfg(test)]
mod session_view_current_content_tests;
// Byte-identical-overlay artifact-key isolation discriminators —
// a session-view overlay candidate is keyed off the base artifact.
#[cfg(test)]
mod overlay_artifact_key_isolation_tests;
// Current-content-pinned `shallow_file_state` observed-read
// discriminators.
#[cfg(test)]
// Reads optional audit capture: runs in the instrumentation lane.
#[cfg(feature = "semantic-observe")]
mod shallow_file_state_pinned_tests;
// Shared substrate for query-identity self-version rooting —
// current-content fact path, self-root signature helpers, and strict
// self-root validation.
#[cfg(test)]
mod query_identity_self_root_substrate_tests;
// Per-cache self-version-root discriminators for the nine
// component-meta query-identity caches.
#[cfg(test)]
mod query_db_self_root_tests;
// Self-version-root discriminators for the `SemanticGraphStore`
// query-node memo: strict warm-read validation, the
// `semantic_graph_read_set_signature` producer, and per-node-kind
// same-canonical-edit rejection.
#[cfg(test)]
mod semantic_graph_self_root_tests;
// Negative import-route reopen discriminators.
#[cfg(not(target_arch = "wasm32"))]
pub mod host_analyze_audit;
#[cfg(not(target_arch = "wasm32"))]
pub mod host_audit_bridge;
pub(crate) mod host_batch_coordinator;
mod host_cache_runtime;
pub mod host_compile;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod host_compile_atomic_upsert_tests;
pub mod host_compile_audit;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod host_compile_tests;
mod host_construction;
pub(crate) mod host_executor;
#[cfg(test)]
mod host_executor_lowering_tests;
pub mod host_flow_return_audit;
mod host_lifecycle;
mod host_load;
pub use host_load::{HostLoadCommit, HostLoadError, HostLoadHandoff};
pub mod host_lsp_audit;
pub mod host_manage;
pub mod host_mcp_audit;
mod host_resolve;
pub use host_resolve::native_host_binding::{
    BoundNativeHostRequest, BoundSourceSnapshotIdentity, BoundSvelteNativeHost, BoundVueNativeHost,
    NativeHostBindingUnavailable, NativeHostRequestAttribution,
};
pub mod host_resolve_type_audit;
mod host_semantic;
#[cfg(test)]
pub(crate) mod host_test_audit;
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod host_test_force;
mod host_upsert;
pub use host_upsert::UpsertStatus;
pub use verter_scheduler::stage::Priority;
mod host_views;
mod host_workspace_audit;
mod id;
pub use id::canonicalize_id;
#[cfg(test)]
mod intrinsic_registry_sdk_audit_tests;
pub mod meta;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod runtime_render_lane_tests;
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
mod test_worker_pools;

#[cfg(test)]
mod artifact_root_retention_tests;
pub(crate) mod compile_output_node;
pub(crate) mod component_meta_cached_result;
mod component_meta_footprint;
pub mod input_basis;
/// Asynchronous input acquisition to committed-snapshot handoff: one
/// immutable committed `InputBasis` per acquisition wave, typed
/// `NeedInputs` for unacquired keys, no acquisition capability inside
/// the seam.
pub mod input_handoff;
pub(crate) mod meta_provenance;
pub mod meta_resolve;
#[cfg(test)]
mod negative_import_route_tests;
pub(crate) mod output_sinks;
pub mod owned_artifacts;
pub mod owner_import_surface;
#[cfg(test)]
mod parity_tests;
mod parse;
pub mod participation;
/// Portable platform-services boundary: the per-target inventory of
/// the io/time/scheduling/persistence/process service classes and the
/// browser-closure dependency guard.
pub mod platform_services;
#[cfg(test)]
mod project_global_cache_tests;
#[cfg(test)]
mod project_semantic_dispatch_tests;
pub mod project_type_store;
#[cfg(test)]
mod project_type_store_tests;
#[cfg(test)]
mod public_api_batch_fixed_view_tests;
pub mod query_host_port;
pub mod resolver_core;
#[cfg(test)]
mod resolver_core_tests;
mod resolver_store;
pub use host_views::{CommittedSourceContent, SvelteMarkup};
pub use resolver_store::{HostAuthority, HostAuthorityView};
pub use resolver_store::{
    StoreViewError, StoreViewHandoff, StoreViewProducer, StoreViewStep, StoreViewValue,
};
#[cfg(test)]
mod resolver_store_tests;
pub mod route_analysis_inputs;
/// The TypeScript semantic capability closure (dormant until TCM4): the
/// closed capability catalog and the certified engine binding that is the
/// sole route a TypeScript engine's answer enters the semantic plane.
pub mod semantic_capability;
#[cfg(test)]
mod semantic_query_memo_tests;
#[cfg(test)]
mod semantic_query_tests;
/// The one PROCESS-wide aggregate retention account: public so the LSP
/// provider-surface store charges THIS one, not a second per-crate ceiling.
#[cfg(test)]
mod semantic_retention_account_tests;
pub(crate) mod session_attachment;
#[cfg(feature = "semantic-observe")]
pub(crate) mod session_vfs_sink;
pub mod session_view;
mod shared;
#[cfg(test)]
mod source_root_retention_tests;
#[cfg(test)]
mod store_view_manager_tests;
#[cfg(test)]
mod store_view_non_current_contract_tests;
mod store_view_roots;
#[cfg(test)]
mod structural_carrier_producer_tests;
pub(crate) mod template_convert;
/// Test-only re-exports for integration tests in `tests/`.
///
/// NOT a public API — hidden from documentation; production code MUST
/// NOT import from here. The architecture guard
/// `test_only_module_is_only_consumed_by_test_files` (see
/// `tests/cases/architecture_guards.rs`) pins this contract. Body lives in
/// `test_only.rs`.
#[doc(hidden)]
pub mod test_only;
pub mod typeinfo;
mod types;
mod upsert;

// Reserved homes for planned session product modules. Each module below is
// declaration-only: its doc line names the node that fills it, and product
// nodes write inside their own reserved module only.
mod agent;
mod app_perf;
mod coexistence;
mod compat;
mod component_workbench;
mod config_env;
mod css_symbols;
mod data;
mod debug;
mod diagnostic_authority;
mod diagnostic_rules;
mod diagnostic_service;
mod embedded_documents;
mod extensions;
mod inspection;
mod language_service;
mod overlay;
mod presentation;
mod project_profile;
mod realms;
mod refactors;
mod regex;
mod runtime_inspector;
mod security;
mod semantic_diff;
pub mod sfc_projection_cache;
#[cfg(test)]
mod sfc_projection_cache_tests;
mod sfc_projection_consumers;
#[cfg(test)]
mod sfc_projection_consumers_tests;
pub mod sfc_projection_diagnostics;
#[cfg(test)]
mod sfc_projection_diagnostics_tests;
// Lives here because the external TypeScript runtime cannot see the mapper plane.
pub mod sfc_projection_mapper;
#[cfg(test)]
mod sfc_projection_mapper_tests;
pub mod sfc_projection_observations;
#[cfg(test)]
mod sfc_projection_observations_tests;
mod structural_search;
mod testing;
pub mod workspace_index;
mod workspace_intel;

// Reserved homes for planned session product modules in the lint, CSS,
// accessibility, formatter, action, interpretation and profile programs.
// Each module below is declaration-only: its doc line names the node that
// fills it, and product nodes write inside their own reserved module only.
mod a11y;
mod action_verification;
mod css;
mod css_in_js;
mod formatter;
mod fragment_facts;
mod html;
mod interpretation;
mod lint;
mod project_profiles;
mod recovery;
mod style_facts;
pub mod svelte_projection_mapper;
mod utility_css;

// The TS7 oracle harness snapshot GENERATOR entry — `pub` ONLY under the
// `oracle-gen` feature, so the `src/bin/oracle_gen` binary (a separate crate that
// sees only non-test `pub` lib items) can invoke it. NEVER on the default build:
// the default closure has no tsgo (design §3 inv 1).
#[cfg(feature = "oracle-gen")]
pub use crate::typeinfo::oracle_core::gen::{run_oracle_gen, upgrade_snapshots_to_v4, GenError};

// Test harness module — defines the per-request `CaptureToken` API
// consumed by counter assertions across the verter_session test suite.
// Capture-token test/diagnosis instrumentation. Gated by the explicit
// `test-support` feature used by this crate's dev-only self dependency;
// ordinary debug builds are production builds and must not expose it.

// Test-support submodules accessible to integration tests under
// `crates/verter_session/tests/*.rs`. Gated by explicit test support so
// ordinary debug builds do not extend the public surface.
// The submodules host reusable harnesses (e.g. the TLS observer
// propagation harness) that integration tests would otherwise need
// to copy-paste; routing them through one named module makes the
// test-only entry points easy to grep and audit.
#[cfg(any(test, feature = "test-support"))]
pub mod tests;

// `for_tests` re-export shim for integration tests under
// `crates/verter_session/tests/*.rs`. Same explicit test-support gate as
// `mod tests`; absent from every ordinary production build profile.
#[cfg(any(test, feature = "test-support"))]
pub mod for_tests;
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub use for_tests::projection_bench_support;

pub use block_content::hash_block_content;
#[cfg(feature = "semantic-observe")]
pub use host_audit_runtime::{
    ActiveRegistration, AuditRequestRegistration, AuditRuntimeSnapshot, HostAuditRuntime,
};
pub use host_lifecycle::HostReleaseCompletion;
pub use types::*;
pub use verter_language::{
    FileLanguage, FrameworkAdapterId, GatedCandidate, LanguageId, LanguageRegistry, LanguageRow,
    ProjectCapabilityId, ScriptSourceType, StaticClassification, SVELTE_RUNE_MODULE_LANGUAGE_ID,
};
pub use verter_semantic_source::decl_lowering::ParseReleaseError;

// Per-call-site instrumentation accessors. Production-on; the counter map is bumped on every `HostStoreView::from_host` invocation.
// The coherent-build sweep counter is the batch-saturation gate's actual base-view sweep count; warm batches sweep ~O(1).
#[cfg(not(target_arch = "wasm32"))]
pub use resolver_store::{
    dump_from_host_call_sites, reset_from_host_call_sites, reset_store_view_coherent_build_sweeps,
    store_view_coherent_build_sweeps,
};
// The session-overlay copy-on-write counter is deliberately NOT re-exported: it lives
// per-host on `VerterHost::provenance().session_overlay_cows` (own-host gate metric).

// Downstream re-exports (LSP/MCP/FFI): the standalone @verter/types .d.ts
// content, the public-API projection subject, and the GlobalComponents
// fallback-const NAV-PROBE locator (compiler-owned). `CompileTarget` is
// session-owned (see `types.rs`) and reaches consumers via `pub use types::*`.
pub use verter_compiler::{global_component_nav_probe_offset, VERTER_TYPES_STANDALONE_DTS};
pub use verter_protocol::types::PublicApiProjectionSubject;

use std::sync::Arc;

pub use id::{parse_raw_id, resolve_external};
pub use input_basis::{
    commit_workspace_canonical, retry_workspace_wave, CommitError, DirectoryEntry, InputBasis,
    LoadWave, NegativeFact, NegativeKind, Observation, ObservationKind, ObserveError, RetryError,
    RetryOutcome, SnapshotFence, TornSnapshot,
};
use rustc_hash::FxHashMap;
#[cfg(test)]
use shared::default_shared;
use shared::Shared;
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
pub use test_worker_pools::{
    TestHostWorkerPoolIds, TestHostWorkerPools, TestHostWorkerPoolsReceipt,
};

/// Central file store and compile cache for Vue SFC compilation.
///
/// `VerterHost` owns all tracked files, their parse snapshots, and per-profile compile slots. It is
/// designed to be long-lived (one per Vite dev server or WASM session) and provides the full
/// upsert-resolve-load lifecycle:
///
/// 1. [`upsert`](Self::upsert) â€” parse and store a file, returning change info
/// 2. [`resolve`](Self::resolve) â€” map a raw import ID to canonical + virtual IDs
/// 3. [`get_virtual_file`](Self::get_virtual_file) â€” compile on demand (or cache hit) and return code
///
/// Internal state is protected by `RwLock` for thread-safe concurrent access.
pub struct VerterHost {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) source_input_leases: resolver_core::request_inputs::InputArtifactLeases,
    /// The request snapshot the test-only direct-host resolver seam serves.
    /// Its handles are live, so one capture serves every direct read.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) direct_request_snapshot: std::sync::OnceLock<
        verter_type_engine::resolver_core::RequestSnapshot<resolver_store::WorkspaceSlotClocks>,
    >,

    pub(crate) instance_id: u64,
    pub(crate) config: HostConfig,
    /// The host's one execution-task registry: the cycle authority the
    /// scheduler and the semantic store share, and under which each host
    /// root runs as its own task.
    pub(crate) task_registry: verter_execution::tasks::TaskRegistry,
    pub(crate) carrier_publication: carrier_publication_store::CarrierPublicationHostHandles,
    pub(crate) block_content: crate::block_content::BlockContentHostLane,
    /// The single host-level language classification authority:
    /// composes the static `LanguageRegistry` with the project
    /// capability snapshot (empty until a capability producer lands).
    /// Session-level consumers classify through this, never through
    /// ad-hoc extension checks.
    pub(crate) language_classifier: crate::framework::HostLanguageClassifier,
    /// VFS workspace providing file reads, import resolution, and edge recording.
    /// Wrapped in Arc<RwLock> so the scheduler's SourceLoader can share the same
    /// lock and always read through the latest workspace after `set_workspace()`.
    pub(crate) workspace: Arc<parking_lot::RwLock<Arc<dyn verter_workspace::WorkspaceAccess>>>,
    /// The workspace-scoped services the composition root built once and
    /// attaches to every workspace this host is given.
    pub(crate) workspace_services: host_construction::WorkspaceServices,
    /// The engine's execution policy, translated from [`HostConfig`] once
    /// at construction; every request dispatch reads this value.
    pub(crate) engine_policy: verter_type_engine::project_semantic_dispatch::EnginePolicy,
    /// Caller-supplied virtual-alias map populated at upsert time from
    /// [`UpsertRequest`](crate::types::UpsertRequest)`.aliases`. Maps
    /// non-canonical paths (e.g. synthetic IDs from the unplugin or LSP layer)
    /// to canonical IDs for symbol-resolution stability across surfaces.
    /// Disjoint from workspace overlay storage (which keys by canonical) and
    /// from semantic module resolution (which resolves import strings).
    /// Host-scoped authority with no equivalent in `ProjectTypeStore`.
    pub(crate) alias_to_canonical: Shared<FxHashMap<String, String>>,
    pub(crate) tick: std::sync::atomic::AtomicU64,
    pub(crate) profile_access_clock: std::sync::atomic::AtomicU64,
    /// Coarse semantic mutation epoch used for snapshot-coherent resolver views.
    ///
    /// Unlike `tick`, which tracks compile/access recency, this counter only
    /// advances after host mutations that can change semantic resolution inputs.
    /// It is an INPUT to the `StoreViewValidationToken`, not the validity
    /// oracle by itself (see [`crate::resolver_store::StoreViewValidationToken`]).
    pub(crate) store_view_epoch: std::sync::atomic::AtomicU64,
    /// First-time additive-load generation. Advances on every successful
    /// FIRST-TIME `ensure_loaded` — additive state the base view snapshots
    /// by value but that publishes into neither `FileArtifactStore` nor the
    /// epoch. A dedicated dimension (not a `store_view_epoch` bump) because
    /// the epoch bump clears the thread-local parsed-eval-program cache,
    /// and the publish fence must EXCLUDE a compute's own loads while the
    /// manager REUSE oracle includes them — full rationale on
    /// [`crate::resolver_store::StoreViewValidationToken::load_generation`].
    pub(crate) load_generation: std::sync::atomic::AtomicU64,
    /// Caches one Arc-shareable base `HostStoreView` keyed by the
    /// complete `StoreViewValidationToken`, so batch jobs reuse one
    /// workspace snapshot by cheap Arc clone instead of re-sweeping the
    /// workspace per job. See [`crate::resolver_store::StoreViewManager`].
    pub(crate) store_view_manager: crate::resolver_store::StoreViewManager,
    /// Last computed cross-file prop constness overrides for
    /// invalidation tracking. Stores the LAST computed values for
    /// diff-detection on re-computation. **NOT a cache** of resolution
    /// results — a state-diff record. Host-scoped authority with no
    /// equivalent in `ProjectTypeStore`.
    pub(crate) last_const_prop_overrides:
        Shared<rustc_hash::FxHashMap<String, rustc_hash::FxHashSet<String>>>,
    pub(crate) metrics: HostMetrics,
    /// Scheduler for async per-file staging and blocker management.
    /// Upsert delegates coherent source transitions to it.
    pub(crate) scheduler: Arc<verter_scheduler::scheduler::Scheduler>,
    /// The bound platform-services profile: which io/time/scheduling/
    /// persistence/process routes this host received, plus the engine
    /// version they execute under. Verified against the scheduler seam
    /// at construction.
    pub(crate) platform_services: crate::platform_services::PortableHostServices,
    /// Cooperative drive adapter threading cancellation and yield
    /// points through the scheduler execution contract. Default
    /// construction is uncancellable with the inline yield hook, so
    /// driving through it is behaviourally identical to driving the
    /// scheduler directly until an embedding runtime installs a hook
    /// or cancels.
    pub(crate) cooperative_drive: crate::cooperative_scheduler::CooperativeSchedulerAdapter,
    /// Provenance counters for component-meta observability.
    /// Shared with sessions via `Arc`.
    pub(crate) provenance: Arc<MetaProvenance>,
    /// Consolidated resolver state: sub-node caches (symbol + fallthrough),
    /// top-level host caches (meta + fallthrough), and singleflight groups.
    pub(crate) resolver: host_construction::HostResolverState,
    /// Active per-host query profile — execution-policy decisions
    /// (prewarming, budgets, allowed query families). **Not a cache** — does
    /// not memoise query results. Different artifact type than anything in
    /// `ProjectTypeStore`.
    pub(crate) query_profile: parking_lot::Mutex<verter_semantic::profile::QueryProfile>,
    /// The bounded private index of typeinfo fact references this host
    /// issued: per fact, its typed query identity, committed native basis
    /// and replay locators (64 records, the export node cap in entries,
    /// 1 MiB). **Not a cache**: it memoises no result, and a reference is
    /// admitted only while its basis still validates.
    pub(crate) typeinfo_issued_refs:
        parking_lot::Mutex<crate::typeinfo::node_refs::IssuedReferenceIndex>,
    /// Project-global type-resolution cache root. Owns `IndexedReady`,
    /// `AnalysisReady`, and the rehomed
    /// `RouteDb` / `ImportedRootDb`. See `project_type_store` module docs.
    pub(crate) project_type_store: Arc<crate::project_type_store::ProjectTypeStore>,
    /// Monotonic request-id generator: the one authority for the ids
    /// this host's audit records and request contexts are keyed by.
    /// Zero is reserved for "not populated"; the counter
    /// starts at 0 and `next_request_id()` returns pre-increment + 1.
    pub(crate) request_id_counter: std::sync::atomic::AtomicU64,
    /// Host-owned audit runtime — the sole owner of this host's
    /// [`crate::component_meta_audit::AuditRecordsStore`] (a bounded,
    /// insert-ordered store with FIFO eviction), the
    /// [`verter_audit::AuditConfig`] snapshot, and the active-request
    /// registry that [`crate::host_audit_runtime::AuditRequestRegistration`]
    /// populates. Records are keyed by ids from `request_id_counter`;
    /// consumers drain them via `host_audit_runtime().take_record(id)`.
    /// Optional capture: exists only with `semantic-observe`.
    #[cfg(feature = "semantic-observe")]
    pub(crate) host_audit_runtime: Arc<crate::host_audit_runtime::HostAuditRuntime>,
    /// Test-only host-CPU-pool identity token observed by
    /// `compile_one_in_batch`. `usize::MAX` means unobserved/not on a
    /// host pool; otherwise it must equal `host_cpu_pool().pool_id()`.
    /// This distinguishes the owned pool from a per-call Rayon pool even
    /// when both report `CallerKind::External`. Compiled out in production.
    #[cfg(test)]
    pub(crate) compile_one_host_cpu_pool_token: std::sync::atomic::AtomicUsize,
    /// Test-only seam fired inside an `IndexedReady` materialise flight
    /// (base materialise, edge refresh, and the overlay materialiser)
    /// AFTER the flight's generation stamps are captured and BEFORE the
    /// build + pre-publish fence. Concurrency tests install a barrier
    /// here to deterministically land a workspace / route mutation in
    /// the fence window and to admit singleflight followers while the
    /// leader is parked. **Compiled out in production builds.**
    #[cfg(test)]
    pub(crate) materialize_seam_hook:
        parking_lot::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Test-only seam fired inside `ensure_indexed_ready_serve`'s bounded
    /// singleflight retry loop AFTER a follower records a fenced
    /// (non-adoptable) outcome and BEFORE its next attempt. Sustained-churn
    /// tests park here to interleave a fresh leader + mutation per
    /// attempt, driving the loop to its bounded ReturnOnly fallback
    /// deterministically. **Compiled out in production builds.**
    #[cfg(test)]
    pub(crate) flight_retry_seam_hook:
        parking_lot::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Test-only seam fired inside `get_virtual_file`'s cold compile
    /// path AFTER the compile completed and BEFORE the mode-routed
    /// publish. Fence tests install an env / project mutation here to
    /// land deterministically in the compute→publish window and assert
    /// the publish declines (ReturnOnly) instead of stamping the
    /// old-input output under the moved identity. **Compiled out in
    /// production builds.**
    #[cfg(test)]
    pub(crate) compile_publish_seam_hook:
        parking_lot::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Test-only seam fired inside `get_virtual_file`'s cold compile
    /// path AFTER the request's scheduler source snapshot is captured
    /// and BEFORE the compile input is assembled. Fence tests install
    /// a content upsert here to land deterministically in the
    /// snapshot→compile-input window and assert the content-addressed
    /// publish never stamps bytes under a content hash the compiled
    /// input did not have. **Compiled out in production builds.**
    #[cfg(test)]
    pub(crate) compile_input_seam_hook:
        parking_lot::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Test-only seam fired inside the raw-analysis-snapshot scheduler
    /// lane AFTER the lane's analysis snapshot is captured and BEFORE
    /// the template-analysis source join. Fence tests install a content
    /// upsert here to land deterministically in the capture→join window
    /// and assert a template derived from the moved bytes is never
    /// persisted into the rail-less `derived_raw_cache` slot.
    /// **Compiled out in production builds.**
    #[cfg(test)]
    pub(crate) raw_snapshot_template_join_seam_hook:
        parking_lot::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Test-only seam fired inside the lazy template-analysis
    /// computation AFTER the by-value inputs produced the template and
    /// BEFORE the `derived_raw_cache` persist. Fence tests install a
    /// content upsert here to land deterministically in the
    /// compute→persist window and assert a coherently-captured but
    /// since-superseded template never serves as current after the
    /// racing upsert cleared the slot. **Compiled out in production
    /// builds.**
    #[cfg(test)]
    pub(crate) template_persist_seam_hook:
        parking_lot::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Test-only seam fired inside `get_analysis_snapshot_internal`'s
    /// narrowed-scope serve branch AFTER the branch's source snapshot
    /// is captured and BEFORE the snapshot's products are assembled.
    /// Fence tests install a content upsert here to land
    /// deterministically in the capture→assembly window and assert the
    /// served snapshot stays single-generation — every product derives
    /// from the held source snapshot, never from an independent later
    /// read. **Compiled out in production builds.**
    #[cfg(test)]
    pub(crate) narrowed_scope_serve_seam_hook:
        parking_lot::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Test-only seam fired inside `get_compile_blockers` AFTER the
    /// source snapshot is captured and BEFORE the snapshot's products
    /// are assembled. Fence tests install a content upsert here to
    /// land deterministically in the capture→assembly window and
    /// assert the served `CompileBlockersSnapshot` stays
    /// single-generation — every product derives from the held source
    /// snapshot, never from an independent later read. **Compiled out
    /// in production builds.**
    #[cfg(test)]
    pub(crate) compile_blockers_serve_seam_hook:
        parking_lot::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
    /// Test-only override of the live parse-env dimension returned by
    /// `host_view_env_hashes` / `host_view_env_hashes_for`. The
    /// production parse dimension derives solely from the constant
    /// workspace parser flags today, so fence tests flip this override
    /// (always paired with a `project_generation` bump — every
    /// parse-env-moving mutation bumps `project_generation`) to emulate
    /// a parse-env-moving configuration change mid-flight. **Compiled
    /// out in production builds.**
    #[cfg(test)]
    pub(crate) parse_env_override: parking_lot::Mutex<Option<verter_session_query::analysis::types::Hash16>>,
    /// Host-owned LRU cache for the typeinfo `evaluate_type_expression`
    /// test harness's scratch URIs. See `typeinfo::scratch_cache` for the LRU policy
    /// and §5.3 of the typeinfo plan for the deterministic-URI
    /// derivation. Capacity defaults to
    /// `typeinfo::scratch_cache::DEFAULT_CAPACITY` (64).
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) typeinfo_scratch_cache:
        parking_lot::Mutex<crate::typeinfo::scratch_cache::ScratchCache>,
    /// The host's composed framework services — the capability catalog that
    /// names the carrier grammars plus the adapter registry the framework-
    /// surface executor, the neutral synth injection and the public-API
    /// projection dispatch through. ONE construction step builds and
    /// cross-validates both, so the grammar authority and the dispatch
    /// authority cannot describe different framework sets. Built ONCE at host
    /// construction and immutable thereafter. See `framework::registry::HostServices`.
    pub(crate) framework_services: std::sync::Arc<crate::framework::HostServices>,
    /// Host-owned state a request reaches beside the engine (the framework
    /// surface DTO stores), selected once from the registry rows that own
    /// them. See [`crate::session_attachment::SessionAttachment`].
    pub(crate) session_attachment: crate::session_attachment::SessionAttachment,
    /// Host-owned framework script-fact caches — the resolved-validation half
    /// of the script-fact seam. The content-addressed candidate store + the
    /// resolved-fact store the registry's active providers write through.
    /// Svelte uses this path in production; partial and unavailable results are
    /// never admitted. See `framework::script_facts::FrameworkScriptCaches`.
    ///
    /// PROVISIONAL: a fact-validated cache family OUTSIDE the single
    /// `ProjectTypeStore`, to be consolidated onto `ProjectTypeStore` at block
    /// U10.
    pub(crate) framework_script_caches:
        std::sync::Arc<crate::framework::script_facts::FrameworkScriptCaches>,
    /// Host-owned CPU pool for every host batch API's outer coordinator
    /// — both `compile_many` and the component-meta batch fan their
    /// outer wait out on it through the host batch coordinator. Distinct
    /// from the scheduler's own CPU pool — workers register as
    /// [`verter_scheduler::caller_kind::CallerKind::External`] so
    /// `wait_or_drive` parks instead of inline-executing scheduler CPU
    /// tasks. The pool is built once per host; its workers spawn eagerly
    /// for the default/LSP policy and on first batch demand for
    /// `batch_typecheck` ([`crate::types::HostResourcePolicy`]).
    ///
    /// Not present on `wasm32` — `compile_many` is gated behind
    /// `#[cfg(not(target_arch = "wasm32"))]` and the host-pool field
    /// is gated alongside it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) host_cpu_pool: Arc<verter_scheduler::HostCpuPool>,
    /// Scheduler-side lazy declaration-lowering service: dedicated
    /// worker threads own the retained (!Send) eval-program parses per
    /// content generation and run pure per-declaration lowering jobs
    /// for the declaration-body memos. One service is shared by every
    /// `IndexedReady` memo; workers spawn eagerly for the default/LSP
    /// policy and on first lowering demand for `batch_typecheck`
    /// ([`crate::types::HostResourcePolicy`]). Retention is
    /// LEASE-PINNED — a memo holds the snapshot for its content
    /// generation, so a live artifact reuses one parse instead of
    /// re-parsing per body demand. On `wasm32` there are no worker
    /// threads and the (`Rc`-backed, `!Send`) parse cannot be a service
    /// field, so the retained snapshot lives in a single-thread
    /// thread-local shard (`WASM_DECL_LOWERING_SHARD`) the job runs
    /// inline against — still lease-pinned, NOT a re-parse per demand.
    pub(crate) decl_lowering: Arc<verter_semantic_source::decl_lowering::DeclLoweringService>,
    /// Per-host relation-engine knobs: the budget test-injection
    /// trigger — see [`verter_type_engine::project_semantic_dispatch::relation_knobs::RelationHostKnobs`].
    pub(crate) relation_knobs: Arc<verter_type_engine::project_semantic_dispatch::relation_knobs::RelationHostKnobs>,
    /// Per-host test-injection knob for the cross-file declaration-augmentation
    /// folder ([`verter_type_engine::project_semantic_dispatch`]'s
    /// `collect_augmentation_contributions`). When `true`, EVERY augmenter in
    /// the target's augmenter set is treated as a torn / unobservable
    /// contributor (skipped, `source_env_unobservable = true`) — the exact
    /// no-warm state a torn/unhealable/unservable augmenter organically
    /// produces, with a deterministic trigger. Exercises the fold of the
    /// unobservable bit into the enclosing query's `QueryBuildOutput.cache_suppress`
    /// (relative and external augmentation) without a torn multi-file fixture.
    /// Set only through the `for_tests` RAII guard. Gated
    /// `#[cfg(any(test, feature = "test-support"))]` so a production build
    /// (release, no `test-support`) compiles to NO field and NO hot-path load —
    /// the augmentation-collection fold carries zero residual atomic in
    /// production.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) augmentation_force_source_env_unobservable: std::sync::atomic::AtomicBool,
    /// Per-host (never process-global) flow-admission fault slots — see
    /// [`verter_type_engine::project_semantic_dispatch::flow_return::flow_admission_fault_injection`].
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) flow_fault_injection:
        Arc<verter_type_engine::project_semantic_dispatch::flow_return::flow_admission_fault_injection::FlowAdmissionFaultKnobs>,
    /// Test force-injection knobs, grouped so the root struct stays thin;
    /// test-support gated. See [`crate::host_test_force::TestForceKnobs`].
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) test_force: Arc<crate::host_test_force::TestForceKnobs>,
    /// Per-host invocation counter for
    /// [`VerterHost::prefetch_compile_tier_observation_targets`].
    /// Incremented once per actual call to the prefetch. The cold-compute
    /// path installs the prefetch ONLY for the `Session` cache mode, so a
    /// routing test resets this, runs one cold compute per requested
    /// mode, and asserts the counter stays `0` for `Content` /
    /// `Stateless` and increments for `Session`. Per-host so a `Session`
    /// compute on one host never increments the counter another host's
    /// routing test reads.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) compile_tier_prefetch_invocations: std::sync::atomic::AtomicUsize,
    /// Exclusive ownership token for a shared test worker substrate. Declared
    /// last so it is released only after every production host field (including
    /// the scheduler/driver) has been dropped.
    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    pub(crate) _test_worker_pool_lease: Option<crate::test_worker_pools::TestHostWorkerPoolLease>,
}

// Manual Debug impl because Arc<dyn WorkspaceAccess> doesn't implement Debug.
#[cfg(test)]
#[path = "lib_tests.rs"]
mod lib_tests;

#[cfg(test)]
#[path = "framework_parse_characterization_tests.rs"]
mod framework_parse_characterization_tests;

#[cfg(test)]
#[path = "plain_script_dialect_tests.rs"]
mod plain_script_dialect_tests;
#[cfg(test)]
mod u6_flow_shape_corpus_tests;
// The signature-kernel evidence lock's signature observation corpus
// (rows + driver): recorded 7.0.2 observations with verdict-directed
// live comparison.
#[cfg(test)]
mod signature_corpus_rows_tests;
#[cfg(test)]
mod signature_corpus_tests;
