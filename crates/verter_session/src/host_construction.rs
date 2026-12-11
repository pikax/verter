//! `impl VerterHost` — constructors and configuration accessors.
//!
//! Owns:
//! - the four public construction entry points (`new`,
//!   `new_with_scheduler_config`, `new_standalone`,
//!   `new_standalone_with_scheduler_config`)
//! - the read accessors `config`, `workspace`, `workspace_read`,
//!   `project_type_store`
//! - the four `#[cfg(test)]` audit / dispatch hooks (`audit`,
//!   `dispatch_counter`, `dispatch_trace_for`, `semantic_dispatch`)
//!
//! Construction wires the scheduler, workspace, project-type-store, and
//! resolver runtime so they share `Arc` handles for the route /
//! imported-roots databases. The fields of `VerterHost` itself live on
//! the struct definition in `lib.rs`; the construction-time substrate
//! types ([`HostResolverState`], [`WorkspaceSourceLoader`],
//! [`next_host_instance_id`]) live here.
use verter_type_engine::project_semantic_dispatch::relation_knobs::RelationHostKnobs;
use verter_type_engine::semantic_query_memo::MemoFamilyBound;

use std::sync::Arc;

use rustc_hash::FxHashMap;

use crate::shared::default_shared;
use crate::types::{HostConfig, HostMetrics};
use crate::{host_executor, VerterHost};

pub(crate) fn is_ambient_declaration_canonical(canonical: &str) -> bool {
    canonical.starts_with("ambient:/")
        || canonical.ends_with(".d.ts")
        || canonical.ends_with(".d.tsx")
        || canonical.ends_with(".d.cts")
        || canonical.ends_with(".d.mts")
}

pub(crate) fn is_ordinary_typescript_canonical(canonical: &str) -> bool {
    if is_ambient_declaration_canonical(canonical) {
        return false;
    }
    canonical.ends_with(".ts") || canonical.ends_with(".tsx")
}

/// Construction-time source for the host's execution-only worker pools.
///
/// `Fresh` is every production constructor. The shared variant is compiled
/// only for the explicit test-support seam and still builds a fresh scheduler,
/// driver, host state, and declaration-lowering service.
enum HostWorkerPoolSource {
    Fresh,
    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    Shared(Arc<crate::TestHostWorkerPools>),
}

/// Who advances the native scheduler's dispatch.
///
/// `Thread` is every production constructor: the scheduler's own driver
/// thread dispatches admitted work as soon as it arrives. `Caller` starts no
/// driver thread, so work dispatches only where the calling thread pumps (a
/// root's dispatch step, an inline drive). A test that drives roots on one
/// thread needs that: with a driver thread beside it, the interleaving it
/// asserts and the wakes it counts depend on how that thread is scheduled.
#[derive(Clone, Copy)]
enum SchedulerDriver {
    Thread,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    Caller,
}

