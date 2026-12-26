#![allow(clippy::cloned_ref_to_slice_refs, clippy::type_complexity)]
//! Shared test harness for server-level integration tests with real type providers.
//!
//! Provides `TestSessionBuilder` (fluent builder), `RealProviderTestSession` (convenience
//! methods for completions, hover, go-to-definition), and the `real_provider_test!` macro
//! that generates both tsserver and TSGO test variants from a single test body.
//!
//! Fixture source is read from the repository and document content is fed through
//! in-memory APIs (`host.upsert()` + `did_open()`). A fixture that needs package
//! contracts is STAGED first: its authored tree is copied into a per-process
//! directory that excludes `node_modules`, and deterministic declarations are
//! materialized into that copy. The authored tree's own `node_modules` is gitignored
//! and shared with the VS Code E2E suite, so it accumulates whatever ran last on the
//! machine; a run never reads it. Every real-provider session owns an isolated
//! temporary carrier store. See `test_harness_fixture_dependencies` for the staging
//! and materialization rules.

use std::sync::Arc;

use tower_lsp_server::ls_types::*;
use tower_lsp_server::LanguageServer;
use verter_session::{HostConfig, VerterHost};

use crate::server::VerterLanguageServer;
use crate::type_provider::traits::TypeProvider;

#[path = "test_harness_fixture_dependencies.rs"]
mod fixture_dependencies;
/// Document-position location: the contiguous byte-string locators and the
/// structural template-tag locator that resolves through the SFC parse.
mod locate;
use crate::LspConfig;
pub(crate) use fixture_dependencies::fixture_workspace_root;

/// A fixture workspace root WITH its type-only dependency surface materialized.
///
/// Any test that puts a real type provider (or a host that resolves imports)
/// over a fixture must use this rather than [`fixture_workspace_root`]. A staged
/// root starts with NO `node_modules`, so a fixture whose sources import `vue`
/// resolves nothing until dependencies are materialized into the copy — and a
/// provider answering from an unresolved import returns a DEGRADED surface, not
/// an error. Tests that then guard on the degraded answer report green without
/// running their assertions, which is worse than the stale state staging
/// removed: that failed loudly, this passes quietly.
///
/// This PAIRS the two rather than making the unpaired form unreachable:
/// [`fixture_workspace_root`] remains available, and
/// [`crate::test_harness::TestSessionBuilder`] pairs them by hand for its own
/// fixtures. The silent green is closed at the ASSERTION — the discriminators
/// that masked it now fail — not by API inaccessibility. A manually-spawned
/// provider test that calls the unpaired form still compiles; it fails loudly
/// instead of passing quietly.
pub(crate) fn provider_fixture_workspace_root(name: &str) -> String {
    let root = fixture_workspace_root(name);
    materialize_real_provider_framework_types(name);
    root
}

/// Resolve the tsserver every harness-spawned session runs, from the CONFIGURED
/// tsdk alone.
///
/// `resolve_tsserver` ranks every `node_modules/typescript` on the owning
/// project's ANCESTOR WALK above the configured tsdk. Fixtures are staged under
/// the system temp directory, whose ancestry this harness does not own, so a
/// `node_modules/typescript` anywhere above it — or a `TMPDIR` pointed inside a
/// tree that has one — would silently swap the TypeScript under every tsserver
/// test while the authored fixture kept resolving the repo's own.
///
/// This function takes NO workspace root, so no caller can reintroduce that
/// ancestry: the resolved TypeScript is the one named here, on any host and
/// under any `TMPDIR`. Hermetic per the Testing-Hermeticity rule, and equal to
/// what a clean checkout resolves by CONSTRUCTION rather than by coincidence.
/// Resolution is also pinned to the tsdk TIER, not merely to a tsdk-first
/// search: with no workspace root the ancestor walk is gone, but the ambient
/// `npm root -g` tier remains, so a missing or rejected tsdk would otherwise let
/// the harness run the GLOBAL compiler while reporting nothing unusual. A
/// substitution is refused loudly; a machine with no TypeScript at all still
/// yields `None`, which callers surface as an absent-provider skip.
pub(crate) fn harness_tsserver_path(tsdk: &str) -> Option<std::path::PathBuf> {
    let resolved = verter_type_runtime::discovery::resolve_tsserver(Some(tsdk), None).ok()?;
    Some(accept_only_configured_tsdk(resolved))
}

/// Reject any tsserver the harness did not name.
///
/// Split out from [`harness_tsserver_path`] so the refusal is testable without
/// a global npm install: the tier is what decides, and every tier other than
/// the configured tsdk means a compiler substituted for the one under test.
pub(crate) fn accept_only_configured_tsdk(
    resolved: verter_type_runtime::discovery::ResolvedTsserver,
) -> std::path::PathBuf {
    assert_eq!(
        resolved.source,
        verter_type_runtime::discovery::TsserverSource::ConfiguredTsdk,
        "the harness must run the TypeScript it names, but resolution supplied a \
         {:?} install at {} — refusing to substitute a compiler",
        resolved.source,
        resolved.path.display()
    );
    resolved.path
}
use fixture_dependencies::materialize_real_provider_framework_types;

/// Keep real external-provider sessions below the host-saturation point. A tsgo
/// session owns both `--lsp` and `--api` processes, while a tsserver session owns a
/// Node process. Letting Rust's default test-thread count spawn every session at
/// once starves provider startup and turns production's bounded interactive sync
/// into nondeterministic timeouts. Two sessions still exercise cross-engine
/// concurrency without making unrelated tests compete for dozens of processes.
const MAX_CONCURRENT_REAL_PROVIDER_SESSIONS: usize = 2;

fn real_provider_session_gate() -> &'static Arc<tokio::sync::Semaphore> {
    static GATE: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    GATE.get_or_init(|| {
        Arc::new(tokio::sync::Semaphore::new(
            MAX_CONCURRENT_REAL_PROVIDER_SESSIONS,
        ))
    })
}

// Provider kind + require-mode (fail-closed) absence gating live in the
// sibling [`crate::test_harness_gating`] module.
#[allow(unused_imports)]
pub(crate) use crate::test_harness_gating::{
    absent_provider_receipt_line, body_receipt_line, body_receipt_status, handle_absent_provider,
    provider_absence_outcome, provider_required, provider_unavailable_receipt,
    spawn_crashed_receipt_line, BodyReceiptStatus, ProviderAbsence, ProviderUnavailable,
    TestProviderKind,
};

// ---------------------------------------------------------------------------
// Session builder
// ---------------------------------------------------------------------------

/// Fluent builder for `RealProviderTestSession`.
pub(crate) struct TestSessionBuilder {
    kind: TestProviderKind,
    fixture: Option<String>,
    fixture_files: Vec<String>,
    virtual_files: Vec<(String, String)>,
    suppress_imported_carrier_prewarm: bool,
    plugin_response_remap: bool,
    resilient: bool,
    tsgo_lsp_feature_only: bool,
}

impl TestSessionBuilder {
    pub(crate) fn new(kind: TestProviderKind) -> Self {
        Self {
            kind,
            fixture: None,
            fixture_files: Vec::new(),
            virtual_files: Vec::new(),
            suppress_imported_carrier_prewarm: false,
            // The verter_lsp-internal backend is the DEFAULT: the Rust merge layer
            // is the sole companion→source response mapper, so the spawned plugin
            // returns RAW companion responses. A test exercising the VS Code DIRECT
            // surface (the plugin as the sole mapper) opts in via
            // `plugin_response_remap(true)`.
            plugin_response_remap: false,
            resilient: false,
            tsgo_lsp_feature_only: false,
        }
    }

    /// Establish the tsserver engine through the PRODUCTION
    /// [`ProviderHub`](crate::resilient_provider::ProviderHub) via
    /// `crate::tsserver::resilient::hub` — the same hub the project router owns
    /// per project. This exercises the carrier path THROUGH the hub (the
    /// production seam), not the raw provider; only meaningful for the tsserver
    /// kind. No production wiring changes — this only chooses to build the same
    /// hub the binary builds.
    pub(crate) fn resilient(mut self, enabled: bool) -> Self {
        self.resilient = enabled;
        self
    }

    /// Spawn the tsserver plugin with companion→source RESPONSE remap ENABLED —
    /// the VS Code DIRECT surface, where the plugin (not verter_lsp) is the sole
    /// response mapper. The default (`false`) is the verter_lsp-internal backend,
    /// where the Rust merge layer maps and the plugin returns raw responses.
    /// Only meaningful for the tsserver provider (the plugin lives there).
    pub(crate) fn plugin_response_remap(mut self, enabled: bool) -> Self {
        self.plugin_response_remap = enabled;
        self
    }

    /// Exercise tsgo's real LSP feature surface without attaching the separate
    /// `--api` checker transport.
    ///
    /// Semantic tokens and inlay hints are implemented by
    /// [`crate::tsgo::ipc::TsgoTypeProvider`] and the production owned
    /// composite delegates those feature reads to that exact instance. Tests
    /// limited to those reads can use this seam without opening the checker's
    /// Unix-domain socket; the default remains the full one-process
    /// dual-surface provider used by diagnostics/type-checker tests.
    pub(crate) fn tsgo_lsp_feature_only(mut self, enabled: bool) -> Self {
        self.tsgo_lsp_feature_only = enabled;
        self
    }