pub(crate) fn next_host_instance_id() -> u64 {
    static NEXT_HOST_INSTANCE_ID: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(1);
    NEXT_HOST_INSTANCE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Unit-test hosts without project authority receive a tsconfig-less
/// in-memory context for default environment and ownership identity. A
/// missing, fabricated tsconfig must not turn that context into a configured
/// program whose roots are eagerly discovered. Tests with authored roots or
/// compiler options configure their real tsconfig through the shared loader.
#[cfg(test)]
pub(crate) fn configure_workspace_test_projects(workspace: &dyn verter_workspace::WorkspaceAccess) {
    if workspace.resource_snapshot().published_project_count != 0 {
        return;
    }
    let roots = std::iter::once("/".to_string())
        .chain((b'a'..=b'z').map(|drive| format!("{}:/", char::from(drive))));
    let projects = roots
        .map(|root| {
            let mut membership = verter_workspace::configured_membership_match_all_under_root(
                &verter_workspace::CanonicalPath::new(&root),
            );
            let include = if root == "/" {
                "/**/*".to_string()
            } else {
                format!("{}**/*", root)
            };
            membership.spec.include = vec![verter_session_query::resolution::CompiledGlob::new(
                verter_session_query::resolution::NormalizedGlob::new(&include),
            )];
            membership.spec.exclude =
                ["node_modules/**", "bower_components/**", "jspm_packages/**"]
                    .into_iter()
                    .map(|pattern| {
                        verter_session_query::resolution::CompiledGlob::new(
                            verter_session_query::resolution::NormalizedGlob::new(&format!(
                                "{root}{pattern}"
                            )),
                        )
                    })
                    .collect();
            let mut project = verter_workspace::ide_project_config(root.clone(), root, None);
            project.membership = membership;
            project
        })
        .collect();
    workspace.configure_resolver(projects);
}

/// Consolidated resolver state: bundles the unified sub-node resolver runtime
/// with host-level top caches and singleflight groups.
///
/// Replaces the 4 individual cache/singleflight fields that were previously
/// scattered across `VerterHost`.
pub(crate) struct HostResolverState {
    /// Unified sub-node resolver runtime (symbol + fallthrough subsystems).
    pub runtime: crate::resolver_core::resolver_runtime::UnifiedResolverRuntime<
        crate::meta_resolve::ResolvedComponentMetaState,
        crate::types::FallthroughResolution,
    >,
}

impl HostResolverState {
    /// Construct a `HostResolverState` whose
    /// inner [`UnifiedResolverRuntime`](crate::resolver_core::resolver_runtime::UnifiedResolverRuntime)
    /// shares its `RouteDb` / `ImportedRootDb` authority with the host's
    /// [`ProjectTypeStore`](crate::project_type_store::ProjectTypeStore)
    /// via `Arc` clones supplied by the host at construction time.
    fn new(
        routes: Arc<crate::resolver_core::RouteDb>,
        imported_roots: Arc<crate::resolver_core::ImportedRootDb>,
        registry: verter_execution::tasks::TaskRegistry,
    ) -> Self {
        let runtime = crate::resolver_core::resolver_runtime::UnifiedResolverRuntime::new(
            routes,
            imported_roots,
            registry.clone(),
        );
        runtime.bind_task_registry(registry);
        Self { runtime }
    }

    pub(crate) fn reset_all(&self) {
        self.runtime.clear_caches();
    }
}

/// The workspace-scoped services every workspace attached to a host
/// receives: the host's resolve-extension policy and shared execution registry.
///
/// Built once by the composition root. [`Self::attach`] is the single
/// route through which a workspace receives them — at construction and on
/// every [`VerterHost::set_workspace`] swap — so a swapped-in workspace
/// can never miss a service the original received. Resident resolution
/// state needs no service: every workspace charges the process-local
/// retention account from its own construction.
pub(crate) struct WorkspaceServices {
    resolve_extensions: Vec<String>,
    registry: verter_execution::tasks::TaskRegistry,
}

impl WorkspaceServices {
    fn new(config: &HostConfig, registry: verter_execution::tasks::TaskRegistry) -> Self {
        Self {
            resolve_extensions: config.resolve_extensions.clone(),
            registry,
        }
    }

    /// Hand `workspace` this host's workspace-scoped services.
    pub(crate) fn attach(&self, workspace: &dyn verter_workspace::WorkspaceAccess) {
        // Reverse-dep stem stripping honours the host policy from the start.
        workspace.bind_execution_registry(self.registry.clone());
        workspace.set_default_resolve_extensions(self.resolve_extensions.clone());
    }
}

/// Translate the host's configuration into the engine's immutable execution
/// policy, once, at construction. The engine takes the selected values; it
/// never reads the host configuration itself.
fn engine_policy_for(
    config: &HostConfig,
) -> verter_type_engine::project_semantic_dispatch::EnginePolicy {
    verter_type_engine::project_semantic_dispatch::EnginePolicy::new(
        config.depth_budget,
        config.recursion_budget_overrides.synthesis_steps,
        config.recursion_budget_overrides.walker_pathological_cap,
    )
}

/// SourceLoader that delegates to the host's current workspace.
///
/// Holds a reference to the host's `RwLock<Arc<dyn WorkspaceAccess>>`
/// so it always reads through the latest workspace, even after
/// `set_workspace()` swaps it.
///
/// This impl is the session-implemented trait seam through which
/// HOST-GATED classification reaches the scheduler: `classify` routes
/// through the host's [`crate::framework::HostLanguageClassifier`]
/// (static registry × project capability snapshot), not the pure
/// static fallback the scheduler's built-in loaders use.
pub(crate) struct WorkspaceSourceLoader {
    pub(crate) workspace: Arc<parking_lot::RwLock<Arc<dyn verter_workspace::WorkspaceAccess>>>,
    pub(crate) language_classifier: crate::framework::HostLanguageClassifier,
    #[cfg(test)]
    pub(crate) source_load_gate: Arc<crate::host_test_force::SourceLoadGate>,
}

impl verter_scheduler::source_loader::SourceLoader for WorkspaceSourceLoader {
    fn load(&self, canonical_id: &str) -> Option<Arc<str>> {
        #[cfg(test)]
        self.source_load_gate.pass(canonical_id);
        self.load_through(canonical_id, |workspace, canonical| {
            workspace.read_file(canonical)
        })
    }

    #[cfg(feature = "semantic-observe")]
    fn load_captured(&self, canonical_id: &str, request_id: u64, timing: bool) -> Option<Arc<str>> {
        #[cfg(test)]
        self.source_load_gate.pass(canonical_id);
        self.load_through(canonical_id, |workspace, canonical| {
            workspace.read_file_captured(
                canonical,
                &verter_workspace::audit_sink::VfsReadCapture { request_id, timing },
            )
        })
    }

    fn exists(&self, canonical_id: &str) -> bool {
        let workspace = self.workspace.read();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((project, canonical)) =
            verter_workspace::parse_ambient_virtual_canonical_id(canonical_id)
        {
            return workspace
                .read_ambient_lib(project, canonical.as_ref())
                .is_some();
        }
        workspace.file_exists(canonical_id)
    }

    fn classify(&self, canonical_id: &str) -> verter_language::FileLanguage {
        self.language_classifier.classify(canonical_id)
    }

    fn realpath(&self, canonical_id: &str) -> Option<String> {
        self.workspace.read().realpath(canonical_id)
    }
}

impl WorkspaceSourceLoader {
    fn load_through(
        &self,
        canonical_id: &str,
        read: impl FnOnce(&dyn verter_workspace::WorkspaceAccess, &str) -> Option<Arc<str>>,
    ) -> Option<Arc<str>> {
        let workspace = self.workspace.read();
        // An ambient virtual canonical (`ambient:/<project-tag>/<canonical>`)
        // IS the scheduler / dep-graph file id of a registered ambient lib.
        // It is served from the ambient registry, which is the content
        // authority for that id; the plain registration canonical stays
        // invisible to `read_file` (a user file at that path shadows the
        // lib instead).
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((project, canonical)) =
            verter_workspace::parse_ambient_virtual_canonical_id(canonical_id)
        {
            return workspace.read_ambient_lib(project, canonical.as_ref());
        }
        read(workspace.as_ref(), canonical_id)
    }
}

impl VerterHost {
    /// Read-only access to the host's configuration.
    ///
    /// Consumers (LSP hover provenance, MCP diagnostics, etc.) use this
    /// to check flags like `audit_enabled` or `footprint_capture` without
    /// threading them at construction time.
    #[must_use]
    pub fn config(&self) -> &HostConfig {
        &self.config
    }

    /// The host-level language classification authority (static
    /// registry × project capability snapshot). Session-level consumers
    /// resolve a path's [`verter_language::FileLanguage`] through this,
    /// never through ad-hoc extension checks.
    #[must_use]
    pub fn language_classifier(&self) -> &crate::framework::HostLanguageClassifier {
        &self.language_classifier
    }

    /// The extension probe order for resolving module references against a
    /// caller-provided known-file set: the bare specifier, the script
    /// extensions, then the framework carriers this host composed, in the
    /// adapters' DECLARED probe-rank order. Carrier MEMBERSHIP comes from
    /// the composed admission (an unadmitted vertical's extension is never
    /// probed), while carrier ORDER is each descriptor's explicit
    /// `carrier_probe_rank` — deliberately NOT the classifier's
    /// `carrier_extensions()` order, which is the longest-suffix-first
    /// MATCHING order (a classification concern): extension probing is
    /// first-match-wins resolution, so a same-stem `.vue`/`.svelte`
    /// collision resolves by declared rank, not by suffix length. The
    /// native and browser bindings default to this list instead of spelling
    /// their own.
    #[must_use]
    pub fn known_dependency_extensions(&self) -> Vec<String> {
        const SCRIPT_EXTENSIONS: [&str; 9] = [
            "", ".ts", ".tsx", ".js", ".jsx", ".mts", ".mjs", ".cts", ".cjs",
        ];
        SCRIPT_EXTENSIONS
            .iter()
            .map(|extension| (*extension).to_string())
            .chain(self.framework_services.carrier_probe_extensions())
            .collect()
    }

    /// The typed framework options this host was constructed with — the
    /// admission set the composed framework services, the classifier,
    /// and the grammar authority all derive from. Read-only for the
    /// host's lifetime: request-specific options cannot mutate this
    /// host-scoped configuration; a different admission is a different
    /// host.
    #[must_use]
    pub fn framework_options(&self) -> &crate::framework::FrameworkOptions {
        self.framework_services.options()
    }

    /// The platform-services profile bound at construction: which
    /// io/time/scheduling/persistence/process routes this host
    /// received, its execution-host kind, and the engine version every
    /// exposed product of this host carries. Browser exports bind
    /// their execution host and engine version through this accessor.
    #[must_use]
    pub fn platform_services(&self) -> &crate::platform_services::PortableHostServices {
        &self.platform_services
    }

    /// The cooperative drive adapter threading cancellation and yield
    /// points through the scheduler execution contract that the
    /// `ensure_loaded` seam submits and pumps through. The hook is a
    /// constructor-time choice: an embedding runtime with a
    /// single-threaded worker installs its yield hook through
    /// [`HostConfig::cooperative_yield`](crate::types::HostConfig::cooperative_yield)
    /// and cancels through this accessor; a host constructed without
    /// one drives with [`InlineYield`](crate::cooperative_scheduler::InlineYield),
    /// behaviourally identical to driving the scheduler directly.
    #[must_use]
    pub fn cooperative_drive(&self) -> &crate::cooperative_scheduler::CooperativeSchedulerAdapter {
        &self.cooperative_drive
    }

    /// Create a new host backed by the given workspace.
    ///
    /// The workspace provides file reads, import resolution, and edge
    /// recording through the
    /// [`WorkspaceAccess`](verter_workspace::WorkspaceAccess) trait.
    pub fn new(config: HostConfig, workspace: Arc<dyn verter_workspace::WorkspaceAccess>) -> Self {
        Self::new_with_scheduler_config(
            config,
            workspace,
            verter_scheduler::scheduler::SchedulerConfig::default(),
        )
    }

    /// Create a new host with an explicit [`SchedulerConfig`].
    ///
    /// Each call constructs worker pools at the configured production sizes.
    /// Corpus harnesses that need process-local reuse inject an explicit shared
    /// test worker substrate instead of changing those sizes.
    pub fn new_with_scheduler_config(
        config: HostConfig,
        workspace: Arc<dyn verter_workspace::WorkspaceAccess>,
        scheduler_config: verter_scheduler::scheduler::SchedulerConfig,
    ) -> Self {
        Self::new_with_scheduler_config_and_worker_pool_source(
            config,
            workspace,
            scheduler_config,
            HostWorkerPoolSource::Fresh,
            MemoFamilyBound::Production,
            SchedulerDriver::Thread,
        )
    }

    /// Create a fresh host shell using an explicitly shared test worker
    /// substrate.
    ///
    /// Only the three execution pools are shared. The workspace, scheduler and
    /// driver, semantic caches, audit/request state, and declaration-lowering
    /// service are reconstructed for every call.
    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    pub fn new_with_test_worker_pools(
        config: HostConfig,
        workspace: Arc<dyn verter_workspace::WorkspaceAccess>,
        worker_pools: Arc<crate::TestHostWorkerPools>,
    ) -> Self {
        worker_pools.assert_compatible(&config);
        let scheduler_config = worker_pools.scheduler_config.clone();
        Self::new_with_scheduler_config_and_worker_pool_source(
            config,
            workspace,
            scheduler_config,
            HostWorkerPoolSource::Shared(worker_pools),
            MemoFamilyBound::Production,
            SchedulerDriver::Thread,
        )
    }

    fn new_with_scheduler_config_and_worker_pool_source(
        config: HostConfig,
        workspace: Arc<dyn verter_workspace::WorkspaceAccess>,
        scheduler_config: verter_scheduler::scheduler::SchedulerConfig,
        worker_pool_source: HostWorkerPoolSource,
        memo_family_bound: MemoFamilyBound,
        scheduler_driver: SchedulerDriver,
    ) -> Self {
        // A build without optional capture cannot record audits, timings or
        // footprints: the request-time flags would carry nothing.
        let config = crate::capture::normalize_host_config(config);
        #[cfg(test)]
        configure_workspace_test_projects(workspace.as_ref());
        #[cfg(target_arch = "wasm32")]
        let _ = &worker_pool_source;
        #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
        let test_worker_pool_lease = match &worker_pool_source {
            HostWorkerPoolSource::Fresh => None,
            HostWorkerPoolSource::Shared(worker_pools) => {
                Some(worker_pools.acquire_scheduler_shell())
            }
        };

        // Register the session-side "clear all install_tls slots"
        // hook with the scheduler's substrate registry. Idempotent
        // across hosts; the scheduler crate uses a `OnceLock` and
        // silently observes that the hook is already registered on
        // subsequent host constructions.
        verter_type_engine::request_context::install_clear_tls_hook();

        // The workspace-scoped services, attached to the initial workspace
        // through the same route every later swap uses.
        let task_registry = verter_execution::tasks::TaskRegistry::default();
        let workspace_services = WorkspaceServices::new(&config, task_registry.clone());
        workspace_services.attach(workspace.as_ref());
        let engine_policy = engine_policy_for(&config);

        let workspace_lock = Arc::new(parking_lot::RwLock::new(workspace));

        // Constructed before the scheduler so the stage executor can share
        // the host's provenance counters (`carrier_parses` / `sfc_parses`
        // are bumped on rayon workers where no capture-token TLS exists).
        let provenance = Arc::new(crate::meta_provenance::MetaProvenance::default());
        let instance_id = next_host_instance_id();
        let registered_source_authority = Arc::new(
            verter_language::registered_source_authority::RegisteredSourceAuthority::new()
                .expect("registered source authority"),
        );
        let carrier_grammar_authority = Arc::new(
            verter_language::carrier_grammar::CarrierGrammarAuthority::new()
                .expect("carrier grammar authority"),
        );
        // Seed the live grammar registry from the composed framework
        // capability catalog. The catalog projects the compiler's frontend
        // `CarrierFrontend` registrations — the SOLE grammar authority — so
        // the host enumerates no frameworks of its own: a framework added to
        // that catalog registers itself here, and one removed upstream stops
        // being claimed here. A catalog row without a registered grammar
        // fact fails construction loudly, never a silently skipped row.
        // The composition runs under the typed framework options, so an
        // unadmitted vertical registers no grammar here either — its
        // sources fail closed at this authority instead of half-existing.
        let framework_services =
            std::sync::Arc::new(crate::framework::HostServices::composed(&config.framework));
        framework_services
            .capabilities()
            .register_all(&carrier_grammar_authority)
            .unwrap_or_else(|error| {
                panic!("register composed capability-catalog carrier grammars: {error:?}")
            });
        let carrier_publication_store = Arc::new(
            crate::carrier_publication_store::CarrierPublicationStore::with_provenance(
                Arc::clone(&registered_source_authority),
                Arc::clone(&carrier_grammar_authority),
                Arc::clone(&provenance),
                task_registry.clone(),
            ),
        );
        let registered_envelope_ingest = Arc::new(parking_lot::Mutex::new(FxHashMap::default()));

        // The host's language classification authority. The capability
        // snapshot is empty: no capability producer exists in the session
        // yet, so host-gated classification equals the static registry
        // resolution until one lands. The framework admission is the SAME
        // typed options the framework services composed under, so the two
        // authorities cannot disagree about which verticals exist.
        let language_classifier =
            crate::framework::HostLanguageClassifier::with_built_in_registry_and_options(
                crate::framework::ProjectCapabilitySnapshot::empty(),
                &config.framework,
            );
        // The classifier is the host's watch surface and the language
        // server's advertised framework surface, so it must classify exactly
        // the carriers the composed services registered. Without this the two
        // could drift: an extension classified as a carrier the catalog never
        // registered would be watched but unservable, and a registered carrier
        // the classifier never resolves would be served but unwatched. Both
        // fail construction instead.
        framework_services.assert_classifier_agrees(&language_classifier);

        // The platform-services profile this target requires. Bound
        // before the scheduler seam so the seam's compiled transport
        // choice is verified against the recorded inventory — a seam
        // edit that diverges from the profile fails host construction
        // on the affected target instead of drifting silently.
        let platform_services = crate::platform_services::PortableHostServices::current();
        if cfg!(target_arch = "wasm32") {
            platform_services
                .verify_browser_closure()
                .expect("wasm32 host must bind a browser-admissible route set");
        }

        // Host-owned framework script-fact caches, built ONCE here.
        let framework_script_caches =
            std::sync::Arc::new(crate::framework::script_facts::FrameworkScriptCaches::new());

        #[cfg(test)]
        let source_load_gate = Arc::new(crate::host_test_force::SourceLoadGate::default());
        let scheduler = {
            let executor = Arc::new(host_executor::HostStageExecutor::new(
                config.clone(),
                Arc::clone(&workspace_lock),
                Arc::clone(&provenance),
                Arc::clone(&registered_source_authority),
                Arc::clone(&carrier_grammar_authority),
                Arc::clone(&carrier_publication_store),
                crate::carrier_publication_store::HostInstanceId::new(instance_id),
                Arc::clone(&registered_envelope_ingest),
            ));
            let loader = Arc::new(WorkspaceSourceLoader {
                #[cfg(test)]
                source_load_gate: Arc::clone(&source_load_gate),
                workspace: Arc::clone(&workspace_lock),
                language_classifier: language_classifier.clone(),
            });
            // Native spawns a driver thread; WASM uses sync mode
            // (wait_or_drive on the host drives stages inline).
            #[cfg(not(target_arch = "wasm32"))]
            {
                // The host constructs and injects the scheduler's worker
                // pools — the scheduler owns no pool construction
                // (mirrors the `HostCpuPool::new` injection pattern
                // below). The two scheduler pools (CpuWorker/IoWorker)
                // coexist with the host coordinator pool (`HostCpuPool`,
                // tagged External) under the dual-pool isolation
                // invariant: host-coordinator work never runs scheduler
                // stage work, and scheduler stage workers never run the
                // outer batch fan-out. CPU and IO transport bounds are
                // sized from the SAME resolved DAG budget the scheduler
                // admits against so neither pool becomes a second
                // admission authority.
                let (scheduler_cpu_pool, scheduler_io_pool) = match &worker_pool_source {
                    HostWorkerPoolSource::Fresh => {
                        let budget = scheduler_config.resolved_dag_budget();
                        (
                            verter_scheduler::SchedulerCpuPool::new(
                                scheduler_config.cpu_threads,
                                budget.cpu as usize,
                            ),
                            verter_scheduler::SchedulerIoPool::new(
                                scheduler_config.io_threads,
                                budget.io as usize,
                            ),
                        )
                    }
                    #[cfg(any(test, feature = "test-support"))]
                    HostWorkerPoolSource::Shared(worker_pools) => (
                        Arc::clone(&worker_pools.scheduler_cpu_pool),
                        Arc::clone(&worker_pools.scheduler_io_pool),
                    ),
                };
                let scheduler = match scheduler_driver {
                    SchedulerDriver::Thread => {
                        verter_scheduler::scheduler::Scheduler::with_executor_and_task_registry(
                            scheduler_config,
                            loader,
                            executor,
                            scheduler_cpu_pool,
                            scheduler_io_pool,
                            task_registry.clone(),
                        )
                    }
                    #[cfg(test)]
                    SchedulerDriver::Caller => {
                        verter_scheduler::scheduler::Scheduler::new_sync_with_executor_and_task_registry(
                            scheduler_config,
                            loader,
                            executor,
                            scheduler_cpu_pool,
                            scheduler_io_pool,
                            task_registry.clone(),
                        )
                    }
                };
                platform_services
                    .verify_scheduling_route(
                        crate::platform_services::ServiceRoute::ThreadedSchedulerPools,
                    )
                    .expect("native scheduler seam must match the bound platform profile");
                #[cfg(any(test, feature = "test-support"))]
                if let HostWorkerPoolSource::Shared(worker_pools) = &worker_pool_source {
                    worker_pools.record_scheduler_shell_created();
                }
                scheduler
            }
            #[cfg(target_arch = "wasm32")]
            {
                let _ = scheduler_driver;
                let scheduler = verter_scheduler::scheduler::Scheduler::new_sync_with_executor_and_task_registry(
                    scheduler_config,
                    loader,
                    executor,
                    task_registry.clone(),
                );
                platform_services
                    .verify_scheduling_route(
                        crate::platform_services::ServiceRoute::InlineDriveScheduler,
                    )
                    .expect("wasm scheduler seam must match the bound platform profile");
                scheduler
            }
        };

        // The composition root mints the one execution-task registry — the
        // cycle authority every layer whose producers may wait on one
        // another shares — and composes the project store over it. The
        // engine grants stay here: the root lends them to the request
        // attachment alone.
        // The host builds every fact set under its workspace's fact policy,
        // so the resolution witnesses the workspace seals are compatible with
        // every set the host builds around them.
        let fact_policy = workspace_lock.read().fact_policy();
        let (project_type_store, engine_grants) =
            crate::project_type_store::ProjectTypeStore::compose(
                Arc::clone(&provenance),
                task_registry.clone(),
                memo_family_bound,
                fact_policy,
            );
        let project_type_store = Arc::new(project_type_store);
        // Retained artifacts own their canonical's freshness evidence in the
        // workspace they are built from.
        project_type_store
            .indexed()
            .install_freshness_readers(workspace_lock.read().freshness_readers());
        // Pull RouteDb / ImportedRootDb handles from the project-type-store
        // BEFORE constructing the resolver runtime so the runtime borrows
        // the project-shared `Arc`s. This keeps
        // `host.project_type_store.routes_handle()` and
        // `host.resolver.runtime.routes_handle()` `Arc::ptr_eq`-equal —
        // resolver hot-path mutations land on the same DB the project
        // store exposes.
        let routes_handle = project_type_store.routes_handle();
        let imported_roots_handle = project_type_store.imported_roots_handle();
        // Install the host-level test audit hook on the FileArtifactStore so
        // fresh `insert`s bump `total_shallow_processes` + `loaded_files`
        // cumulatively across requests on this host. Test-only;
        // production builds compile without this block.
        #[cfg(any(test, feature = "test-support"))]
        let test_force = Arc::new(crate::host_test_force::TestForceKnobs {
            #[cfg(test)]
            source_load_gate,
            ..Default::default()
        });
        #[cfg(test)]
        project_type_store
            .indexed()
            .install_test_audit_hook(Arc::clone(&test_force.audit));
        // Mirror the relevant `HostConfig` flags into the substrate's
        // `AuditConfig` snapshot. The substrate-side flag is what
        // `AuditRequestRegistration::new` and the sampler thread read,
        // so the wire-up MUST happen here at construction time.
        #[cfg(feature = "semantic-observe")]
        let audit_config = verter_audit::AuditConfig {
            audit_timing_capture: config.audit_timing_capture,
            ..verter_audit::AuditConfig::default()
        };
        #[cfg(any(test, feature = "test-support"))]
        let scratch_cache_capacity = config.typeinfo_scratch_cache_capacity;
        // Source the live session query profile from the config (NOT a
        // hardcoded value) and capture the resource-policy-driven pool
        // descriptors BEFORE `config` is moved into the struct.
        let query_profile = config.query_profile;
        let decl_lowering_policy = config.resource_policy.decl_lowering;
        // Build (or, under a lazy spawn policy, defer building) the
        // host-owned CPU pool from the SINGLE resolved policy. The legacy
        // `host_cpu_threads` scalar already fed `resolved_host_cpu_pool_policy`:
        // `None` / `Some(0)` keep the structured size (default
        // `AvailableParallelism`); `Some(n>0)` pins `Fixed(n)`. A positive
        // worker count is guaranteed by `PoolSize::resolve`, so
        // `HostCpuPool::new`'s positive-thread assertion never fires.
        #[cfg(not(target_arch = "wasm32"))]
        let host_cpu_pool = match &worker_pool_source {
            HostWorkerPoolSource::Fresh => {
                let policy = config.resolved_host_cpu_pool_policy();
                let threads = policy.size.resolve();
                match policy.spawn {
                    crate::types::PoolSpawn::Eager => verter_scheduler::HostCpuPool::new(threads),
                    crate::types::PoolSpawn::LazyOnFirstUse => {
                        verter_scheduler::HostCpuPool::new_lazy(threads)
                    }
                }
            }
            #[cfg(any(test, feature = "test-support"))]
            HostWorkerPoolSource::Shared(worker_pools) => Arc::clone(&worker_pools.host_cpu_pool),
        };
        // The cooperative drive adapter the load seam uses. Built from
        // the constructor-time yield hook: `None` selects the inline
        // hook, so a host constructed without an embedding-runtime
        // hook drives behaviourally identically to the scheduler's own
        // contracts.
        let cooperative_drive = config
            .cooperative_yield
            .clone()
            .map(crate::cooperative_scheduler::CooperativeSchedulerAdapter::with_yield_hook)
            .unwrap_or_default();
        // The request attachment shares the registry-owned surface stores and
        // receives the root's engine grants — the output lease and the
        // surface-claim authority; it constructs none of them.
        let session_attachment = crate::session_attachment::SessionAttachment::new(
            framework_services.framework_registry(),
            engine_grants.output_lease,
            engine_grants.surface_claims,
        );
        let host = Self {
            #[cfg(any(test, feature = "test-support"))]
            source_input_leases: crate::resolver_core::request_inputs::InputArtifactLeases::default(),
            #[cfg(any(test, feature = "test-support"))]
            direct_request_snapshot: std::sync::OnceLock::new(),

            instance_id,
            config,
            carrier_publication: crate::carrier_publication_store::CarrierPublicationHostHandles {
                source_authority: registered_source_authority,
                grammar_authority: carrier_grammar_authority,
                publication_store: carrier_publication_store,
                envelope_ingest: registered_envelope_ingest,
            },
            block_content: crate::block_content::BlockContentHostLane::default(),
            task_registry: task_registry.clone(),
            language_classifier,
            workspace: workspace_lock,
            workspace_services,
            engine_policy,
            alias_to_canonical: default_shared(FxHashMap::default()),
            tick: std::sync::atomic::AtomicU64::new(1),
            profile_access_clock: std::sync::atomic::AtomicU64::new(1),
            store_view_epoch: std::sync::atomic::AtomicU64::new(1),
            load_generation: std::sync::atomic::AtomicU64::new(0),
            store_view_manager: crate::resolver_store::StoreViewManager::with_registry(task_registry.clone()),
            last_const_prop_overrides: default_shared(rustc_hash::FxHashMap::default()),
            metrics: HostMetrics::default(),
            scheduler,
            platform_services,
            cooperative_drive,
            provenance,
            resolver: HostResolverState::new(
                routes_handle,
                imported_roots_handle,
                task_registry.clone(),
            ),
            query_profile: parking_lot::Mutex::new(query_profile),
            typeinfo_issued_refs: parking_lot::Mutex::default(),
            project_type_store,
            request_id_counter: std::sync::atomic::AtomicU64::new(0),
            #[cfg(feature = "semantic-observe")]
            host_audit_runtime: Arc::new(crate::host_audit_runtime::HostAuditRuntime::new(
                audit_config,
            )),
            // `usize::MAX` is the "unobserved" sentinel. A real worker
            // overwrites this with either its host-pool id or `usize::MAX`
            // again if no token is installed (the regression case).
            #[cfg(test)]
            compile_one_host_cpu_pool_token: std::sync::atomic::AtomicUsize::new(usize::MAX),
            #[cfg(test)]
            materialize_seam_hook: parking_lot::Mutex::new(None),
            #[cfg(test)]
            flight_retry_seam_hook: parking_lot::Mutex::new(None),
            #[cfg(test)]
            compile_publish_seam_hook: parking_lot::Mutex::new(None),
            #[cfg(test)]
            compile_input_seam_hook: parking_lot::Mutex::new(None),
            #[cfg(test)]
            #[cfg(test)]
            raw_snapshot_template_join_seam_hook: parking_lot::Mutex::new(None),
            #[cfg(test)]
            template_persist_seam_hook: parking_lot::Mutex::new(None),
            #[cfg(test)]
            narrowed_scope_serve_seam_hook: parking_lot::Mutex::new(None),
            #[cfg(test)]
            compile_blockers_serve_seam_hook: parking_lot::Mutex::new(None),
            #[cfg(test)]
            parse_env_override: parking_lot::Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            typeinfo_scratch_cache: parking_lot::Mutex::new(match scratch_cache_capacity {
                Some(cap) => crate::typeinfo::scratch_cache::ScratchCache::with_capacity(cap),
                None => crate::typeinfo::scratch_cache::ScratchCache::with_default_capacity(),
            }),
            session_attachment,
            framework_services,
            framework_script_caches,
            #[cfg(not(target_arch = "wasm32"))]
            host_cpu_pool,
            decl_lowering: Arc::new(verter_semantic_source::decl_lowering::DeclLoweringService::new_with(
                matches!(
                    decl_lowering_policy.spawn,
                    crate::types::PoolSpawn::LazyOnFirstUse
                ),
                decl_lowering_policy.size.resolve(),
            )),
            relation_knobs: Arc::new(RelationHostKnobs::default()),
            #[cfg(any(test, feature = "test-support"))]
            augmentation_force_source_env_unobservable: std::sync::atomic::AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            flow_fault_injection:
                Arc::new(verter_type_engine::project_semantic_dispatch::flow_return::flow_admission_fault_injection::FlowAdmissionFaultKnobs::default()),
            #[cfg(any(test, feature = "test-support"))]
            test_force,
            #[cfg(any(test, feature = "test-support"))]
            compile_tier_prefetch_invocations: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
            _test_worker_pool_lease: test_worker_pool_lease,
        };
        #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
        if let HostWorkerPoolSource::Shared(worker_pools) = &worker_pool_source {
            worker_pools.record_host_shell_created();
        }
        host.ingest_injected_ambient_roots(None);
        host
    }

    /// Create a standalone host with an internal memory workspace.
    ///
    /// For backward compatibility with tests and simple use cases that
    /// don't need an external workspace. Creates a
    /// [`MemoryWorkspace`](verter_workspace::MemoryWorkspace) internally.
    pub fn new_standalone(config: HostConfig) -> Self {
        let workspace = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        Self::new(config, workspace)
    }

    /// Test support: a standalone host whose semantic family memo retains
    /// at most `memo_family_cap` families, fixed at construction. Eviction
    /// past the bound is the production FIFO eviction; only the bound is
    /// smaller, so a test overruns the memo without first answering the
    /// production bound's worth of distinct questions.
    #[cfg(any(test, feature = "test-support"))]
    pub fn new_standalone_with_memo_family_cap_for_test(
        config: HostConfig,
        memo_family_cap: usize,
    ) -> Self {
        let workspace = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        Self::new_with_scheduler_config_and_worker_pool_source(
            config,
            workspace,
            verter_scheduler::scheduler::SchedulerConfig::default(),
            HostWorkerPoolSource::Fresh,
            MemoFamilyBound::ForTest(memo_family_cap),
            SchedulerDriver::Thread,
        )
    }

    /// TEST-ONLY: a standalone host whose scheduler starts no driver thread
    /// ([`SchedulerDriver::Caller`]). Its worker pools are the production
    /// ones; admitted work dispatches only where the calling thread pumps.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn new_standalone_caller_driven_for_test(config: HostConfig) -> Self {
        let workspace = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        Self::new_with_scheduler_config_and_worker_pool_source(
            config,
            workspace,
            verter_scheduler::scheduler::SchedulerConfig::default(),
            HostWorkerPoolSource::Fresh,
            MemoFamilyBound::Production,
            SchedulerDriver::Caller,
        )
    }

    /// TEST-ONLY: a standalone host over an in-memory workspace whose
    /// configured projects are PARSED from tsconfig sources. Each
    /// `(root, tsconfig_json)` pair is written to `{root}/tsconfig.json`
    /// and loaded through the real tsconfig loader (`extends`-aware,
    /// effective-option canonicalising), so a test drives strictness the
    /// way a user does — through `compilerOptions` — and the options reach
    /// the env-hash tables and the dispatch through the production
    /// project publication path.
    #[cfg(test)]
    pub(crate) fn new_standalone_with_tsconfig_projects(
        config: HostConfig,
        projects: &[(&str, &str)],
    ) -> Self {
        let workspace = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        let configs: Vec<verter_session_query::resolution::IdeProjectConfig> = projects
            .iter()
            .map(|(root, tsconfig_json)| {
                let root = root.trim_end_matches('/').to_string();
                let tsconfig_path = format!("{root}/tsconfig.json");
                workspace.inject_file(tsconfig_path.clone(), Arc::from(*tsconfig_json));
                verter_workspace::configured_ide_project(
                    &*workspace,
                    root.clone(),
                    root,
                    &tsconfig_path,
                )
            })
            .collect();
        let host = Self::new(config, workspace);
        host.configure_projects(configs);
        host
    }

    /// Create a standalone host with an explicit [`SchedulerConfig`].
    ///
    /// See [`Self::new_with_scheduler_config`] for the rationale.
    pub fn new_standalone_with_scheduler_config(
        config: HostConfig,
        scheduler_config: verter_scheduler::scheduler::SchedulerConfig,
    ) -> Self {
        let workspace = Arc::new(verter_workspace::MemoryWorkspace::new(
            verter_workspace::MemoryOptions::default(),
        ));
        Self::new_with_scheduler_config(config, workspace, scheduler_config)
    }

    /// Get a clone of the workspace `Arc`.
    ///
    /// **Mutator caution:** mutator methods on the returned trait object
    /// (`notify_upsert`, `notify_close`, `notify_delete`,
    /// `set_exact_resolutions`, `configure_resolver`, `set_workspace`,
    /// etc.) bypass the host-side cache cascade — go through the
    /// dedicated wrappers (`host.notify_upsert(...)`,
    /// `host.notify_close(...)`, `host.set_exact_resolutions(...)`,
    /// `host.configure_projects(...)`) instead.
    ///
    /// Demoted to `pub(crate)` so external crates cannot reach mutators
    /// directly. External read consumers go through
    /// [`Self::workspace_read`] which returns the narrower
    /// `Arc<dyn WorkspaceRead>` trait object covering only file-access
    /// methods. Trait upcasting (Rust 1.86+) makes
    /// `Arc<dyn WorkspaceAccess>` → `Arc<dyn WorkspaceRead>` lock-free.
    pub(crate) fn workspace(&self) -> Arc<dyn verter_workspace::WorkspaceAccess> {
        self.workspace.read().clone()
    }

    /// Public read-only workspace access.
    ///
    /// Returns the narrower
    /// [`WorkspaceRead`](verter_workspace::WorkspaceRead) trait object
    /// covering all file-access methods. Mutators (`notify_close`,
    /// `notify_upsert`, `configure_projects`, `set_exact_resolutions`,
    /// `upsert`, etc.) are reachable only via host wrappers that run the
    /// cache-cascade discipline; direct `WorkspaceAccess` mutator calls
    /// are gated behind `pub(crate) workspace()` and not callable from
    /// external crates.
    ///
    /// The `WorkspaceAccess: WorkspaceRead` supertrait bound (Rust 1.86+
    /// trait upcasting) makes this a lock-free `Arc` clone + upcast — no
    /// separate adapter or tracing layer.
    #[must_use]
    pub fn workspace_read(&self) -> Arc<dyn verter_workspace::WorkspaceRead> {
        self.workspace.read().clone() as Arc<dyn verter_workspace::WorkspaceRead>
    }

    /// Test-only host audit view.
    ///
    /// Exposes cumulative loaded-files / total-reads / total-shallow-
    /// processes / total-lowerings counters for read-once /
    /// shallow-first / lazy-expansion tests. Gated by bare
    /// `#[cfg(test)]`; production builds compile without this method
    /// (no Cargo feature involved).
    #[cfg(test)]
    #[must_use]
    pub fn audit(&self) -> crate::host_test_audit::HostTestAudit<'_> {
        crate::host_test_audit::HostTestAudit::new(
            &self.test_force.audit,
            self.project_type_store.semantic_graph(),
        )
    }

    /// Test-only dispatch counter view.
    ///
    /// Returns a
    /// [`DispatchCounter`](crate::host_test_audit::DispatchCounter) with
    /// `family_cold(&key)` / `family_warm(&key)` accessors for
    /// cache-discipline tests. Counters are thread-local and monotonic;
    /// tests sample baselines and deltas across paired queries.
    #[cfg(test)]
    #[must_use]
    pub fn dispatch_counter(&self) -> crate::host_test_audit::DispatchCounter {
        crate::host_test_audit::DispatchCounter
    }

    /// Test-only per-key dispatch trace.
    ///
    /// Reads the warm cache to produce a
    /// [`DispatchTrace`](crate::host_test_audit::DispatchTrace) whose
    /// `path_decomposition()` enumerates each hop and the projection
    /// mode the cache carries for that hop. Intended for terminal-mode-
    /// only-expansion tests.
    ///
    /// For `ProjectPath` keys the decomposition has one entry per
    /// prefix length; for other variants it has a single terminal entry.
    #[cfg(test)]
    #[must_use]
    pub fn dispatch_trace_for(
        &self,
        key: &verter_type_engine::semantic_query::SemanticQueryKey,
    ) -> crate::host_test_audit::DispatchTrace {
        crate::host_test_audit::DispatchTrace::from_key(
            self.project_type_store.semantic_graph(),
            key,
        )
    }

    /// Test / arch-guard [`ProjectSemanticDispatch`] accessor for
    /// dispatch tests.
    ///
    /// Production callers route dispatch through the component-meta
    /// resolver and engine; tests construct a hermetic host and
    /// dispatch directly via this accessor to exercise the
    /// cache-discipline / read-once / terminal-mode-only-expansion
    /// invariants without going through the surface materialiser.
    ///
    /// Visible to integration tests (no `#[cfg(test)]` gate) so the
    /// `tests/cases` dispatch suites can drive query dispatch from a
    /// hermetic host. The accessor's contract is arch-guard /
    /// test-fixture; production resolver code MUST NOT construct this
    /// dispatcher directly — it goes through the component-meta
    /// resolver / engine. The accessor's existence is a documented
    /// test-bridge, not a public-API stability promise.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn semantic_dispatch(
        &self,
    ) -> verter_type_engine::project_semantic_dispatch::ThreadDispatch<
        '_,
        crate::resolver_core::HostCapabilities,
    > {
        verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::new(self)
    }

    /// Run one base-lane operation through a sealed request-bound context.
    pub(crate) fn with_base_resolver_context<R, M: verter_audit::observe::ObserveExec>(
        &self,
        operation: impl FnOnce(
            &dyn verter_type_engine::resolver_core::ResolverContext<
                crate::resolver_core::HostCapabilities<M>,
            >,
        ) -> R,
    ) -> R {
        let base = self.resolver_store_view_read().into_cold_seed_view();
        let overlay = std::sync::Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
        let ctx = crate::resolver_core::HostResolverContext::from_cold_seed(self, &base, overlay);
        operation(&ctx)
    }

    /// Access the project-global type-resolution cache root.
    ///
    /// Owned exclusively by the host; shared through an `Arc` so
    /// downstream cache consumers can hold stable references without
    /// taking the host lock.
    pub fn project_type_store(&self) -> &Arc<crate::project_type_store::ProjectTypeStore> {
        &self.project_type_store
    }

    /// Reference to the host-owned CPU pool used by every host batch
    /// API's outer coordinator (`compile_many` and the component-meta
    /// batch both fan out on it through the host batch coordinator).
    ///
    /// The pool's spawn timing + worker count come from the resolved
    /// [`crate::types::HostConfig::resolved_host_cpu_pool_policy`] (the
    /// legacy `host_cpu_threads` scalar feeds it). Under the default /
    /// `lsp_interactive` policy the workers spawn eagerly at construction;
    /// under `batch_typecheck` they spawn lazily on the first batch
    /// `install`. Either way the pool is reused across every batch call.
    /// Distinct from the scheduler's own CPU pool — see
    /// [`verter_scheduler::HostCpuPool`] for the dual-pool isolation
    /// invariant.
    ///
    /// Not present on `wasm32` — `compile_many` is gated behind
    /// `#[cfg(not(target_arch = "wasm32"))]` and the host-pool field
    /// is gated alongside it.
    ///
    /// Crate-internal: the host pool is a batch-coordination
    /// implementation detail. Downstream crates that need to size the
    /// pool should pass `HostConfig::host_cpu_threads` at host
    /// construction (exposed end-to-end through
    /// `FfiHostConfig::host_cpu_threads` and
    /// `NapiHostConfig::hostCpuThreads`); they should not reach into
    /// the pool itself. Narrowing this visibility prevents
    /// dual-pool-isolation regressions where a downstream consumer
    /// could route its own CPU work onto the batch-coordinator pool
    /// (which would defeat the isolation invariant). Test code
    /// in this crate reads the pool through `host.host_cpu_pool()`
    /// for the `pool_id` token assertion.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub(crate) fn host_cpu_pool(&self) -> &Arc<verter_scheduler::HostCpuPool> {
        &self.host_cpu_pool
    }

    /// Process-unique identity of this fresh host shell.
    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    #[must_use]
    pub fn test_instance_id(&self) -> u64 {
        self.instance_id
    }

    /// Identities of the scheduler CPU, scheduler I/O, and host coordinator
    /// pools used by this host.
    #[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
    #[must_use]
    pub fn test_worker_pool_ids(&self) -> crate::TestHostWorkerPoolIds {
        let (scheduler_cpu, scheduler_io) = self.scheduler.test_worker_pool_ids();
        crate::TestHostWorkerPoolIds {
            scheduler_cpu,
            scheduler_io,
            host_cpu: self.host_cpu_pool.pool_id(),
        }
    }

    /// The host's batch-coordinator primitive, bound to the host-owned
    /// coordinator pool.
    ///
    /// Every host/runtime batch fan-out (component-meta batch, batch
    /// SFC compile) routes its outer wait through the returned
    /// [`crate::host_batch_coordinator::HostBatchCoordinator`] so the
    /// coordinator wait runs on the dedicated coordinator pool, never on
    /// the scheduler's stage-execution pool. This is the single
    /// host-side coordination rule; call sites must not re-implement an
    /// ad-hoc `host_cpu_pool().install(...)` fan-out.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub(crate) fn batch_coordinator(
        &self,
    ) -> crate::host_batch_coordinator::HostBatchCoordinator<'_> {
        crate::host_batch_coordinator::HostBatchCoordinator::new(self.host_cpu_pool())
    }

    /// wasm32 batch coordinator: there is no coordinator pool, so the
    /// returned primitive runs every batch inline / sequentially with
    /// identical observable ordering.
    #[cfg(target_arch = "wasm32")]
    #[must_use]
    pub(crate) fn batch_coordinator(
        &self,
    ) -> crate::host_batch_coordinator::HostBatchCoordinator<'_> {
        crate::host_batch_coordinator::HostBatchCoordinator::new()
    }

    /// Env-hash bundle (R21) attached to a [`HostStoreView`] at
    /// view-build time. Returns the workspace-default env-hash bundle
    /// composed from the workspace's parser fingerprint + resolve
    /// extensions + project-less identity. Per-canonical resolution
    /// uses [`Self::host_view_env_hashes_for`] instead so multi-project
    /// workspaces can pick the right project context.
    pub(crate) fn host_view_env_hashes(&self) -> crate::session_view::EnvHashes {
        let env = env_hashes_from_array(self.workspace().workspace_default_env_hash_array());
        self.apply_parse_env_override(env)
    }

    /// Test-only live parse-env override application — see the
    /// [`Self::parse_env_override`] field docs. Identity in production
    /// builds.
    fn apply_parse_env_override(
        &self,
        env: crate::session_view::EnvHashes,
    ) -> crate::session_view::EnvHashes {
        #[cfg(test)]
        if let Some(parse_env_hash) = *self.parse_env_override.lock() {
            return crate::session_view::EnvHashes {
                parse_env_hash,
                ..env
            };
        }
        env
    }

    /// Project identity (R21) attached to a [`HostStoreView`] at
    /// view-build time. Returns the workspace-default project identity
    /// (the project-less identity carried by every published workspace);
    /// per-canonical resolution uses
    /// [`Self::host_view_project_identity_for`].
    pub(crate) fn host_view_project_identity(&self) -> crate::file_artifact_store::ProjectIdentity {
        crate::file_artifact_store::ProjectIdentity(
            self.workspace().workspace_default_project_identity_hash(),
        )
    }

    /// Per-canonical env-hash bundle.
    ///
    /// Maps `canonical` to its owning project via the published
    /// snapshot's configured roots, then discovered program membership (and
    /// finally fallback ownership), then looks up the
    /// project's env-hash array on `PublishedRoot::env_hashes_by_project`.
    /// Falls back to the workspace-default env-hash array when the
    /// canonical has no owning project (e.g. ambient libs, scratch
    /// canonicals, or a workspace that has not yet published a real
    /// snapshot).
    #[must_use]
    pub fn host_view_env_hashes_for(&self, canonical: &str) -> crate::session_view::EnvHashes {
        let workspace = self.workspace();
        let arr = self
            .resolve_project_for_canonical(canonical)
            .and_then(|p| workspace.env_hash_array_for_project(p))
            .unwrap_or_else(|| workspace.workspace_default_env_hash_array());
        self.apply_parse_env_override(env_hashes_from_array(arr))
    }

    /// The EFFECTIVE type-semantic compiler options (`strict` family,
    /// `exactOptionalPropertyTypes`, `noUncheckedIndexedAccess`, lib
    /// selection, target) of the project owning `canonical`.
    ///
    /// Resolves the owner exactly like [`Self::host_view_env_hashes_for`]
    /// (published snapshot, `owners_for_file().first()`) and reads the
    /// owner's parsed tsconfig option set from the same published
    /// snapshot the project's `type_env_hash` / `lib_env_hash` were
    /// composed from — so a consumer branching on these options branches
    /// on exactly the configuration its cache keys carry. Falls back to
    /// TypeScript's defaults ([`SemanticCompilerOptions::default`]) when
    /// the canonical has no owning project, matching the workspace-default
    /// env-hash array those canonicals key under.
    #[must_use]
    pub fn semantic_compiler_options_for(
        &self,
        canonical: &str,
    ) -> verter_session_query::resolution::SemanticCompilerOptions {
        let workspace = self.workspace();
        self.resolve_project_for_canonical(canonical)
            .and_then(|p| workspace.semantic_compiler_options_for_project(p))
            .unwrap_or_default()
    }

    /// TEST-ONLY: the live `parse_env_hash` dimension for `canonical`, as
    /// the sealed [`ParseEnvHash`](verter_session_query::facts::fact_cache::ParseEnvHash)
    /// newtype. Lets external test fixtures mirror the
    /// `instantiate_context_for` choke point's `file_backed(P)` keying
    /// WITHOUT opening the newtype's byte constructor — the wrapped value
    /// comes from the live host env, never from caller-supplied bytes, so
    /// the content-free-by-type seal holds. Gated on the documented
    /// `test-support` seam (`#[cfg(any(test, feature = "test-support"))]`) —
    /// the same gate the separate integration-test binary activates through
    /// the crate self-edge — so the sealed env-dimension accessor never
    /// compiles into a release build; it stays `pub` only so the external
    /// `tests/` integration crate can reach it under that seam.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn live_parse_env_dim_for_tests(
        &self,
        canonical: &str,
    ) -> verter_session_query::facts::fact_cache::ParseEnvHash {
        verter_session_query::facts::fact_cache::ParseEnvHash::from_env_hash(
            self.host_view_env_hashes_for(canonical).parse_env_hash,
        )
    }

    /// Per-canonical project identity.
    ///
    /// Maps `canonical` to its owning project via the published
    /// snapshot's configured roots, then discovered program membership (and
    /// finally fallback ownership), then looks up the
    /// project's identity hash on
    /// `PublishedRoot::project_identity_hashes`. Falls back to the
    /// workspace-default project identity when the canonical has no
    /// owning project.
    #[must_use]
    pub fn host_view_project_identity_for(
        &self,
        canonical: &str,
    ) -> crate::file_artifact_store::ProjectIdentity {
        let workspace = self.workspace();
        let hash = self
            .resolve_project_for_canonical(canonical)
            .and_then(|p| workspace.project_identity_hash_for_project(p))
            .unwrap_or_else(|| workspace.workspace_default_project_identity_hash());
        crate::file_artifact_store::ProjectIdentity(hash)
    }

    /// Resolve `canonical` to its owning project under the currently
    /// published workspace snapshot. Returns `None` when no snapshot is
    /// published yet, when no project claims the canonical, or when the
    /// workspace adapter does not maintain a published snapshot.
    ///
    /// Ambiguous owners (multi-project overlap) return the precedence-
    /// first entry — `WorkspaceSnapshot::owners_for_file` already orders
    /// owners by precedence (longest root first, Configured before
    /// Fallback, alphabetical tiebreak).
    #[must_use]
    pub fn resolve_project_for_canonical(
        &self,
        canonical: &str,
    ) -> Option<verter_session_query::resolution::ProjectId> {
        let root = self.workspace().published_root()?;
        self.project_for_canonical_in_snapshot(canonical, &root.snapshot)
    }

    /// IndexedReady for a declaration file whose source is a global/ambient
    /// contributor (`declare global` / `declare module`, a script's
    /// file-scope declaration, or an automatic lib). Ordinary `.ts` /
    /// export-only `.d.ts` stay on the shallow upsert path so cold/fence
    /// flights are not consumed at upsert.
    pub(crate) fn note_ambient_contributor(&self, canonical: &str, source: &str) {
        if !is_ambient_declaration_canonical(canonical) {
            return;
        }
        if !canonical.starts_with("ambient:/")
            && !crate::global_contributors::source_has_ambient_contribution(source)
            && !crate::global_contributors::source_may_have_file_scope_global_contribution(source)
        {
            return;
        }
        self.project_type_store()
            .indexed()
            .global_contributor_index()
            .note_pending_overlay_ambient(canonical);
    }

    /// Make the pending declaration files IndexedReady. Ordinary scripts stay
    /// cold until a population lookup.
    pub(crate) fn materialize_pending_declarations(&self) {
        self.materialize_pending_contributors(is_ambient_declaration_canonical);
    }

    /// Make the `selected` pending contributors IndexedReady.
    ///
    /// Each claims its file's index flight, whose leader may be loading the
    /// source under the admission fence, so this runs with the fence released.
    /// A load integrates and re-checks against the current source in its own
    /// fence turn, and an entry stays pending until it is indexed, so a reader
    /// meeting a contributor still in progress reads an incomplete population
    /// and indexes it too, joining the same flight. A fenced flight published
    /// nothing and nothing re-notes an unchanged file, so its entry stays for
    /// the next lookup.
    fn materialize_pending_contributors(&self, selected: impl Fn(&str) -> bool) {
        let _contributors = self
            .project_type_store()
            .indexed()
            .batch_global_contributors();
        let index = self
            .project_type_store()
            .indexed()
            .global_contributor_index();
        for (member, note) in index.pending_overlay_ambient_matching(selected) {
            let _ = self.ensure_loaded(&member);
            if self
                .ensure_indexed_ready_serve(&member)
                .is_none_or(|serve| serve.store_published)
            {
                index.settle_pending_overlay_ambient(&member, note);
            }
        }
    }

    /// An index flight's leader may be loading its source under the admission
    /// fence, so a thread holding the fence must not claim one, even when this
    /// call would be answered warm: another run reaches the same line cold.
    pub(crate) fn assert_index_claim_unfenced(&self, canonical: &str) {
        verter_debug_assert!(
            !self.block_content.admission_fence.is_owned_by_current_thread(),
            "a flight's leader loads source under the admission fence, so a holder must not claim one: {canonical}"
        );
    }

    /// Drain overlay `.ts` ambient / file-scope script contributors
    /// recorded at construction or upsert. Contribution collection calls
    /// this so a never-imported contributor is IndexedReady before the
    /// index scan, without a whole-program `read_file` on every edit and
    /// without consuming cold flights at upsert.
    pub(crate) fn ingest_program_ambient_roots(&self) {
        let _contributors = self
            .project_type_store()
            .indexed()
            .batch_global_contributors();
        self.ingest_injected_ambient_roots(None);
        self.ingest_configured_programs();
        self.materialize_pending_contributors(|_| true);
    }

    /// Classify changed injected members and make the declaration files among
    /// them IndexedReady.
    pub(crate) fn ingest_injected_ambient_roots(&self, except: Option<&str>) {
        let _contributors = self
            .project_type_store()
            .indexed()
            .batch_global_contributors();
        self.classify_injected_ambient_roots(except);
        self.materialize_pending_declarations();
    }

    /// Classify only changed injected members, recording each contributor
    /// as pending. Nothing here claims an index flight, so an upsert can run
    /// this under its admission fence and materialize the contributors after
    /// releasing it. The cursor is scoped to the attached workspace.
    pub(crate) fn classify_injected_ambient_roots(&self, except: Option<&str>) {
        // Upsert already owns admission when it reaches this cursor. Match
        // that order for standalone ingestion, whose evictions also publish
        // under admission, so neither path can wait on the other's lock.
        let _admission = self.block_content.admission_fence.lock();
        let index = self
            .project_type_store()
            .indexed()
            .global_contributor_index();
        #[cfg(test)]
        self.test_force.ambient_ingestion_cursor_hook.fire_once();
        let mut cursor = index.snapshot_ingestion_cursor();
        let workspace = self.workspace();
        let (revision, members) = if let Some(changes) = workspace.snapshot_changes_since(*cursor) {
            (Some(changes.revision), changes.members)
        } else {
            let revision = workspace.snapshot_revision();
            if revision.is_some() && *cursor == revision {
                return;
            }
            (
                revision,
                workspace
                    .snapshot_canonicals()
                    .into_iter()
                    .map(|canonical| verter_workspace::SnapshotMemberChange {
                        canonical,
                        present: true,
                    })
                    .collect(),
            )
        };
        for change in members {
            #[cfg(test)]
            index.note_snapshot_scan_visit();
            let member = change.canonical;
            if except == Some(member.as_str()) {
                continue;
            }
            index.retract_pending_overlay_ambient(&member);
            if !is_ambient_declaration_canonical(&member)
                && !is_ordinary_typescript_canonical(&member)
            {
                continue;
            }
            let Some(source) = workspace.read_file(&member) else {
                if !change.present {
                    // A snapshot tombstone may just invalidate a disk cache.
                    // Retract host state only when the workspace also has no
                    // active overlay or backing file for this canonical.
                    // Upsert already holds the document admission fence.
                    // Retire script content through the shared cache owners
                    // without entering the fenced document-remove wrapper.
                    self.project_type_store().evict_canonical(&member);
                    self.resolver.runtime.hard_evict_canonical(&member);
                    self.scheduler.remove(&member);
                    self.drop_all_per_canonical_compile_caches(&member);
                    self.bump_store_view_epoch();
                }
                continue;
            };
            if self
                .scheduler
                .try_get_source(&member)
                .is_some_and(|loaded| loaded.source != source)
            {
                self.evict_loaded_content(&member);
                self.project_type_store().evict_canonical(&member);
                self.resolver.runtime.evict_canonical(&member);
            }
            if is_ambient_declaration_canonical(&member) {
                self.note_ambient_contributor(&member, source.as_ref());
            } else if crate::global_contributors::source_has_ambient_contribution(source.as_ref())
                || crate::global_contributors::source_may_have_file_scope_global_contribution(
                    source.as_ref(),
                )
            {
                index.note_pending_overlay_ambient(&member);
            }
        }
        *cursor = revision;
    }

    /// Host-owned scratch cache for the typeinfo
    /// `evaluate_type_expression` test harness. Used internally by
    /// `evaluate_type_expression_with_audit` to memoise the
    /// `(scratch_uri → SemanticNodeId)` mapping for cacheable
    /// requests.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn scratch_cache(
        &self,
    ) -> &parking_lot::Mutex<crate::typeinfo::scratch_cache::ScratchCache> {
        &self.typeinfo_scratch_cache
    }

    /// The host-owned state a request reaches beside the engine (the typed
    /// framework-surface DTO stores, selected once from the registry rows that
    /// own them). Request contexts hand it out through the host-attachment
    /// port.
    pub(crate) fn session_attachment(&self) -> &crate::session_attachment::SessionAttachment {
        &self.session_attachment
    }
    #[cfg(test)]
    pub(crate) fn vue_surface_store(
        &self,
    ) -> &crate::framework::surface_store::FrameworkSurfaceStore<
        crate::typeinfo::framework_surface::VueSurfaceKey,
        crate::typeinfo::framework_surface::MacroSurfaceDtos,
    > {
        self.framework_registry()
            .get(&verter_language::FrameworkAdapterId::vue())
            .expect("the Vue adapter is registered")
            .surface_store
            .as_any()
            .downcast_ref()
            .expect(
                "the Vue surface store is FrameworkSurfaceStore<VueSurfaceKey, MacroSurfaceDtos>",
            )
    }

    /// The framework adapter registry — the executor / synth-injection /
    /// public-API-projection dispatch authority. Built once at host
    /// construction and immutable thereafter.
    pub(crate) fn framework_registry(&self) -> &crate::framework::FrameworkAdapterRegistry {
        self.framework_services.framework_registry()
    }

    /// The framework script-fact caches — the resolved-validation half's
    /// content-addressed candidate store + exact-only resolved-fact store.
    pub(crate) fn framework_script_caches(
        &self,
    ) -> &crate::framework::script_facts::FrameworkScriptCaches {
        &self.framework_script_caches
    }

    /// Inject the framework-synthesized `default` value symbol into a file's
    /// shallow state, dispatched through the registry's synthesis leg.
    ///
    /// The synth leg is selected by the canonical's resolved framework adapter
    /// id. A typeinfo evaluation scratch (`verter://typeinfo/…`) is a
    /// host-internal surface that inlines an arbitrary scope's eval-source as a
    /// prelude; it classifies by its own `.ts` suffix yet must synthesize the
    /// inlined scope's `default`, so it routes to the synthesizing framework's
    /// leg — Vue is the only framework that synthesizes a `default` in this
    /// program. A no-op when the canonical has no synth leg, when synthesis
    /// returns `None`, or when a userland `default` already exists (userland
    /// always wins).
    pub(crate) fn inject_component_default_into_shallow_state(
        &self,
        canonical_id: &str,
        state: &mut crate::resolver_core::ShallowFileState,
        macros: &[verter_session_query::analysis::types::AnalyzedMacro],
        eval_source: Option<&str>,
        framework_parse: Option<&Arc<verter_compiler::framework_common::FrameworkParseArtifact>>,
    ) {
        // Userland `default` always wins — never overwrite it. Probe via the
        // header-only `has_value_symbol` accessor: it must not materialize a
        // value body just to test presence.
        if state.has_value_symbol("default") {
            return;
        }
        let language = self.language_classifier.classify(canonical_id);
        let adapter_id = match language.adapter_id() {
            // A typeinfo evaluation scratch inlines a Vue scope's eval-source
            // (`.vue`-macro prelude); it has no resolved framework language, so
            // route it to the registry's synthesizing framework leg. When a
            // single adapter synthesizes a default the registry returns it; when
            // more than one does (Svelte joined Vue), the scratch is the Vue
            // macro inliner, so it routes to the Vue leg specifically (REGISTRY
            // DATA — the carrier-macro synthesizer for the inlined surface, not
            // a `.min()` over all synth adapters).
            Some(id) => id.clone(),
            None if crate::resolver_core::vue_default_synth::is_typeinfo_scratch(canonical_id) => {
                match self.framework_registry().scratch_synthesizing_adapter_id() {
                    Some(id) => id,
                    None => return,
                }
            }
            None => return,
        };
        let Some(synth) = self.framework_registry().synth_for(&adapter_id) else {
            return;
        };
        // Capture the adapter's parse-domain script candidates from the
        // eval-source (the position-preserving blank that carries BOTH script
        // blocks at their raw offsets) through the registry's active providers
        // for this file. The capture is SYNTAX-ONLY (no resolver, no capability
        // bits) and runs once per content hash inside shallow-state
        // construction. With no active provider (Vue's steady state) the set is
        // empty and synthesis falls back to `macros`. The OXC parse is owned by
        // the scheduler-bound `crate::parse` module.
        let active = self
            .framework_registry()
            .active_provider_index()
            .active_for(language.carrier_language_id(), std::iter::empty());
        // The MODULE-script byte region (so the provider classifies module vs
        // instance exports) + the carrier's resolved script dialect — read from
        // the carrier's neutral script regions. The artifact is the SAME one
        // the indexing flight already resolved, threaded in by the caller — it
        // is NEVER re-fetched through `current_eval_state` here, which would
        // re-enter `current_content_pinned_indexed` for `canonical_id` and
        // recurse infinitely while the owner is mid-index (its edge-stale
        // surface re-triggers the refresh that runs this synth).
        let module_region = framework_parse
            .map(|fp| fp.as_ref())
            .and_then(crate::parse::module_script_region);
        let source_type =
            crate::parse::carrier_eval_source_type(framework_parse.map(|fp| fp.as_ref()));
        let framework_mode_hint = framework_parse
            .map(|fp| fp.as_ref())
            .and_then(crate::parse::framework_script_mode_hint);
        let candidates = crate::parse::capture_synth_script_candidates(
            &active,
            canonical_id,
            eval_source,
            module_region,
            framework_mode_hint,
            source_type,
            &state.owners,
        );
        let cx = crate::framework::synth::ComponentDefaultSynthCtx {
            canonical_id,
            language: &language,
            macros,
            script_candidates: &candidates,
        };
        if let Some(default_body) = synth.synthesise(cx) {
            state.insert_synthesised_value_default("default", default_body);
        }
    }

    // ──────────────────────────────────────────────────────────────────
    // Rehomed off-store cache accessors.
    //
    // The off-store fields (`compile_cache`,
    // `semantic_db`) live on the `ProjectTypeStore` typed-DB wrappers,
    // not on `VerterHost`. The canonical per-file `EvalEnv` is a
    // memo-owned whole-env demand product (built lazily through the
    // artifact's `DeclBodyMemo::whole_env`) reached behind its narrow
    // accessor — there is no separate host-level env cache. These
    // accessors return
    // references to the rehomed storage; call sites use the accessor
    // form `host.<field>().<method>()`.
    // ──────────────────────────────────────────────────────────────────

    /// Reference to the profile-domain DB's underlying storage (D48 split).
    /// Stores [`crate::types::ProfileState`] keyed by canonical id; call
    /// sites use `host.compile_cache().entry(...)` / `.get(...)` / `.iter()`
    /// etc. to access per-profile compile outputs (`compile_slots`),
    /// `latest_diagnostics`, and `diagnostics_generation`.
    #[must_use]
    pub(crate) fn compile_cache(&self) -> &dashmap::DashMap<String, crate::types::ProfileState> {
        self.project_type_store.compile_cache().entries()
    }

    /// Reference to the source-content-domain DB's underlying storage
    /// (D48 split). Stores [`crate::types::DerivedRawState`] keyed by
    /// canonical id; call sites access source-derived caches
    /// (`cached_tsc_extract`, `cached_resolved_meta`, `cached_meta_payload`,
    /// `raw_template_analysis`, `cached_fallthrough`, `import_routes`,
    /// `evicted`, `eviction_revision`, `evicted_whole_hash`).
    #[must_use]
    pub(crate) fn derived_raw_cache(
        &self,
    ) -> &dashmap::DashMap<String, crate::types::DerivedRawState> {
        self.project_type_store.derived_raw_cache().entries()
    }

    /// Get or create one derived-state row while advancing the strict
    /// self-root authority around a membership insertion. Mutating an existing
    /// row does not move trackedness and therefore leaves the authority stable.
    pub(crate) fn derived_raw_entry_or_default(
        &self,
        canonical: String,
    ) -> dashmap::mapref::one::RefMut<'_, String, crate::types::DerivedRawState> {
        use dashmap::mapref::entry::Entry;

        match self.derived_raw_cache().entry(canonical) {
            Entry::Occupied(entry) => entry.into_ref(),
            Entry::Vacant(entry) => {
                struct EndTransition<'a>(&'a dyn verter_workspace::WorkspaceAccess);
                impl Drop for EndTransition<'_> {
                    fn drop(&mut self) {
                        self.0.end_strict_self_root_transition();
                    }
                }
                let workspace = self.ws();
                workspace.begin_strict_self_root_transition();
                let _transition = EndTransition(workspace.as_ref());
                entry.insert(crate::types::DerivedRawState::default())
            }
        }
    }

    pub(crate) fn remove_derived_raw_entry(
        &self,
        canonical: &str,
    ) -> Option<(String, crate::types::DerivedRawState)> {
        if !self.derived_raw_cache().contains_key(canonical) {
            return None;
        }
        struct EndTransition<'a>(&'a dyn verter_workspace::WorkspaceAccess);
        impl Drop for EndTransition<'_> {
            fn drop(&mut self) {
                self.0.end_strict_self_root_transition();
            }
        }
        let workspace = self.ws();
        workspace.begin_strict_self_root_transition();
        let _transition = EndTransition(workspace.as_ref());
        self.derived_raw_cache().remove(canonical)
    }

    /// Reference to the dependency-closure-domain DB's underlying storage
    /// (D48 split). Stores [`crate::types::DependencyState`] keyed by
    /// canonical id; call sites access resolution metadata
    /// (`dependencies`, `resolved_type_hashes`, `aliases`, `generation`).
    #[must_use]
    pub(crate) fn dependency_cache(
        &self,
    ) -> &dashmap::DashMap<String, crate::types::DependencyState> {
        self.project_type_store.dependency_cache().entries()
    }

    /// Aggregate "drop ALL three per-canonical compile-cache sub-states"
    /// helper — used by file-deletion and explicit-eviction paths that
    /// need to clear ProfileState + DerivedRawState + DependencyState in
    /// one call. Per D48 the matrix governs *automatic* cascade triggers;
    /// this helper covers the file-removal path which is outside the
    /// matrix (a deleted file no longer exists, so all three sub-states
    /// drop together).
    pub(crate) fn drop_all_per_canonical_compile_caches(&self, canonical: &str) {
        self.compile_cache().remove(canonical);
        let _ = self.remove_derived_raw_entry(canonical);
        self.dependency_cache().remove(canonical);
        // The content-addressed compile-output node lives on the
        // project-global store, not on the per-canonical ProfileState, so
        // it is not dropped by removing the three sub-states above; evict
        // the removed file's content entries explicitly.
        self.compile_output_pure_content()
            .remove_canonical(canonical);
    }

    /// True if the canonical is currently flagged as evicted on its
    /// DerivedRawState entry. The eviction flag (D48 split) lives in
    /// the source-content-domain DB; this helper centralizes the check
    /// so call sites that previously used `compile_cache().get(c).evicted`
    /// migrate cleanly. Returns `false` for unknown canonicals (not
    /// present in any DB) — matching the pre-split semantics where a
    /// missing entry was treated as not-evicted.
    #[must_use]
    pub(crate) fn is_canonical_evicted(&self, canonical: &str) -> bool {
        self.derived_raw_cache()
            .get(canonical)
            .map(|d| d.evicted)
            .unwrap_or(false)
    }

    /// `MutexGuard` access to the rehomed
    /// [`verter_semantic::db::SemanticDb`] handle. Call sites lock
    /// through `host.semantic_db()` — the accessor owns the lock
    /// acquisition and hands out the guard.
    pub(crate) fn semantic_db(
        &self,
    ) -> parking_lot::MutexGuard<'_, verter_semantic::db::SemanticDb> {
        self.project_type_store.semantic_db()
    }
}