    /// Use an E2E fixture workspace root for the project scaffold.
    pub(crate) fn fixture(mut self, name: &str) -> Self {
        self.fixture = Some(name.to_string());
        self
    }

    /// TEST SEAM: suppress the `did_open` imported-carrier-API prewarm.
    ///
    /// With this set, opening a parent `.vue` does NOT eagerly sync an imported
    /// child component's `{carrier}.ts` PUBLIC-API surface — so a cross-file rename
    /// lane can exercise the path where `handle_rename`'s OWN sync-before-query is
    /// the only thing that would sync a closed child's API surface. Under tsserver
    /// that in-`handle_rename` sync opens the child too late to join the parent's
    /// program (the Block H-membership gap), so the lane this seam feeds is
    /// `#[ignore]`'d: it does NOT prove `handle_rename`'s own sync closes the closed
    /// child today — it is the discriminator Block H-membership is validated against.
    #[allow(dead_code)]
    pub(crate) fn suppress_imported_carrier_prewarm(mut self, suppress: bool) -> Self {
        self.suppress_imported_carrier_prewarm = suppress;
        self
    }

    /// Queue a fixture file to be opened after build (reads from disk, writes nothing).
    #[allow(dead_code)]
    pub(crate) fn open_fixture_file(mut self, relative_path: &str) -> Self {
        self.fixture_files.push(relative_path.to_string());
        self
    }

    /// Queue a virtual file with inline content (no disk I/O).
    #[allow(dead_code)]
    pub(crate) fn open_virtual(mut self, relative_path: &str, content: &str) -> Self {
        self.virtual_files
            .push((relative_path.to_string(), content.to_string()));
        self
    }

    /// Build the session. Returns `None` (and prints skip message) when binaries are
    /// not found, so tests degrade gracefully on machines without tsserver/TSGO.
    pub(crate) async fn build(self) -> Option<RealProviderTestSession> {
        let fixture_name = self.fixture.as_deref().unwrap_or("single-project");
        let workspace_id = fixture_workspace_root(fixture_name);
        materialize_real_provider_framework_types(fixture_name);
        let provider_process_permit = Arc::clone(real_provider_session_gate())
            .acquire_owned()
            .await
            .expect("the real-provider session gate is never closed");

        // Per-session carrier-store isolation. The production store dir is keyed
        // `(host_version, workspace_root)`, so two sessions over the SAME fixture
        // share one on-disk store and an earlier session's manifest/blobs leak into
        // a later session's cold read. Each session installs a UNIQUE host-version
        // segment (`unique_store_segment`) so its dir is
        // `…/verter-carrier-store/<unique-segment>/<workspace-hash>/`, fully isolated.
        // Both the tsserver spawn (the `VERTER_CARRIER_STORE_DIR` the plugin reads)
        // and the LSP-side publish backend read the SAME segment through
        // `default_carrier_store_host_version`, so they always agree on the dir.
        let store_segment = unique_store_segment();
        let session_carrier_store_dir =
            crate::external_ts::carrier_store_dir_for(&store_segment, &workspace_id);

        let provider: Arc<dyn TypeProvider> = match self.kind {
            TestProviderKind::Tsserver => {
                let tsdk = verter_span::path::canonicalize_path(
                    &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../packages/vue-vscode/node_modules/typescript/lib")
                        .to_string_lossy(),
                );
                let node_path = match crate::tsserver::find_node() {
                    Some(p) => p,
                    None => {
                        return handle_absent_provider(
                            self.kind,
                            ProviderUnavailable::NotFound,
                            "node not found",
                        )
                    }
                };
                let tsserver_path = match harness_tsserver_path(&tsdk) {
                    Some(p) => p,
                    None => {
                        return handle_absent_provider(
                            self.kind,
                            ProviderUnavailable::NotFound,
                            "tsserver.js not found",
                        )
                    }
                };
                let plugin_path = verter_span::path::canonicalize_path(
                    &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../packages/vue-vscode/node_modules")
                        .to_string_lossy(),
                );
                // Deliver the SAME carrier-publish store dir the `VerterLanguageServer`
                // built below publishes into, so the spawned tsserver's plugin reads
                // exactly the store the LSP writes. Both sides resolve the per-session
                // ISOLATED dir: the spawn from `session_carrier_store_dir` here, the
                // LSP backend from the matching `store_segment` override installed
                // around its construction below.
                let carrier_store_dir = verter_span::path::canonicalize_path(
                    &session_carrier_store_dir.to_string_lossy(),
                );
                // PRODUCTION-FAITHFUL, and load-bearing on Windows. This is the
                // CANONICAL `tsserver.js` from `resolve_tsserver`, which
                // `Path::canonicalize()` returns in extended-length form
                // (`\\?\D:\…`) on Windows. It is handed to spawn UNCHANGED —
                // byte-identical to what `tsserver::project_router` passes — so
                // the verbatim prefix is stripped at the EXEC boundary and only
                // there, inside `build_tsserver_command`.
                //
                // Pre-normalizing it here is what broke: `.replace('\\', "/")`
                // rewrote `\\?\D:\…` to `//?/D:/…`, which the exec-boundary
                // refusal did not recognize as verbatim, so the KNOWN-FATAL
                // value reached node with the fail-closed gate silently inert.
                // Node's `resolveMainPath` then degenerated to `lstat('D:')` and
                // exited `EISDIR` before tsserver initialised — every
                // harness-spawned tsserver session on Windows, reported as a
                // skip-as-pass. Hand the value through; do not reshape it.
                let tsserver_path_str = tsserver_path.to_string_lossy().into_owned();
                // When `.resilient()` is set, the engine is established by the
                // production provider hub (the carrier path then runs through the
                // hub, the real production seam). Otherwise the raw provider.
                let spawned: Result<Arc<dyn TypeProvider>, _> = if self.resilient {
                    // The notifier rides a transport with no client attached
                    // (logs only).
                    let hub = crate::tsserver::resilient::hub(
                        crate::tsserver::resilient::TsserverEngineInputs {
                            node_path,
                            tsserver_path: tsserver_path_str,
                            workspace_root: workspace_id.clone(),
                            plugin_path: Some(plugin_path),
                            carrier_store_dir,
                            plugin_response_remap: self.plugin_response_remap,
                        },
                        crate::outbound::Outbound::default(),
                        3,
                        None,
                        Arc::new(tokio::sync::Notify::new()),
                    );
                    match hub.establish().await {
                        Ok(_) => Ok(Arc::new(hub) as Arc<dyn TypeProvider>),
                        Err(error) => Err(error),
                    }
                } else {
                    crate::tsserver::ipc::TsserverTypeProvider::spawn(
                        &node_path,
                        &tsserver_path_str,
                        &workspace_id,
                        Some(&plugin_path),
                        Some(&carrier_store_dir),
                        self.plugin_response_remap,
                        None,
                        Some(Arc::new(
                            crate::external_ts::CarrierStorePublications::open(&carrier_store_dir),
                        )),
                    )
                    .await
                    .map(|p| Arc::new(p) as Arc<dyn TypeProvider>)
                };
                match spawned {
                    Ok(provider) => provider,
                    Err(e) => {
                        return handle_absent_provider(
                            self.kind,
                            ProviderUnavailable::SpawnFailed,
                            &format!("tsserver spawn failed: {e}"),
                        )
                    }
                }
            }
            TestProviderKind::Tsgo => {
                // The 4-tier toolchain resolver (`VERTER_TSGO_BIN` → shared
                // PATH → repo-local workspace `node_modules` → update cache →
                // bundled), capability-validated (bounded version probe +
                // support policy + a `--lsp` capability smoke per candidate) —
                // the SAME provisioning path production uses; the harness must
                // not fork its own discovery.
                let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
                let request =
                    verter_tsgo_api::toolchain::discovery::ResolutionRequest::for_environment(
                        verter_tsgo_api::toolchain::validation::Capability::Lsp,
                        Some(repo_root),
                    );
                let tsgo_bin = match verter_tsgo_api::toolchain::discovery::resolve(&request).await
                {
                    Ok(resolution) => resolution.path.to_string_lossy().into_owned(),
                    Err(err) => {
                        return handle_absent_provider(
                            self.kind,
                            ProviderUnavailable::NotFound,
                            &format!("tsgo binary not found: {err}"),
                        )
                    }
                };
                let root_uri = crate::uri::path_to_file_uri_string(&workspace_id);
                // OWNED one-instance dual-surface provider: spawn ONE `tsgo --lsp`
                // (the feature surface), then attach an `--api` checker to the SAME
                // process. The checker stores NO configured project — the carrier's
                // owning tsconfig is supplied per query (its `@/`-aliased import +
                // ambient globals resolve through the real configured project the
                // per-query binding opens) — NOT a config-less inferred project.
                //
                // This is a DELIBERATE lower-level OWNED-provider harness: it injects the
                // BARE `TsgoOwnedProvider`, NOT the production `TsgoCompositeProvider`
                // host-aware admission layer (`wrap_host_aware_admission`). The always-
                // present OWNED carrier-diagnostics ADMISSION gate (a non-bound carrier
                // fails closed) is covered hermetically + discriminatingly by
                // `crates/verter_lsp/tests/owned_binding_gate.rs` — it does NOT ride this
                // harness. No carrier-diagnostics ADMISSION-GATE assertion depends on this
                // bare (ungated) path: the carrier tests that DO ride the harness assert
                // POSITIVE carrier DX (a bound-carrier `.vue`/`.svelte` in a configured
                // fixture: aliased imports resolve, a deliberate `TS2322` surfaces,
                // go-to-definition lands) plus FEATURE-position fail-closed (a definition
                // at a comment/non-symbol position) — both served by OWNED's `--lsp`
                // surface, identical to what the production composite delegates for a
                // BOUND carrier. So wrapping the harness in the admission layer would not
                // change any assertion here (and would require the harness to publish an
                // owning snapshot to the composite's binding host).
                let inner =
                    match crate::tsgo::ipc::TsgoTypeProvider::spawn(&tsgo_bin, &root_uri).await {
                        Ok(p) => Arc::new(p),
                        Err(e) => {
                            return handle_absent_provider(
                                self.kind,
                                ProviderUnavailable::SpawnFailed,
                                &format!("tsgo spawn failed: {e}"),
                            )
                        }
                    };
                if self.tsgo_lsp_feature_only {
                    inner
                } else {
                    match crate::tsgo::ipc::TsgoOwnedProvider::attach(inner, &tsgo_bin).await {
                        Ok(owned) => Arc::new(owned),
                        Err(e) => {
                            return handle_absent_provider(
                                self.kind,
                                ProviderUnavailable::SpawnFailed,
                                &format!("tsgo --api attach failed: {e}"),
                            )
                        }
                    }
                }
            }
        };

        let provider_kind = match self.kind {
            TestProviderKind::Tsserver => crate::TypeProviderKind::Tsserver,
            TestProviderKind::Tsgo => crate::TypeProviderKind::Tsgo,
        };
        let suppress_imported_carrier_prewarm = self.suppress_imported_carrier_prewarm;

        let vfs_workspace: Arc<dyn verter_workspace::WorkspaceAccess> =
            Arc::new(verter_workspace::FilesystemWorkspace::new(
                verter_workspace::FilesystemOptions::default(),
            ));
        // Production has no feature latency deadlines. This correctness harness
        // retains an explicit test-only backstop because it deliberately spawns
        // many real providers concurrently under nextest; a broken fixture must
        // fail the test instead of parking the suite. The bound is not shipped.
        let config = HostConfig {
            lsp_method_timeouts: verter_session::LspMethodTimeoutsConfig {
                request_deadlines: verter_session::LspMethodBudgets {
                    hover: std::time::Duration::from_secs(15),
                    goto_definition: std::time::Duration::from_secs(15),
                    completion: std::time::Duration::from_secs(15),
                    references: std::time::Duration::from_secs(15),
                    diagnostics: std::time::Duration::from_secs(15),
                    document_symbols: std::time::Duration::from_secs(15),
                    semantic_tokens: std::time::Duration::from_secs(15),
                    inlay_hints: std::time::Duration::from_secs(15),
                    code_action: std::time::Duration::from_secs(15),
                    rename: std::time::Duration::from_secs(15),
                    other: std::time::Duration::from_secs(15),
                },
                ..HostConfig::default().lsp_method_timeouts
            },
            ..HostConfig::default()
        };
        let host = Arc::new(VerterHost::new(config, vfs_workspace));
        let host_for_server = Arc::clone(&host);
        let type_provider_for_server = Arc::clone(&provider);
        // Construct the server with the per-session store-dir override installed:
        // `VerterLanguageServer::new` builds the tsserver `CarrierPublishCoordinator`
        // (whose backend reads `default_carrier_store_host_version`) and spawns the
        // sync coordinator that captures it, all SYNCHRONOUSLY inside this factory.
        // `with_isolated_store_segment` holds the install lock across that synchronous
        // construction, so the LSP backend resolves the SAME isolated dir the spawn
        // above used and no concurrent session observes this session's segment.
        let (service, _socket) = with_isolated_store_segment(&store_segment, || {
            tower_lsp_server::LspService::new(move |_client| {
                VerterLanguageServer::new(
                    crate::outbound::Outbound::default(),
                    LspConfig {
                        host: Arc::clone(&host_for_server),
                        type_provider: Some(Arc::clone(&type_provider_for_server)),
                        project_sync_mode: crate::ProjectSyncMode::FullProject,
                        type_provider_kind: provider_kind,
                        type_provider_topology: crate::TypeProviderTopology::implied_by(
                            provider_kind,
                        ),
                        mcp_port: None,
                        type_provider_reason: None,
                        type_provider_advisory: None,
                        suppress_imported_carrier_prewarm,
                    },
                )
            })
        });
        let socket = service.inner().outbound().wire();

        // Drain the client socket to prevent backpressure
        let drain_handle = tokio::spawn(async move {
            use futures_util::StreamExt;
            let mut socket = socket;
            while socket.next().await.is_some() {}
        });

        let server = service.inner();
        // The real-provider corpus predates the production default-off policy and
        // intentionally asserts native component/directive/slot hover enrichment
        // alongside TypeScript answers. Opt this test fixture in explicitly;
        // default-off initialization is covered by the configuration and extension
        // tests, while provider-only behavior remains observable in dedicated tests.
        server.enable_native_hover_semantics_for_tests();

        // Build a project registry from the workspace root so verter-internal
        // definition handlers can resolve path aliases (e.g. "@/*" → "./src/*").
        let root_uri = crate::uri::path_to_file_uri_string(&workspace_id);
        let tsconfig_path_str = format!("{workspace_id}/tsconfig.json");
        let vite_opts = verter_workspace::ViteConfigOptions::default();
        let registry_ws = verter_workspace::FilesystemWorkspace::new(
            verter_workspace::FilesystemOptions::default(),
        );
        let build_result = crate::config::ProjectRegistry::from_workspace_roots(
            &registry_ws,
            &[root_uri.clone()],
            &vite_opts,
        );
        // Sync resolver to host's VFS so resolve_import_transient works
        host.configure_projects(
            build_result
                .registry
                .projects()
                .iter()
                .map(|p| p.to_ide_project_config())
                .collect(),
        );

        // Build and install VFS workspace with published snapshot (replaces old resolver_snapshot + project_registry)
        {
            let vfs_ws = Arc::new(verter_workspace::FilesystemWorkspace::new(
                verter_workspace::FilesystemOptions::default(),
            ));
            let vfs_vite_opts = verter_workspace::ViteConfigOptions {
                enabled: false,
                trusted_files: Vec::new(),
                node_path: None,
            };
            let vfs_build = verter_workspace::ProjectGraph::from_workspace_roots(
                &*vfs_ws,
                &[workspace_id.clone()],
                &vfs_vite_opts,
            );
            vfs_ws.set_project_graph(vfs_build.graph);
            if let Some(published) = vfs_ws.load_published() {
                let snapshot_arc = Arc::clone(&published.snapshot);
                let views =
                    crate::workspace_state::build_lsp_views(&*vfs_ws, &snapshot_arc, vec![]);
                vfs_ws.publish_snapshot(verter_workspace::PublishedRoot::with_ext(
                    snapshot_arc,
                    Box::new(views),
                ));
            }
            // This harness models completed `background_init`, including the
            // host-side authority the rename admission gate reads.
            server.swap_vfs_workspace_for_test(vfs_ws);
        }

        // Replicate the lifecycle from `initialized()`:
        // 1. Notify the type provider about workspace folders
        let added = vec![serde_json::json!({
            "uri": root_uri,
            "name": workspace_id.rsplit('/').next().unwrap_or(&workspace_id)
        })];
        let _ = provider.update_workspace_folders(added, vec![]).await;

        // 2. Configure tsconfig paths (e.g. "@/*" → "./src/*") so the provider
        //    can resolve path aliases in go-to-definition and completions.
        let tsconfig_path = std::path::PathBuf::from(&tsconfig_path_str);
        if tsconfig_path.exists() {
            let ws = verter_workspace::FilesystemWorkspace::new(
                verter_workspace::FilesystemOptions::default(),
            );
            if let Some((base_url, paths)) =
                verter_workspace::config::raw_paths_json(&ws, &tsconfig_path_str)
            {
                let _ = provider.configure_paths(&base_url, paths).await;
            }
        }

        let session = RealProviderTestSession {
            service,
            provider,
            workspace_id,
            kind: self.kind,
            carrier_store_dir: session_carrier_store_dir,
            scratch_ordinal: next_scratch_ordinal(),
            skip_reason: std::sync::Mutex::new(None),
            _drain_handle: drain_handle,
            _provider_process_permit: provider_process_permit,
        };

        // Open queued fixture files
        for relative_path in &self.fixture_files {
            session.open_fixture_file(relative_path).await;
        }

        // Open queued virtual files
        for (relative_path, content) in &self.virtual_files {
            session.open_virtual(relative_path, content).await;
        }

        // This harness bypasses `initialized()` and has no WorkspaceScanner.
        // Reproduce the scanner's complete tsserver carrier-publication phase
        // before workspace-wide references/
        // rename tests run; ordinary feature requests still exercise the exact
        // production demand-activation path.
        if matches!(self.kind, TestProviderKind::Tsserver) {
            session.server().test_settle_workspace_carriers().await;
        }

        Some(session)
    }
}