/// Unpack a `[Hash16; 4]` env-hash array (workspace layout
/// `[parse, resolve, type_, lib]`) into the session-side
/// [`crate::session_view::EnvHashes`] carrier. Used by the
/// `host_view_env_hashes*` accessors so the workspace-side layout and
/// the session-side carrier stay in lockstep.
pub(crate) fn env_hashes_from_array(
    arr: verter_workspace::ProjectEnvHashArray,
) -> crate::session_view::EnvHashes {
    crate::session_view::EnvHashes {
        parse_env_hash: arr[0],
        resolve_env_hash: arr[1],
        type_env_hash: arr[2],
        lib_env_hash: arr[3],
    }
}

impl std::fmt::Debug for VerterHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerterHost")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Host-level discrimination tests for the lazy resource policy: a
/// `batch_typecheck` host spawns NEITHER the host CPU pool worker threads
/// NOR the decl-lowering workers at construction, and spawns each only on
/// its first real demand; a default / `lsp_interactive` host spawns BOTH
/// eagerly. These read the `pub(crate)` pool accessor + the decl-lowering
/// `workers_spawned` probe, so they live in-crate (the host pool is
/// deliberately not exposed to downstream crates — see `host_cpu_pool`).
/// Native-only: the host CPU pool and `compile_many` are
/// `#[cfg(not(target_arch = "wasm32"))]`.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod resource_policy_lazy_tests {
    use std::sync::Arc;

    use crate::host_compile::{CompileBatchInput, CompileBatchOptions};
    use crate::types::{HostConfig, UpsertRequest};
    use crate::{FileLanguage, VerterHost};
    use verter_type_engine::semantic_query::ProjectionMode;

    /// `batch_typecheck()` must NOT spawn the host CPU pool's worker
    /// threads at construction; the first `compile_many` batch (which fans
    /// out through `host_cpu_pool().install`) must spawn them. Reverting
    /// the lazy policy (building the pool eagerly) flips the
    /// construction-time count from 0 to N and fails the first assertion.
    #[test]
    fn batch_host_defers_host_cpu_pool_spawn_until_first_batch() {
        let host = VerterHost::new_standalone(HostConfig::batch_typecheck());
        assert_eq!(
            host.host_cpu_pool().pool_thread_count(),
            0,
            "batch_typecheck() host must NOT spawn HostCpuPool worker threads at \
             construction (lazy resource policy)"
        );

        let entries = host.compile_many(
            vec![CompileBatchInput {
                canonical_id: "/proj/Lazy.vue".to_string(),
                source: Arc::from("<template><div>x</div></template>"),
                requested_mode: None,
                component_id: None,
            }],
            CompileBatchOptions::default(),
            crate::host_compile::CompileManyTarget::HostBacked,
        );
        assert_eq!(entries.len(), 1, "the batch must produce exactly one entry");
        assert!(
            host.host_cpu_pool().pool_thread_count() > 0,
            "the first compile_many batch must spawn the lazy HostCpuPool worker threads"
        );
    }

    /// `batch_typecheck()` must NOT spawn the decl-lowering workers at
    /// construction; the first lowering demand (`resolve_named_symbol`
    /// over a type decl) must spawn them.
    #[test]
    fn batch_host_defers_decl_lowering_spawn_until_first_lowering() {
        let host = VerterHost::new_standalone(HostConfig::batch_typecheck());
        assert!(
            !host.decl_lowering.workers_spawned(),
            "batch_typecheck() host must NOT spawn decl-lowering workers at construction \
             (lazy resource policy)"
        );

        let _ = host.upsert(UpsertRequest {
            canonical_id: Some("/proj/types.ts".to_string()),
            input_id: "/proj/types.ts".to_string(),
            source: Arc::from("export type Foo = { a: 1 };\n"),
            file_language: FileLanguage::script_ts(),
            aliases: Vec::new(),
        });
        let node =
            host.resolve_named_symbol("/proj/types.ts", "Foo", Some(ProjectionMode::Expanded));
        assert!(
            node.is_some(),
            "Foo must resolve — forcing a declaration-body lowering demand"
        );
        assert!(
            host.decl_lowering.workers_spawned(),
            "the first lowering demand must spawn the lazy decl-lowering workers"
        );
    }

    /// Pins the EAGER default policy: `default()` AND `lsp_interactive()`
    /// spawn BOTH pools at construction. Laziness leaking into the default
    /// flips these to 0 / false, proving Full's spawn timing is unchanged.
    #[test]
    fn default_and_lsp_interactive_hosts_spawn_both_pools_eagerly() {
        for host in [
            VerterHost::new_standalone(HostConfig::default()),
            VerterHost::new_standalone(HostConfig::lsp_interactive()),
        ] {
            assert!(
                host.host_cpu_pool().pool_thread_count() > 0,
                "default()/lsp_interactive() host must spawn HostCpuPool worker threads \
                 eagerly at construction"
            );
            assert!(
                host.decl_lowering.workers_spawned(),
                "default()/lsp_interactive() host must spawn decl-lowering workers eagerly \
                 at construction"
            );
        }
    }

    /// The grammar the host's `CarrierGrammarAuthority` holds for each
    /// built-in carrier language IS the compiler frontend catalog's
    /// registered grammar fact: accepting a source against the host
    /// authority with the catalog fact must succeed, and the accepted
    /// canonical config must equal that fact's canonicalization. Any
    /// second host-side grammar spelling that drifts from the catalog
    /// row turns this into a `GrammarConfigMismatch`.
    #[test]
    fn host_grammar_registrations_are_the_catalog_grammar_facts() {
        use verter_compiler::framework_common::registered_carrier_projection::registered_grammar_for;
        use verter_language::registered_source_authority::{
            CanonicalFileId, FileIncarnation, SourceGeneration,
        };

        let host = VerterHost::new_standalone(HostConfig::default());
        for (language, source) in [
            (
                verter_language::FileLanguage::vue(),
                "<template><div>{{ x }}</div></template>",
            ),
            (
                verter_language::FileLanguage::svelte(),
                "<script>let x = 1</script><div>{x}</div>",
            ),
        ] {
            let adapter_id = language.adapter_id().expect("framework adapter id");
            let carrier_language_id = language.carrier_language_id().expect("carrier language id");
            let catalog_fact = registered_grammar_for(adapter_id, carrier_language_id)
                .expect("built-in frontend catalog row carries a registered grammar fact");
            let snapshot = host
                .carrier_publication
                .source_authority
                .register_source(
                    CanonicalFileId::new(format!("/grammar-pin/{adapter_id}")),
                    FileIncarnation::new(1),
                    SourceGeneration::new(1),
                    language.clone(),
                    Arc::from(source),
                )
                .expect("register source");
            let accepted = host
                .carrier_publication
                .grammar_authority
                .accept_registered_source(
                    &host.carrier_publication.source_authority,
                    &snapshot,
                    catalog_fact,
                )
                .unwrap_or_else(|error| {
                    panic!(
                        "the host authority's registered grammar for adapter \
                         '{adapter_id}' must be the catalog fact: {error:?}"
                    )
                });
            assert_eq!(
                accepted.grammar().canonical_config(),
                catalog_fact,
                "host-held canonical grammar for adapter '{adapter_id}' must equal the \
                 catalog fact"
            );
        }
    }
}