// ---------------------------------------------------------------------------
// Test session
// ---------------------------------------------------------------------------

/// A live LSP server session backed by a real type provider process.
pub(crate) struct RealProviderTestSession {
    service: tower_lsp_server::LspService<VerterLanguageServer>,
    provider: Arc<dyn TypeProvider>,
    workspace_id: String,
    kind: TestProviderKind,
    /// This session's ISOLATED carrier-publish store dir
    /// (`…/verter-carrier-store/<unique-segment>/<workspace-hash>/`). Unique per
    /// session so no carrier-store state leaks between tests; removed on
    /// [`Self::shutdown`]. Both the spawned plugin (via `VERTER_CARRIER_STORE_DIR`)
    /// and the LSP-side publish backend resolve exactly this dir.
    carrier_store_dir: std::path::PathBuf,
    /// Process-unique ordinal naming the files this session creates in the
    /// staged fixture tree. See [`Self::scratch_relative`].
    scratch_ordinal: u64,
    /// The session's DEGRADATION LEDGER: the reason the body stopped short of
    /// its assertions (cold provider warmup, an empty controlled result), or
    /// `None` when nothing degraded.
    ///
    /// This is what the end-of-body receipt derives its status from. Without it
    /// the receipt attested "the generated test function reached its end", which
    /// a body that `return`ed at a warmup guard also does — so a skipped body
    /// minted the same `status=body-returned` line as one that actually ran its
    /// assertions, and a receipt scan could not tell them apart.
    skip_reason: std::sync::Mutex<Option<String>>,
    _drain_handle: tokio::task::JoinHandle<()>,
    /// Held for the entire external-provider lifetime so the Rust test runner cannot
    /// replace a completed session with another process until shutdown has finished.
    _provider_process_permit: tokio::sync::OwnedSemaphorePermit,
}

impl RealProviderTestSession {
    /// Access the underlying server.
    pub(crate) fn server(&self) -> &VerterLanguageServer {
        self.service.inner()
    }

    /// Which provider backend this session uses.
    #[allow(dead_code)]
    pub(crate) fn provider_kind(&self) -> TestProviderKind {
        self.kind
    }

    /// This session's ISOLATED carrier-publish store dir. Unique per session, so
    /// no carrier-store state leaks between tests sharing a fixture workspace root.
    #[allow(dead_code)]
    pub(crate) fn carrier_store_dir(&self) -> &std::path::Path {
        &self.carrier_store_dir
    }

    /// A fixture-relative path, private to this session, for a file the body
    /// creates in the staged fixture tree: `("src/matrix", "ts")` becomes
    /// `src/matrix-<ordinal>.ts`.
    ///
    /// The staged tree is shared by every session over the same fixture in one
    /// process, and `cargo test` runs sessions as concurrent threads of that
    /// process. A fixed scratch name lets two concurrent sessions overwrite,
    /// replace and delete each other's file mid-check.
    pub(crate) fn scratch_relative(&self, stem: &str, extension: &str) -> String {
        format!("{stem}-{}.{extension}", self.scratch_ordinal)
    }

    /// Returns `true` when this session uses TSGO.
    pub(crate) fn is_tsgo(&self) -> bool {
        matches!(self.kind, TestProviderKind::Tsgo)
    }

    /// Record that the body stopped short of its assertions, and why.
    ///
    /// Every documented degradation path funnels through here, so the end-of-body
    /// receipt derives its status from a recorded FACT rather than from control
    /// flow reaching the end of the generated test function. The FIRST reason
    /// wins (it is the one that ended the body).
    fn record_skip(&self, reason: &str) {
        let mut recorded = self
            .skip_reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if recorded.is_none() {
            *recorded = Some(reason.to_string());
        }
    }

    /// The recorded degradation reason, if the body degraded.
    fn recorded_skip(&self) -> Option<String> {
        self.skip_reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Fail-closed gate for a controlled provider result that came back empty.
    ///
    /// A real-provider regression test that needs a NON-empty result from a
    /// known-good fixture (e.g. member completions for `obj.`) must not treat an
    /// empty result as a silent skip: under require-mode (`VERTER_REQUIRE_{TSGO,
    /// TSSERVER}=1`, set in CI) an empty result is a genuine provider /
    /// materialization regression and PANICS. Off require-mode it returns `false`
    /// so the caller can degrade gracefully (`return`), preserving local
    /// ergonomics on a machine where the provider cannot materialize.
    ///
    /// Returns `true` only in the (non-required) skip case so the call reads
    /// `if session.allow_empty_result_skip(reason) { return; }`.
    #[must_use]
    pub(crate) fn allow_empty_result_skip(&self, reason: &str) -> bool {
        if provider_required(self.kind) {
            panic!(
                "{}=1 but the {} real-provider test got an empty result for a controlled \
                 fixture (provider/materialization regression): {reason}",
                self.kind.require_env(),
                self.kind.label(),
            );
        }
        self.record_skip(reason);
        eprintln!("skipping ({}): {reason}", self.kind.label());
        true
    }

    /// Fail-closed gate for a provider WARM-UP that never became ready.
    ///
    /// The sibling of [`Self::allow_empty_result_skip`] for the warm-up phase: a
    /// test body that would `return` early because the provider never warmed up
    /// is VACUOUS — its assertions never ran. Under require-mode
    /// (`VERTER_REQUIRE_{TSGO,TSSERVER}=1`) that vacuity is a hard FAILURE (the
    /// non-vacuity gate); off require-mode it RECORDS the degradation on the
    /// session and returns `true` so the caller can degrade gracefully
    /// (`return`). The single end-of-body receipt then reports
    /// `status=SKIPPED-WARMUP`, so a skipped body can never masquerade as a
    /// completed one in a receipt scan.
    #[must_use]
    pub(crate) fn allow_warmup_skip(&self, test: &str) -> bool {
        if provider_required(self.kind) {
            panic!(
                "{}=1 but {test} never warmed up its {} provider — refusing to skip-as-pass \
                 (non-vacuity gate)",
                self.kind.require_env(),
                self.kind.label(),
            );
        }
        self.record_skip(&format!("{test}: provider never warmed up"));
        eprintln!(
            "skipping ({}): {test} never warmed up its provider",
            self.kind.label()
        );
        true
    }

    /// Emit the SINGLE end-of-body receipt for a generated test.
    ///
    /// The status is DERIVED from the session's degradation ledger, not from the
    /// body having returned: a body that returned at a warmup guard or an
    /// empty-result guard emits `status=SKIPPED-WARMUP reason=…`, and only a body
    /// with nothing recorded emits `status=body-returned`. Paired with
    /// require-mode — where every degradation path panics instead of recording —
    /// a `status=body-returned require_mode=1` line is machine-checkable proof
    /// the body's assertions executed against a live provider.
    pub(crate) fn emit_body_receipt(&self, test: &str) {
        eprintln!(
            "{}",
            body_receipt_line(
                test,
                self.kind.label(),
                provider_required(self.kind),
                self.recorded_skip().as_deref(),
            )
        );
    }

    /// Direct access to the underlying real type provider.
    ///
    /// For provider-level integration tests (diagnostics / completion-detail
    /// parity) that exercise the provider contract directly rather than the full
    /// LSP carrier-mapping path.
    pub(crate) fn provider(&self) -> &Arc<dyn TypeProvider> {
        &self.provider
    }

    /// Open a generated `.tsx`/`.ts` file DIRECTLY in the type provider (as an
    /// editor-open buffer that triggers diagnostics) and return its provider
    /// path. Used by provider-level integration tests to drive the real backend's
    /// own diagnostics / completion paths without the Vue carrier indirection.
    ///
    /// The path is rooted under the fixture workspace so the provider resolves it
    /// against the fixture's `tsconfig` + `node_modules`.
    pub(crate) async fn open_in_provider(&self, relative_path: &str, content: &str) -> String {
        let abs_path = format!("{}/{relative_path}", self.workspace_id);
        self.provider
            .open_file(&abs_path, content)
            .await
            .expect("provider open_file should succeed");
        abs_path
    }

    /// Open an on-disk fixture file DIRECTLY in the type provider, reading its
    /// real disk content, and return `(provider_path, content)`.
    ///
    /// This reads a file that PHYSICALLY EXISTS on disk under the fixture
    /// `tsconfig` `include` and opens it with that real content, so it is a
    /// CONFIGURED-PROJECT member on both providers. Contrast [`open_in_provider`],
    /// which opens whatever inline content the caller passes at the given path: a
    /// synthetic path with no on-disk counterpart lands such a buffer in tsserver's
    /// *inferred* project, whose auto-import map excludes configured-project
    /// siblings. Use THIS helper when the use-site must be a real tsconfig member —
    /// the realistic shape for a PLAIN on-disk script use-site of provider-level
    /// features (auto-import resolve) that depend on the use-site being part of the
    /// same tsconfig project as the workspace export it imports. It does NOT model a
    /// framework carrier's generated virtual TSX, whose project membership for
    /// tsserver is a separate concern.
    ///
    /// The disk read is owned HERE (the test-fixture-read boundary) so callers
    /// receive the content without an extra `std::fs` read of their own.
    pub(crate) async fn open_fixture_in_provider(&self, relative_path: &str) -> (String, String) {
        let abs_path = format!("{}/{relative_path}", self.workspace_id);
        let content = std::fs::read_to_string(&abs_path)
            .unwrap_or_else(|e| panic!("fixture file should exist on disk: {abs_path}: {e}"));
        self.provider
            .open_file(&abs_path, &content)
            .await
            .expect("provider open_file should succeed");
        (abs_path, content)
    }

    /// Build a `file://` URI from a fixture-relative path.
    #[allow(dead_code)]
    pub(crate) fn workspace_uri(&self, relative_path: &str) -> Uri {
        crate::uri::path_to_file_uri(&format!("{}/{relative_path}", self.workspace_id))
            .expect("workspace uri")
    }

    /// Read a file from the fixture on disk and open it in the server (no disk writes).
    pub(crate) async fn open_fixture_file(&self, relative_path: &str) -> Uri {
        let abs_path = format!("{}/{relative_path}", self.workspace_id);
        let source = std::fs::read_to_string(&abs_path)
            .unwrap_or_else(|e| panic!("fixture file should exist: {abs_path}: {e}"));
        let uri = crate::uri::path_to_file_uri(&abs_path).expect("fixture file uri");
        self.server()
            .did_open(DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri: uri.clone(),
                    language_id: language_id_for(relative_path),
                    version: 1,
                    text: source,
                },
            })
            .await;
        uri
    }

    /// Open inline content under a virtual path within the fixture root (no disk I/O).
    pub(crate) async fn open_virtual(&self, relative_path: &str, content: &str) -> Uri {
        let abs_path = format!("{}/{relative_path}", self.workspace_id);
        let uri = crate::uri::path_to_file_uri(&abs_path).expect("virtual file uri");
        self.server()
            .did_open(DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri: uri.clone(),
                    language_id: language_id_for(relative_path),
                    version: 1,
                    text: content.to_string(),
                },
            })
            .await;
        uri
    }

    /// The committed carrier [`crate::provider_sync::ProviderSyncState`] for an open
    /// carrier-source URI, or `None` when none has been committed.
    ///
    /// Surfaces the provider-neutral ownership backbone state the carrier-sync
    /// gateway commits when a `.vue`/`.svelte` carrier becomes a configured-project
    /// member, so a real-provider proof can tie a flowing carrier diagnostic to that
    /// membership (an `Owned`, background-loaded state) rather than to a bare
    /// diagnostic appearing by happenstance.
    pub(crate) fn provider_sync_state(
        &self,
        uri: &Uri,
    ) -> Option<crate::provider_sync::ProviderSyncState> {
        self.server().test_provider_sync_state(uri)
    }

    /// Ensure the current file is synced to the type provider.
    pub(crate) async fn ensure_synced(&self, uri: &Uri) {
        self.server().test_ensure_synced(uri).await;
    }

    /// Join the background import-publication pass in test setup so a
    /// capture-only cross-file request begins with a committed readiness receipt.
    pub(crate) async fn settle_import_dependencies(&self, uri: &Uri) {
        self.server().test_settle_import_dependencies(uri).await;
    }

    /// Get completion labels at a position.
    pub(crate) async fn completion_labels(
        &self,
        uri: &Uri,
        position: Position,
        trigger: Option<&str>,
    ) -> Vec<String> {
        let params = CompletionParams {
            text_document_position: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                position,
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: Some(CompletionContext {
                trigger_kind: trigger
                    .map(|_| CompletionTriggerKind::TRIGGER_CHARACTER)
                    .unwrap_or(CompletionTriggerKind::INVOKED),
                trigger_character: trigger.map(str::to_string),
            }),
        };
        match self.server().completion(params).await {
            Ok(Some(CompletionResponse::Array(items))) => {
                items.into_iter().map(|item| item.label).collect()
            }
            Ok(Some(CompletionResponse::List(list))) => {
                list.items.into_iter().map(|item| item.label).collect()
            }
            Ok(None) => Vec::new(),
            Err(e) => {
                eprintln!("completion error: {e}");
                Vec::new()
            }
        }
    }

    /// Get hover text at a position: `None` only when the server answered with
    /// no hover.
    ///
    /// A failed request panics with its error instead. The RPC failures this
    /// harness can see — its own request deadline elapsing, a
    /// `ContentModified` — are not a server that answered without content, and
    /// reporting them as `None` blames the feature under test for a request
    /// that never produced an answer.
    pub(crate) async fn hover_text(&self, uri: &Uri, position: Position) -> Option<String> {
        let started = std::time::Instant::now();
        self.hover_result(uri, position)
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "hover request at {}:{} in {} failed after {:?}: {error}",
                    position.line,
                    position.character,
                    uri.as_str(),
                    started.elapsed(),
                )
            })
    }

    /// Hover text at a position, or the RPC error the request answered with.
    ///
    /// For a caller that re-requests on `ContentModified` the way an editor
    /// does; every other caller wants [`Self::hover_text`].
    pub(crate) async fn hover_result(
        &self,
        uri: &Uri,
        position: Position,
    ) -> tower_lsp_server::jsonrpc::Result<Option<String>> {
        let params = HoverParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                position,
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
        };
        Ok(self
            .server()
            .hover(params)
            .await?
            .map(|hover| match hover.contents {
                HoverContents::Markup(m) => m.value,
                HoverContents::Scalar(MarkedString::String(s)) => s,
                HoverContents::Scalar(MarkedString::LanguageString(ls)) => ls.value,
                HoverContents::Array(items) => items
                    .into_iter()
                    .map(|item| match item {
                        MarkedString::String(s) => s,
                        MarkedString::LanguageString(ls) => ls.value,
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            }))
    }

    /// Get signature help at a position (raw LSP `SignatureHelp`).
    pub(crate) async fn signature_help(
        &self,
        uri: &Uri,
        position: Position,
    ) -> Option<SignatureHelp> {
        let params = SignatureHelpParams {
            context: None,
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                position,
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
        };
        match self.server().signature_help(params).await {
            Ok(help) => help,
            Err(e) => {
                eprintln!("signature_help error: {e}");
                None
            }
        }
    }

    /// Get go-to-definition locations at a position.
    pub(crate) async fn definitions(
        &self,
        uri: &Uri,
        position: Position,
    ) -> Option<GotoDefinitionResponse> {
        // Earlier native lookups can advance this document's generation.
        // Semantic fixtures observe the completed publication, not a warm label.
        self.server().test_settle_open_document(uri).await;
        let params = GotoDefinitionParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                position,
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        match self.server().goto_definition(params).await {
            Ok(resp) => resp,
            Err(e) => {
                eprintln!("goto_definition error: {e}");
                None
            }
        }
    }

    /// Get go-to-definition locations flattened to `Vec<Location>`.
    pub(crate) async fn definition_locations(
        &self,
        uri: &Uri,
        position: Position,
    ) -> Vec<Location> {
        match self.definitions(uri, position).await {
            Some(GotoDefinitionResponse::Scalar(loc)) => vec![loc],
            Some(GotoDefinitionResponse::Array(locs)) => locs,
            Some(GotoDefinitionResponse::Link(links)) => links
                .into_iter()
                .map(|link| Location {
                    uri: link.target_uri,
                    range: link.target_selection_range,
                })
                .collect(),
            None => Vec::new(),
        }
    }

    /// Query the real provider at the generated offset for a carrier position,
    /// bypassing LSP result mapping. This lets integration tests distinguish a
    /// provider-resolution failure from a generated-target remapping failure.
    pub(crate) async fn raw_provider_definitions(
        &self,
        uri: &Uri,
        position: Position,
    ) -> Vec<verter_type_runtime::TypeLocation> {
        let Some(ctx) = self.server().test_type_provider_context(uri) else {
            return Vec::new();
        };
        let Some(offset) = crate::type_provider::merge::carrier_position_to_tsx_offset_validated(
            &position,
            &ctx.carrier_line_index,
            &ctx.mapper,
            &ctx.tsx_line_index,
        ) else {
            return Vec::new();
        };
        self.provider
            .get_definition(
                &crate::type_provider::traits::ProviderQuery::at_engine_surface(&ctx.tsx_path),
                offset,
            )
            .await
            .unwrap_or_default()
    }

    /// Get references at a position (includes declaration).
    pub(crate) async fn references(&self, uri: &Uri, position: Position) -> Vec<Location> {
        let params = ReferenceParams {
            text_document_position: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                position,
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            context: ReferenceContext {
                include_declaration: true,
            },
        };
        match self.server().references(params).await {
            Ok(Some(locs)) => locs,
            Ok(None) => Vec::new(),
            Err(e) => {
                eprintln!("references error: {e}");
                Vec::new()
            }
        }
    }

    /// Call prepare_rename at a position.
    pub(crate) async fn prepare_rename(
        &self,
        uri: &Uri,
        position: Position,
    ) -> Option<PrepareRenameResponse> {
        let params = TextDocumentPositionParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            position,
        };
        match self.server().prepare_rename(params).await {
            Ok(resp) => resp,
            Err(e) => {
                eprintln!("prepare_rename error: {e}");
                None
            }
        }
    }

    /// Call rename at a position with a new name.
    pub(crate) async fn rename_edits(
        &self,
        uri: &Uri,
        position: Position,
        new_name: &str,
    ) -> Option<WorkspaceEdit> {
        let params = RenameParams {
            text_document_position: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                position,
            },
            new_name: new_name.to_string(),
            work_done_progress_params: Default::default(),
        };
        match self.server().rename(params).await {
            Ok(resp) => resp,
            Err(e) => {
                eprintln!("rename error: {e}");
                None
            }
        }
    }

    /// Get document symbols flattened to a list of names.
    pub(crate) async fn document_symbols(&self, uri: &Uri) -> Vec<String> {
        let params = DocumentSymbolParams {
            text_document: TextDocumentIdentifier { uri: uri.clone() },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        match self.server().document_symbol(params).await {
            Ok(Some(DocumentSymbolResponse::Flat(syms))) => {
                syms.into_iter().map(|s| s.name).collect()
            }
            Ok(Some(DocumentSymbolResponse::Nested(syms))) => {
                fn collect_names(syms: Vec<DocumentSymbol>, out: &mut Vec<String>) {
                    for s in syms {
                        out.push(s.name);
                        if let Some(children) = s.children {
                            collect_names(children, out);
                        }
                    }
                }
                let mut names = Vec::new();
                collect_names(syms, &mut names);
                names
            }
            Ok(None) => Vec::new(),
            Err(e) => {
                eprintln!("document_symbol error: {e}");
                Vec::new()
            }
        }
    }

    /// Extract a filesystem path from a URI (for assertions and fixture reads).
    ///
    /// Routes through the single canonical-path owner
    /// ([`crate::documents::uri_to_canonical_id`]) so the produced path is
    /// byte-equal to every other producer and is a REAL path a test can open:
    /// it percent-decodes, restores the leading `/` on Unix, and lowercases the
    /// Windows drive letter.
    pub(crate) fn uri_to_path(uri: &Uri) -> String {
        crate::documents::uri_to_canonical_id(uri)
    }

    /// Retry-loop waiting for the provider to warm up.
    ///
    /// Probes completion at `needle + delta` and checks if `expected_label` appears.
    /// Returns `true` if the provider warms up within the retry budget, `false` on timeout.
    pub(crate) async fn wait_until_ready(
        &self,
        uri: &Uri,
        needle: &str,
        delta: usize,
        expected_label: &str,
    ) -> bool {
        let position = self.find_position(uri, needle, delta);
        for attempt in 0..5 {
            self.ensure_synced(uri).await;
            let labels = self.completion_labels(uri, position, None).await;
            if labels.contains(&expected_label.to_string()) {
                return true;
            }
            if attempt < 4 {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        }
        false
    }

    /// Fail-closed variant of [`Self::wait_until_ready`] for tests whose
    /// resolution-dependent assertions only run once the provider is warm.
    ///
    /// A plain `if !wait_until_ready(..) { return; }` guard is VACUOUS under the
    /// require gate: on a cold provider the test returns green without ever
    /// reaching its assertions, yet a required-but-cold provider should be a HARD
    /// failure. This helper closes that gap by routing the not-ready case through
    /// the same require-mode policy as an absent provider:
    ///
    /// - ready → `true` (the caller proceeds to its assertions);
    /// - NOT ready AND this provider's REQUIRE env is set
    ///   (`VERTER_REQUIRE_{TSSERVER,TSGO}=1`) → **panic** so the CI gate fails
    ///   loudly instead of reporting a green it never earned;
    /// - NOT ready and NOT required → `false` (the caller does the existing
    ///   graceful local skip — `return`).
    ///
    /// Net effect under the REQUIRE gate: every call site MUST reach its
    /// resolution assertion or panic — there is no silent green.
    pub(crate) async fn require_or_skip_ready(
        &self,
        uri: &Uri,
        needle: &str,
        delta: usize,
        expected_label: &str,
    ) -> bool {
        if self
            .wait_until_ready(uri, needle, delta, expected_label)
            .await
        {
            return true;
        }
        if provider_required(self.kind) {
            panic!(
                "{}=1 but the {} real-provider test never warmed up for {} \
                 (expected completion `{expected_label}` at `{needle}`+{delta}): \
                 a required provider that cannot resolve is a HARD failure, not a skip",
                self.kind.require_env(),
                self.kind.label(),
                uri.as_str(),
            );
        }
        self.record_skip(&format!("provider-not-warmed-up:{}", uri.as_str()));
        eprintln!(
            "skipping ({}): provider not warmed up for {}",
            self.kind.label(),
            uri.as_str()
        );
        false
    }

    /// MERGED (Verter template/lint + type-provider) diagnostics for an open carrier
    /// document, mapped back onto the carrier source ranges.
    ///
    /// Drives the same `publish_full_diagnostics` merge path the server uses, but
    /// RETURNS the set (the harness drains the client socket, so a pushed set is not
    /// readable). Ensures the carrier is synced first and retries briefly while the
    /// provider's inferred project warms up, so a semantic diagnostic (e.g. a
    /// missing-default-export TS error) that only appears once the program is built
    /// is observed without a flaky first-shot empty read.
    pub(crate) async fn merged_diagnostics(&self, uri: &Uri) -> Vec<Diagnostic> {
        self.merged_diagnostics_until(uri, |diagnostics| !diagnostics.is_empty())
            .await
    }

    /// Retry merged diagnostics until the caller's exact semantic predicate is
    /// present. A non-empty partial publish is not necessarily the settled
    /// project result the test is waiting for.
    pub(crate) async fn merged_diagnostics_until(
        &self,
        uri: &Uri,
        predicate: impl Fn(&[Diagnostic]) -> bool,
    ) -> Vec<Diagnostic> {
        let mut last = Vec::new();
        for attempt in 0..8 {
            self.ensure_synced(uri).await;
            let diags = self.server().test_merged_diagnostics(uri).await;
            if predicate(&diags) {
                return diags;
            }
            last = diags;
            if attempt < 7 {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
        }
        last
    }

    /// Make `relative_path` appear in the fixture workspace COMPLETE, in one
    /// rename, and remove it again when the returned guard drops (a panicking
    /// body included, so a failed run cannot leave strays in the shared tree).
    ///
    /// A create-then-write lets the provider's own directory watcher read the
    /// file between the two steps and keep the empty text.
    pub(crate) fn publish_workspace_file(
        &self,
        relative_path: &str,
        content: &str,
    ) -> PublishedWorkspaceFile {
        let target =
            std::path::PathBuf::from(Self::uri_to_path(&self.workspace_uri(relative_path)));
        let staged = std::path::PathBuf::from(Self::uri_to_path(&self.workspace_uri("")))
            .parent()
            .expect("the staged fixture has a parent")
            .join(format!(
                "{}.staged",
                target
                    .file_name()
                    .expect("a published file has a name")
                    .to_string_lossy()
            ));
        std::fs::write(&staged, content).expect("stage the workspace file");
        std::fs::rename(&staged, &target).expect("publish the workspace file");
        PublishedWorkspaceFile(target)
    }

    /// Shut down the type provider process and remove this session's isolated
    /// carrier-publish store dir.
    ///
    /// The per-session store tree is owned by THIS session, so removing it on
    /// shutdown keeps the temp dir from accumulating one tree per test across a run
    /// (the production store is long-lived and shared per workspace; the isolated
    /// test tree is not). Best-effort: a removal failure (e.g. the plugin process
    /// still holds a handle on a slow shutdown) is non-fatal — the OS temp dir is
    /// reclaimed eventually and the unique segment guarantees no cross-test reuse.
    pub(crate) async fn shutdown(self) {
        let _ = self.provider.shutdown().await;
        self._drain_handle.abort();
        let _ = std::fs::remove_dir_all(&self.carrier_store_dir);
    }
}

/// A file [`RealProviderTestSession::publish_workspace_file`] placed in the
/// fixture workspace. Removed on drop.
pub(crate) struct PublishedWorkspaceFile(std::path::PathBuf);

impl PublishedWorkspaceFile {
    /// Replace a fixture's bytes atomically while retaining the same project
    /// member and cleanup owner. A watcher never observes a partially written
    /// source, and a matrix can change content without adding a root per case.
    pub(crate) fn replace_contents(&self, content: &str) {
        use std::io::Write;
        let mut staged = tempfile::NamedTempFile::new_in(self.0.parent().expect("fixture parent"))
            .expect("stage replacement fixture bytes");
        staged
            .write_all(content.as_bytes())
            .expect("write replacement fixture bytes");
        // A Windows watcher can briefly hold the previous file without
        // FILE_SHARE_DELETE. Retry only the atomic rename in that case, keeping
        // the staged bytes intact. Permanent failures must still fail the test.
        let started = std::time::Instant::now();
        while let Err(err) = staged.persist(&self.0) {
            if !cfg!(windows)
                || !matches!(err.error.raw_os_error(), Some(5 | 32))
                || started.elapsed() >= std::time::Duration::from_secs(2)
            {
                panic!("publish replacement fixture bytes: {err}");
            }
            staged = err.file;
            std::thread::yield_now();
        }
    }

    /// Delete the file now, as an external tool would.
    pub(crate) fn delete_from_disk(&self) {
        std::fs::remove_file(&self.0).expect("delete the published workspace file");
    }
}

impl Drop for PublishedWorkspaceFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A UNIQUE carrier-store host-version segment for one test session.
///
/// Used to isolate each real-provider session's on-disk carrier store (see
/// [`TestSessionBuilder::build`]). It keeps the live package-version prefix (so the
/// per-session trees still cluster under the version, matching production layout)
/// and appends a triple that is unique both across PROCESSES (nextest runs one
/// process per test) and WITHIN a process (`cargo test` runs sessions as concurrent
/// threads): the process id, a process-monotonic counter, and a nanosecond clock
/// reading. The result is a portable path segment — only `[0-9a-z.-]`, no
/// NTFS-illegal characters — so it is a valid directory name on every platform.
pub(crate) fn unique_store_segment() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!(
        "{version}-test-{pid}-{seq}-{nanos}",
        version = env!("CARGO_PKG_VERSION"),
    )
}

/// A process-monotonic ordinal for [`RealProviderTestSession::scratch_relative`].
/// Each process stages its own fixture copy, so process-unique is sufficient.
fn next_scratch_ordinal() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// Run `build` with `segment` installed as the active carrier-store host-version
/// override, restoring the prior state afterward.
///
/// The override is read by `default_carrier_store_host_version`, which is the
/// single function BOTH the LSP-side publish backend
/// ([`crate::external_ts::TsserverEngineBackend::with_default_host_version`]) and
/// the tsserver spawn-dir string ([`crate::external_ts::default_carrier_store_dir_string`])
/// call — so installing one segment moves both onto the same per-session ISOLATED
/// dir. `build` MUST be the synchronous server construction (the
/// `LspService::new` whose factory runs `VerterLanguageServer::new`): the install
/// lock is held across it (no `.await`), so a concurrent session never observes
/// this session's segment and the process-global override stays race-free.
///
/// This is the SHARED isolation seam for every real-tsserver test that builds its
/// own server (both [`TestSessionBuilder::build`] and the hand-rolled direct-spawn
/// tests in `server_tests`), so a single derivation keeps the publish side and the
/// plugin side in agreement on the per-session dir.
pub(crate) fn with_isolated_store_segment<T>(segment: &str, build: impl FnOnce() -> T) -> T {
    let _install_guard = crate::external_ts::test_store_dir_override::install_lock();
    crate::external_ts::test_store_dir_override::set(segment);
    let built = build();
    crate::external_ts::test_store_dir_override::clear();
    built
}

/// Materialize the vendored `@pkg/ui` node-modules package (a TS-declared Vue
/// component exported via package `exports`) into a fixture's `node_modules` at
/// runtime, returning the workspace root.
///
/// `node_modules` is gitignored repo-wide, so a vendored package cannot be
/// committed; the import-matrix nodenext test creates its own dependency this
/// way (hermetic, reproducible, no external corpus). The disk write lives here
/// in the (fixture-setup) harness — the same test-fixture-write category as the
/// rest of this module — rather than in the test file. Paths use `PathBuf::join`
/// (cross-platform).
pub(crate) fn materialize_pkg_ui(fixture: &str) -> std::path::PathBuf {
    let root = std::path::PathBuf::from(fixture_workspace_root(fixture));
    let pkg = root.join("node_modules").join("@pkg").join("ui");
    let dist = pkg.join("dist");
    std::fs::create_dir_all(&dist).expect("create @pkg/ui dist dir");
    std::fs::write(
        pkg.join("package.json"),
        r#"{
  "name": "@pkg/ui",
  "version": "1.0.0",
  "type": "module",
  "exports": {
    ".": { "types": "./dist/index.d.ts", "import": "./dist/index.js" }
  }
}
"#,
    )
    .expect("write @pkg/ui package.json");
    std::fs::write(
        dist.join("index.d.ts"),
        "import type { DefineComponent } from \"vue\";\n\
         export declare const PkgComp: DefineComponent<{ pkgRootOnly: string }>;\n",
    )
    .expect("write @pkg/ui index.d.ts");
    std::fs::write(dist.join("index.js"), "export const PkgComp = {};\n")
        .expect("write @pkg/ui index.js");
    root
}