impl verter_type_engine::fact_signature_helpers::UnboundBasisOwner for crate::VerterHost {
    fn fact_policy(&self) -> verter_session_query::facts::policy::FactPolicy {
        self.project_type_store.fact_policy()
    }

    #[cfg(any(test, feature = "test-support"))]
    fn engine_test_knobs(&self) -> &verter_type_engine::engine_test_knobs::TestKnobs {
        &self.test_force.engine
    }
}

impl crate::VerterHost {
    pub(crate) fn engine_observers(
        &self,
    ) -> verter_type_engine::project_semantic_dispatch::EngineObservers {
        verter_type_engine::project_semantic_dispatch::EngineObservers::new(
            Arc::clone(&self.provenance.engine),
            Arc::clone(&self.relation_knobs),
            #[cfg(any(test, feature = "test-support"))]
            Arc::clone(&self.flow_fault_injection),
            #[cfg(any(test, feature = "test-support"))]
            Arc::clone(&self.test_force.engine),
        )
    }
}

#[cfg(any(test, feature = "test-support"))]
mod fact_validation_authority {
    use std::collections::BTreeSet;
    use verter_session_query::facts::fact_cache::{
        DerivedFactKind, FactVersionRef, ParseFactRef, ProgramAnalysisFactRef,
        ResolveImportsFactRef, RouteSurfaceFactRef,
    };
    use verter_session_query::facts::store_view::{
        ResolverHash16, StoreView, StoreViewCompatToken,
    };
    use verter_type_engine::resolver_core::fact_validation_port::FactValidation;
    impl verter_type_engine::resolver_core::fact_validation_port::LiveFactValidation
        for crate::VerterHost
    {
        type Clocks = crate::resolver_store::WorkspaceSlotClocks;
        fn request_snapshot(
            &self,
        ) -> &verter_type_engine::resolver_core::RequestSnapshot<Self::Clocks> {
            self.direct_request_snapshot
                .get_or_init(|| self.capture_request_snapshot())
        }
    }
    impl FactValidation for crate::VerterHost {
        fn publication_input_fingerprint(&self) -> Option<u64> {
            Some(crate::VerterHost::current_external_supersession_fingerprint(self))
        }