/// Materialize the vendored `@pkg/vuecomp` node-modules package (whose only
/// component export is a RAW `.vue` SFC) into a fixture's `node_modules` at
/// runtime, returning the workspace root. Same rationale/category as
/// [`materialize_pkg_ui`].
pub(crate) fn materialize_pkg_vuecomp(fixture: &str) -> std::path::PathBuf {
    let root = std::path::PathBuf::from(fixture_workspace_root(fixture));
    let pkg = root.join("node_modules").join("@pkg").join("vuecomp");
    std::fs::create_dir_all(&pkg).expect("create @pkg/vuecomp dir");
    std::fs::write(
        pkg.join("package.json"),
        r#"{
  "name": "@pkg/vuecomp",
  "version": "1.0.0",
  "type": "module",
  "exports": { "./Vendored.vue": "./Vendored.vue" }
}
"#,
    )
    .expect("write @pkg/vuecomp package.json");
    std::fs::write(
        pkg.join("Vendored.vue"),
        "<script setup lang=\"ts\">\ndefineProps<{ vendoredVueOnly: string }>()\n</script>\n\
         <template><div>{{ vendoredVueOnly }}</div></template>\n",
    )
    .expect("write Vendored.vue");
    root
}

/// Link one already-resolved package directory into a fixture's `node_modules`
/// under `link_name`, cross-platform. On Windows a **directory junction**
/// A FLAT, dependency-free `vue` type stub: exactly the surface the generated Vue
/// component IDE/API carriers consume (`defineComponent`, `PublicProps`,
/// `HTMLAttributes`). See [`materialize_external_ts_dx_deps`] for why a stub is
/// preferred over the real pnpm-installed `vue` here.
const VUE_TYPE_STUB_DTS: &str = r#"// Minimal `vue` type surface for the external-TS-DX fixture carriers.
export type PublicProps = { class?: unknown; style?: unknown };
export type HTMLAttributes = Record<string, unknown>;
export interface GlobalComponents {}
export declare function defineComponent<P = {}>(options: P): {
  new (...args: any[]): { $props: P };
};
export {};
"#;

/// The official `vue/jsx-runtime` export shape consumed by the managed-tsgo
/// owner-bound JSX adapter. Keep this deliberately narrow: the fixture renders
/// only a `div`, so an open string index would make unknown intrinsic elements
/// silently type-check and weaken the carrier-navigation contract.
const VUE_JSX_RUNTIME_STUB_DTS: &str = r#"import type { HTMLAttributes } from "../index";
export namespace JSX {
  interface Element {}
  interface ElementClass { $props: {} }
  interface ElementAttributesProperty { $props: {} }
  interface ElementChildrenAttribute {}
  interface IntrinsicElements { div: HTMLAttributes }
  interface IntrinsicAttributes {}
}
"#;

/// The in-repo vendored minimal `svelte` package (`index.d.ts`,
/// `elements.d.ts`, `attachments.d.ts`, `store.d.ts`, `transition.d.ts`,
/// `animate.d.ts`, `package.json`) — the SAME hermetic Svelte 5 surface the
/// session-side type-check gate vendors, embedded at compile time so the
/// fixture never depends on a cwd-relative path or an npm install.
///
/// A hand-rolled single-file stub is NOT sufficient here: the generated
/// `.svelte.tsx` prelude imports `svelte/store`, `svelte/attachments`,
/// `svelte/transition` and `svelte/animate`, and the managed-tsgo Svelte JSX
/// asset preparation ([`crate::svelte_assets`]) REQUIRES the owner package to
/// declare an `./elements` type export — a package without it is rejected as
/// unusable, so the carrier reaches the engine UNSPECIALIZED (its `svelte`
/// imports unresolved) alongside a `svelte-package-unusable` diagnostic.
/// Modelling the real export map is what makes the Svelte assertions in this
/// fixture exercise the production path instead of a degraded one.
pub(crate) const VENDORED_SVELTE_PACKAGE: &[(&str, &str)] = &[
    (
        "package.json",
        include_str!(
            "../../verter_session/tests/cases/svelte_typecheck_gate/vendor_svelte/package.json"
        ),
    ),
    (
        "index.d.ts",
        include_str!(
            "../../verter_session/tests/cases/svelte_typecheck_gate/vendor_svelte/index.d.ts"
        ),
    ),
    (
        "elements.d.ts",
        include_str!(
            "../../verter_session/tests/cases/svelte_typecheck_gate/vendor_svelte/elements.d.ts"
        ),
    ),
    (
        "attachments.d.ts",
        include_str!(
            "../../verter_session/tests/cases/svelte_typecheck_gate/vendor_svelte/attachments.d.ts"
        ),
    ),
    (
        "store.d.ts",
        include_str!(
            "../../verter_session/tests/cases/svelte_typecheck_gate/vendor_svelte/store.d.ts"
        ),
    ),
    (
        "transition.d.ts",
        include_str!(
            "../../verter_session/tests/cases/svelte_typecheck_gate/vendor_svelte/transition.d.ts"
        ),
    ),
    (
        "animate.d.ts",
        include_str!(
            "../../verter_session/tests/cases/svelte_typecheck_gate/vendor_svelte/animate.d.ts"
        ),
    ),
];