        fn current_external_supersession_fingerprint(&self) -> u64 {
            crate::VerterHost::current_external_supersession_fingerprint(self)
        }
        fn source_environment(
            &self,
            key: &verter_session_query::source::artifact_key::FileArtifactKey,
        ) -> verter_session_query::source::env_identity::SourceEnvIdentity {
            crate::resolver_store::live_source_env_identity(self, key)
        }
        fn request_flags(&self) -> &verter_type_engine::resolver_core::RequestFlags {
            verter_type_engine::resolver_core::fact_validation_port::LiveFactValidation::request_snapshot(self)
                .flags()
        }
        fn complete_graph_signature(
            &self,
            roots: &[(
                verter_type_expr::OwnedStr,
                verter_session_query::analysis::types::Hash16,
            )],
            traced: &verter_session_query::facts::fact_set::FactSet,
            extra: Vec<FactVersionRef>,
        ) -> Result<
            verter_type_engine::fact_signature_helpers::StructuralCarrierReadSet,
            verter_audit::NonAdmissionReason,
        > {
            let view = match self.resolver_store_view_read() {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };
            verter_type_engine::semantic_query_memo::semantic_graph_carrier(
                &view, roots, traced, extra,
            )
        }
        fn tracer_forcing(&self) -> bool {
            self.test_force
                .engine
                .force_fact_tracer_non_cacheable_read
                .load(std::sync::atomic::Ordering::Relaxed)
        }