/// Make the `external-ts-dx` fixture self-sufficient for the §2.9 plain-`.ts`-
/// imports-`.vue`/`.svelte` enhanced-DX contract: provide a flat dependency-free
/// `vue` type stub and materialise an explicit installed `@verter/types` package
/// from the bundled standalone declaration. This exercises installed-package
/// precedence; production fallback is virtual and does not write `node_modules`.
///
/// `node_modules` is gitignored repo-wide, so these deps cannot be committed and
/// must be materialised at test time (the same fixture-setup category as
/// [`materialize_pkg_ui`]). The generated component carriers reference `vue` and
/// `@verter/types`; without them the `$props` surface degrades to `any` and the
/// types-flow assertions become vacuous. A hand-written flat stub keeps the
/// surface honest and deterministic while staying hermetic — no external corpus,
/// no fragile pnpm-store transitive-symlink resolution.
///
/// Returns the fixture workspace root.
pub(crate) fn materialize_external_ts_dx_deps() -> std::path::PathBuf {
    static MATERIALIZED: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    MATERIALIZED
        .get_or_init(|| {
            let root = std::path::PathBuf::from(fixture_workspace_root("external-ts-dx"));
            let node_modules = root.join("node_modules");
            std::fs::create_dir_all(&node_modules)
                .expect("create external-ts-dx node_modules");

            // A FLAT, self-contained `vue` type stub providing exactly the surface the
            // generated component IDE/API carriers consume (`defineComponent`,
            // `PublicProps`, `HTMLAttributes`) plus the official `./jsx-runtime` export
            // the managed-tsgo owner adapter validates. Hand-written + dependency-free
            // keeps the declared prop surface deterministic without dragging in Vue's
            // transitive `@vue/*` + `csstype` closure.
            let vue_dir = node_modules.join("vue");
            let vue_jsx_runtime_dir = vue_dir.join("jsx-runtime");
            std::fs::create_dir_all(&vue_jsx_runtime_dir)
                .expect("create external-ts-dx vue/jsx-runtime");
            std::fs::write(vue_dir.join("index.d.ts"), VUE_TYPE_STUB_DTS)
                .expect("write external-ts-dx vue types");
            std::fs::write(
                vue_jsx_runtime_dir.join("index.d.ts"),
                VUE_JSX_RUNTIME_STUB_DTS,
            )
            .expect("write external-ts-dx vue/jsx-runtime types");
            std::fs::write(
                vue_dir.join("package.json"),
                r#"{"name":"vue","version":"3.0.0-stub","types":"index.d.ts","exports":{".":{"types":"./index.d.ts"},"./jsx-runtime":{"types":"./jsx-runtime/index.d.ts"}}}"#,
            )
            .expect("write external-ts-dx vue manifest");

            // The Svelte carrier's generated IDE TSX consumes the native Svelte 5
            // surface (`Component<Props, Exports, Bindings>` in the public facade,
            // plus `svelte/store` / `svelte/attachments` / `svelte/transition` /
            // `svelte/animate` in the prelude) AND its owner-bound JSX asset
            // preparation resolves the package's `./elements` type export. Vendor
            // the real (minimal) Svelte 5 export map so the fixture verifies the
            // authored prop surface through the production path instead of
            // degrading through an unresolved or malformed `svelte` install.
            let svelte_dir = node_modules.join("svelte");
            std::fs::create_dir_all(&svelte_dir).expect("create external-ts-dx svelte package");
            for (name, contents) in VENDORED_SVELTE_PACKAGE {
                std::fs::write(svelte_dir.join(name), contents)
                    .unwrap_or_else(|e| panic!("write external-ts-dx svelte {name}: {e}"));
            }

            // `@verter/types` from the bundled standalone declaration.
            let types_dir = node_modules.join("@verter").join("types");
            std::fs::create_dir_all(&types_dir)
                .expect("create external-ts-dx @verter/types");
            std::fs::write(
                types_dir.join("index.d.ts"),
                verter_session::VERTER_TYPES_STANDALONE_DTS,
            )
            .expect("write external-ts-dx @verter/types declarations");
            std::fs::write(
                types_dir.join("package.json"),
                r#"{"name":"@verter/types","types":"index.d.ts"}"#,
            )
            .expect("write external-ts-dx @verter/types manifest");

            root
        })
        .clone()
}

/// Infer a language ID from a file extension.
fn language_id_for(path: &str) -> String {
    if path.ends_with(".vue") {
        "vue".to_string()
    } else if path.ends_with(".ts") || path.ends_with(".tsx") {
        "typescript".to_string()
    } else if path.ends_with(".js") || path.ends_with(".jsx") {
        "javascript".to_string()
    } else {
        "plaintext".to_string()
    }
}

// ---------------------------------------------------------------------------
// Macro
// ---------------------------------------------------------------------------

/// `file:start..end`, in bytes.
pub(crate) fn place(path: &str, start: usize, end: usize) -> String {
    format!("{path}:{start}..{end}")
}

/// Where the embedding library leads from `offset` in `source`, as [`place`]s.
pub(crate) fn library_targets(
    files: impl verter_embed::FileAccess + 'static,
    path: &str,
    source: &str,
    offset: usize,
) -> Vec<String> {
    let input = verter_embed::ComponentInput::new(path, source);
    let options = verter_embed::NavigateOptions::new();
    let found =
        verter_embed::navigate(&input, offset, files, &options).expect("a readable component");
    let places = found.targets.iter().map(|target| {
        let at = target.location.original().expect("an original place");
        place(&at.path, at.range.start, at.range.end)
    });
    places.collect()
}

/// Generate two `#[tokio::test]` functions (one per provider) from a single async test body.
///
/// The test body is an `async fn` taking `session: &RealProviderTestSession`.
///
/// Usage:
/// ```ignore
/// real_provider_test!(test_name, fixture = "single-project", async fn run(session) {
///     let uri = session.open_fixture_file("src/App.vue").await;
///     // ...assertions...
/// });
/// ```
macro_rules! real_provider_test {
    ($name:ident, fixture = $fixture:expr, async fn $fn_name:ident ($session:ident) $body:block) => {
        paste::paste! {
            #[test]
            fn [<$name _tsserver>]() {
                $crate::run_on_serve_thread(|| {
                    tokio::runtime::Builder::new_multi_thread()
                        .enable_all()
                        .build()
                        .expect("real-provider test runtime must build")
                        .block_on(async {
                            let Some(session) = $crate::test_harness::TestSessionBuilder::new(
                                $crate::test_harness::TestProviderKind::Tsserver,
                            )
                            .fixture($fixture)
                            .build()
                            .await
                            else {
                                return;
                            };
                            async fn $fn_name($session: &$crate::test_harness::RealProviderTestSession)
                                $body
                            $fn_name(&session).await;
                            session.emit_body_receipt(stringify!([<$name _tsserver>]));
                            session.shutdown().await;
                        });
                });
            }

            #[test]
            fn [<$name _tsgo>]() {
                $crate::run_on_serve_thread(|| {
                    tokio::runtime::Builder::new_multi_thread()
                        .enable_all()
                        .build()
                        .expect("real-provider test runtime must build")
                        .block_on(async {
                            let Some(session) = $crate::test_harness::TestSessionBuilder::new(
                                $crate::test_harness::TestProviderKind::Tsgo,
                            )
                            .fixture($fixture)
                            .build()
                            .await
                            else {
                                return;
                            };
                            async fn $fn_name($session: &$crate::test_harness::RealProviderTestSession)
                                $body
                            $fn_name(&session).await;
                            session.emit_body_receipt(stringify!([<$name _tsgo>]));
                            session.shutdown().await;
                        });
                });
            }
        }
    };
}

pub(crate) use real_provider_test;

#[path = "test_harness_macros.rs"]
mod test_harness_macros;
pub(crate) use test_harness_macros::canary_assert_known_limitation;

#[cfg(test)]
#[path = "test_harness_tests.rs"]
mod test_harness_tests;