        // Component-meta-tier bridges ------------------------------------

        #[inline]
        fn current_dependency_fact_versions(
            &self,
            canonical: &str,
            tracked_deps: &BTreeSet<String>,
        ) -> Vec<FactVersionRef> {
            crate::VerterHost::current_dependency_fact_versions(self, canonical, tracked_deps)
        }
        fn compat_token(&self) -> StoreViewCompatToken {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.compat_token()
        }
        fn validates(&self, fact: &FactVersionRef) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.validates(fact)
        }
        fn validates_parse_domain(&self, fact: &ParseFactRef) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.validates_parse_domain(fact)
        }
        fn validates_resolve_imports_domain(&self, fact: &ResolveImportsFactRef) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.validates_resolve_imports_domain(fact)
        }
        fn validates_route_surface_domain(&self, fact: &RouteSurfaceFactRef) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.validates_route_surface_domain(fact)
        }
        fn validates_program_analysis_domain(&self, fact: &ProgramAnalysisFactRef) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.validates_program_analysis_domain(fact)
        }
        fn validates_file_source_env(
            &self,
            canonical_id: &str,
            parse_env_hash: verter_session_query::facts::fact_cache::ParseEnvHash,
            parse_key: &verter_language::ParseKey,
            file_language_id: &verter_language::FileLanguage,
        ) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.validates_file_source_env(
                canonical_id,
                parse_env_hash,
                parse_key,
                file_language_id,
            )
        }
        fn validates_self_root_whole_hash(
            &self,
            canonical_id: &str,
            hash: &ResolverHash16,
        ) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.validates_self_root_whole_hash(canonical_id, hash)
        }
        fn strict_self_root_world_identity(
            &self,
        ) -> Option<verter_session_query::facts::fact_cache::StrictSelfRootWorld> {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.strict_self_root_world_identity()
        }
        fn strict_self_root_is_witnessable(&self, canonical_id: &str) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.strict_self_root_is_witnessable(canonical_id)
        }
        fn mint_strict_self_root_world(
            &self,
            roots: &[(&str, ResolverHash16)],
        ) -> Option<verter_session_query::facts::fact_cache::StrictSelfRootWorld> {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.mint_strict_self_root_world(roots)
        }
        fn tracks_file(&self, canonical_id: &str) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.tracks_file(canonical_id)
        }
        fn derived_hash_for(
            &self,
            canonical_id: &str,
            kind: DerivedFactKind,
        ) -> Option<ResolverHash16> {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.derived_hash_for(canonical_id, kind)
        }
        fn aggregate_basis_seed(
            &self,
        ) -> verter_session_query::facts::fact_cache::AggregateBasisSeed {
            verter_session_query::facts::fact_cache::AggregateBasisSeed::Unvouched
        }
        fn validates_fact_signature(
            &self,
            sig: verter_session_query::facts::fact_set::FactsRef<'_>,
        ) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.validates_fact_signature(sig)
        }
        fn validate_fact_signature(
            &self,
            sig: verter_session_query::facts::fact_set::FactsRef<'_>,
            self_root_canonicals: &[&str],
        ) -> Result<(), usize> {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.validate_fact_signature(sig, self_root_canonicals)
        }
        fn validates_fact_signature_with_self_roots(
            &self,
            sig: verter_session_query::facts::fact_set::FactsRef<'_>,
            self_root_canonicals: &[&str],
        ) -> bool {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.validates_fact_signature_with_self_roots(sig, self_root_canonicals)
        }
        fn promote_route_completion(
            &self,
            canonical: &str,
            whole_hash: verter_session_query::analysis::types::Hash16,
            route_hash: Option<verter_session_query::analysis::types::Hash16>,
        ) {
            let view = match crate::VerterHost::resolver_store_view_read(self) {
                crate::resolver_store::StoreViewRead::Current(current) => current.view().clone(),
                crate::resolver_store::StoreViewRead::ReturnOnly { view, .. } => view,
            };

            view.promote_route_completion(canonical, whole_hash, route_hash)
        }
    }
}

/// K2 typed framework options: a narrowed admission reaches every
/// framework authority of the CONSTRUCTED host — the retained options,
/// the classifier's watch surface, and the live grammar authority —
/// coherently, and an unadmitted vertical's sources fail closed there.
#[cfg(test)]
mod framework_options_construction_tests {
    use std::sync::Arc;

    use verter_language::registered_source_authority::{
        CanonicalFileId, FileIncarnation, RegisteredSourceAuthority, SourceGeneration,
    };
    use verter_language::LanguageId;

    use crate::framework::FrameworkOptions;
    use crate::types::HostConfig;
    use crate::{FileLanguage, VerterHost};

    fn vue_only_options() -> FrameworkOptions {
        FrameworkOptions::admitting_names(["vue"]).expect("the Vue vertical is composed")
    }

    #[test]
    fn a_narrowed_admission_reaches_every_host_authority() {
        let host = VerterHost::new_standalone(HostConfig {
            framework: vue_only_options(),
            ..HostConfig::default()
        });
        let vue_only = vue_only_options();
        assert_eq!(host.framework_options(), &vue_only);
        assert_eq!(
            host.language_classifier().carrier_extensions(),
            vec!["vue"],
            "the watch surface narrows with the admission"
        );
        assert!(
            !host
                .framework_registry()
                .contains(&verter_language::FrameworkAdapterId::svelte()),
            "the dispatch authority registers no unadmitted vertical"
        );
        let probes = host.known_dependency_extensions();
        assert!(
            probes.iter().any(|extension| extension == ".vue")
                && !probes.iter().any(|extension| extension == ".svelte"),
            "known-file dependency resolution probes only admitted carriers: {probes:?}"
        );
    }

    #[test]
    fn an_unadmitted_verticals_sources_fail_closed_on_the_real_host() {
        let host = VerterHost::new_standalone(HostConfig {
            framework: vue_only_options(),
            ..HostConfig::default()
        });
        let source_authority = RegisteredSourceAuthority::new().expect("source authority");
        let svelte_source = source_authority
            .register_source(
                CanonicalFileId::new("file:///workspace/Box.svelte"),
                FileIncarnation::new(1),
                SourceGeneration::new(1),
                FileLanguage::svelte(),
                Arc::from("<script>let x = 1;</script>"),
            )
            .expect("registered source");
        let svelte_grammar =
            verter_compiler::framework_common::registered_carrier_projection::registered_grammar_for(
                &verter_language::FrameworkAdapterId::svelte(),
                &LanguageId::new("svelte"),
            )
            .expect("the frontend catalog publishes the Svelte carrier grammar");
        assert!(
            host.carrier_publication
                .grammar_authority
                .accept_registered_source(&source_authority, &svelte_source, svelte_grammar)
                .is_err(),
            "an unadmitted vertical's source must fail closed on the live host authority"
        );
    }
}
