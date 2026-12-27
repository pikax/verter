use rustc_hash::FxHashMap;
#[cfg(any(test, feature = "semantic-observe"))]
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::audit_sink::VfsAuditLayer;
use crate::changes::{ChangeResult, WorkspaceChange};
use crate::engine::Engine;
use crate::path_matches_prefix;
use crate::project_graph::{ProjectGraph, VfsProjectConfig};
use crate::supplied_files::SuppliedFiles;
use crate::types::{ExactResolution, ExactResolutionResult};

thread_local! {
    #[cfg(any(test, feature = "semantic-observe"))]
    static LAST_READ_FILE_TRACE_DETAIL: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

#[cfg(any(test, feature = "semantic-observe"))]
fn set_last_read_file_trace_detail<M: verter_audit::observe::ObserveExec>(
    canonical_id: &str,
    detail: impl Into<String>,
) {
    if !M::CAPTURED && !cfg!(test) {
        return;
    }
    LAST_READ_FILE_TRACE_DETAIL.with(|last| {
        *last.borrow_mut() = Some((canonical_id.to_string(), detail.into()));
    });
}

#[cfg(any(test, feature = "semantic-observe"))]
fn take_last_read_file_trace_detail(canonical_id: &str) -> Option<String> {
    LAST_READ_FILE_TRACE_DETAIL.with(|last| {
        let mut last = last.borrow_mut();
        match last.as_ref() {
            Some((seen_canonical, _)) if seen_canonical == canonical_id => {
                last.take().map(|(_, detail)| detail)
            }
            _ => None,
        }
    })
}

fn mark_parent_dir_dirty(engine: &Engine, canonical_id: &str) {
    if let Some((parent, _)) = canonical_id.rsplit_once('/') {
        engine.dir_index.write().mark_dirty(parent);
    }
}

/// One latest injected-snapshot transition. A removed member has no snapshot
/// content even if the same canonical still has an open overlay or disk file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotMemberChange {
    pub canonical: String,
    pub present: bool,
}

/// Atomic batch for a workspace-local snapshot cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotChanges {
    pub revision: u64,
    pub members: Vec<SnapshotMemberChange>,
}

/// In-memory file content cache used by MemoryWorkspace and as the
/// snapshot layer in FilesystemWorkspace.
///
/// Files are stored as `Arc<str>` for cheap cloning.
#[derive(Debug, Default)]
pub struct MemorySnapshot {
    entries: FxHashMap<String, Arc<str>>,
    revision: u64,
    // One latest transition per canonical, including removal tombstones.
    // Repeated edits replace their old entry rather than growing a log.
    changed_at: FxHashMap<String, u64>,
    changes: BTreeMap<u64, String>,
}

impl MemorySnapshot {
    pub fn new() -> Self {
        Self::default()
    }

    /// Monotonic revision of snapshot contents and membership.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn note_change(&mut self, canonical: &str) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("snapshot revision exhausted");
        if let Some(previous) = self.changed_at.insert(canonical.to_owned(), self.revision) {
            self.changes.remove(&previous);
        }
        self.changes.insert(self.revision, canonical.to_owned());
    }

    /// Latest member transitions after a consumer's cursor, captured together
    /// with the revision. Multiple consumers advance independently.
    pub fn changes_since(&self, since: Option<u64>) -> crate::SnapshotChanges {
        use std::ops::Bound::{Excluded, Unbounded};
        let members = self
            .changes
            .range((Excluded(since.unwrap_or(0)), Unbounded))
            .map(|(_, canonical)| crate::SnapshotMemberChange {
                canonical: canonical.clone(),
                present: self.entries.contains_key(canonical),
            })
            .collect();
        crate::SnapshotChanges {
            revision: self.revision,
            members,
        }
    }

    /// Read file content from the snapshot.
    pub fn read(&self, canonical_id: &str) -> Option<Arc<str>> {
        self.entries.get(canonical_id).cloned()
    }

    /// Inject or update file content. Returns `true` if the content actually changed.
    pub fn inject(&mut self, canonical_id: String, source: Arc<str>) -> bool {
        match self.entries.get(&canonical_id) {
            Some(existing) if Arc::ptr_eq(existing, &source) || **existing == *source => false,
            _ => {
                self.note_change(&canonical_id);
                self.entries.insert(canonical_id, source);
                true
            }
        }
    }

    /// Remove a file from the snapshot. Returns `true` if the file existed.
    pub fn remove(&mut self, canonical_id: &str) -> bool {
        let removed = self.entries.remove(canonical_id).is_some();
        if removed {
            self.note_change(canonical_id);
        }
        removed
    }

    /// Remove all snapshot entries under a directory prefix. Returns the removed IDs.
    pub fn remove_under(&mut self, prefix: &str) -> Vec<String> {
        let removed: Vec<String> = self
            .entries
            .keys()
            .filter(|path| path_matches_prefix(path, prefix))
            .cloned()
            .collect();
        for canonical_id in &removed {
            self.remove(canonical_id);
        }
        removed
    }

    /// Check if a file exists in the snapshot.
    pub fn contains(&self, canonical_id: &str) -> bool {
        self.entries.contains_key(canonical_id)
    }

    /// Number of files in the snapshot.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Approximate bytes retained by snapshot content and canonical IDs.
    pub fn approx_bytes(&self) -> u64 {
        self.entries
            .iter()
            .map(|(canonical_id, source)| canonical_id.len() as u64 + source.len() as u64)
            .sum()
    }

    /// Whether the snapshot is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterate over all canonical IDs in the snapshot.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(|s| s.as_str())
    }
}

/// Options for creating a `MemoryWorkspace`.
#[derive(Debug, Clone, Default)]
pub struct MemoryOptions {
    /// Logical workspace roots (for project graph construction).
    pub roots: Vec<String>,
    /// Initial workspace-default extension list. Merged with
    /// `probe_extensions()` at engine construction; further merged on
    /// `set_default_resolve_extensions`. `None` means engine defaults
    /// (probe_extensions only).
    pub default_resolve_extensions: Option<Vec<String>>,
}

/// Which symbolic links an import is followed through to where the file is
/// stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FollowedLinks {
    /// Every one of them.
    #[default]
    Every,
    /// Those that lead to an installed package, as TypeScript does it.
    Installed,
    /// None of them, as TypeScript does it with `preserveSymlinks`.
    None,
}

impl FollowedLinks {
    fn includes(self, path: &str) -> bool {
        match self {
            Self::Every => true,
            Self::Installed => path.split('/').any(|name| name == "node_modules"),
            Self::None => false,
        }
    }
}

/// Memory-only workspace: it never touches the disk. Its files are the
/// injected ones and, when built with [`MemoryWorkspace::with_supplied_files`],
/// the ones that source answers for.
/// Used by playground, WASM, embedders and tests.
pub struct MemoryWorkspace {
    pub(crate) engine: Engine,
    /// Files answered on demand by the owner of the workspace, below the
    /// overlay and the injected snapshot.
    supplied: Option<Arc<SuppliedFiles>>,
    followed_links: FollowedLinks,
    /// Registered VFS audit sinks (optional capture).
    pub(crate) sinks: crate::audit_sink::VfsAuditSinks,
}

impl std::fmt::Debug for MemoryWorkspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryWorkspace")
            .field("engine", &self.engine)
            .finish_non_exhaustive()
    }
}

impl MemoryWorkspace {
    pub fn new(options: MemoryOptions) -> Self {
        Self::new_with_input_resolution_budgets(
            options,
            verter_session_query::resolution::InputResolutionBudgets::default(),
        )
    }

    /// Construct with a complete tightening-only semantic budget policy,
    /// sealing under the production fact policy.
    pub fn new_with_input_resolution_budgets(
        options: MemoryOptions,
        budgets: verter_session_query::resolution::InputResolutionBudgets,
    ) -> Self {
        Self::new_with_fact_policy(
            options,
            budgets,
            verter_session_query::facts::policy::FactPolicy::production(),
        )
    }

    /// Construct with a budget policy and the fact policy the workspace,
    /// and every host bound to it, seals its evidence under.
    pub fn new_with_fact_policy(
        options: MemoryOptions,
        budgets: verter_session_query::resolution::InputResolutionBudgets,
        fact_policy: verter_session_query::facts::policy::FactPolicy,
    ) -> Self {
        let engine = Engine::new_with_input_resolution_budgets(budgets, fact_policy);
        if let Some(ref exts) = options.default_resolve_extensions {
            engine.set_default_resolve_extensions(exts.clone());
        }
        Self {
            engine,
            supplied: None,
            followed_links: FollowedLinks::default(),
            sinks: crate::audit_sink::VfsAuditSinks::default(),
        }
    }

    /// Answer every read that neither the overlay nor an injected file
    /// satisfies from `files`. Such a file is read, probed and resolved like
    /// an injected one, but is not listed by [`WorkspaceRead::walk`] or
    /// [`WorkspaceRead::read_dir`]: the source answers for paths, it does not
    /// enumerate them.
    ///
    /// [`WorkspaceRead::walk`]: crate::traits::WorkspaceRead::walk
    /// [`WorkspaceRead::read_dir`]: crate::traits::WorkspaceRead::read_dir
    #[must_use]
    pub fn with_supplied_files(mut self, files: Arc<SuppliedFiles>) -> Self {
        self.supplied = Some(files);
        self
    }

    /// Name what an import leads to by where it is stored only behind `links`.
    /// [`WorkspaceRead::realpath`] answers for every link all the same.
    ///
    /// [`WorkspaceRead::realpath`]: crate::traits::WorkspaceRead::realpath
    #[must_use]
    pub fn with_followed_links(mut self, links: FollowedLinks) -> Self {
        self.followed_links = links;
        self
    }

    /// The content of a file no overlay covers.
    fn closed_file(&self, canonical_id: &str) -> Option<Arc<str>> {
        let injected = self.engine.snapshot.read().read(canonical_id);
        injected.or_else(|| self.supplied.as_ref()?.read(canonical_id))
    }

    /// Inject a file into the snapshot.
    pub fn inject_file(&self, canonical_id: String, source: Arc<str>) {
        self.engine.mutate_content_for(
            &canonical_id,
            false,
            Some(verter_session_query::resolution::PathProbe::File),
            crate::engine::BaseRealpathTransition::Known(Some(canonical_id.clone())),
            || {
                self.engine.invalidate_package_manifest(&canonical_id);
                self.engine
                    .snapshot
                    .write()
                    .inject(canonical_id.clone(), source);
                ((), true)
            },
        );
    }

    /// Remove a file from the snapshot.
    pub fn remove_file(&self, canonical_id: &str) {
        self.engine.mutate_content_for(
            canonical_id,
            true,
            Some(verter_session_query::resolution::PathProbe::Absent),
            crate::engine::BaseRealpathTransition::Known(None),
            || {
                self.engine.invalidate_package_manifest(canonical_id);
                self.engine.snapshot.write().remove(canonical_id);
                ((), true)
            },
        );
    }

    /// Apply a batch of workspace changes.
    pub fn apply_changes(&self, changes: Vec<WorkspaceChange>) -> ChangeResult {
        self.engine.apply_changes(changes)
    }

    /// Set exact resolutions for a file.
    pub fn set_exact_resolutions(
        &self,
        canonical_id: &str,
        resolutions: Vec<ExactResolution>,
    ) -> ExactResolutionResult {
        self.engine.set_exact_resolutions(canonical_id, resolutions)
    }

    /// Set the project graph and rebuild the resolver.
    pub fn set_project_graph(&self, graph: ProjectGraph) {
        self.engine.set_configured_resolver_projects(None);
        *self.engine.project_graph.write() = graph;
        self.engine.rebuild_and_publish();
    }

    /// Load the current published state (lock-free).
    ///
    /// Always returns `Some` after construction — `Engine::new()`
    /// publishes an empty bootstrap snapshot eagerly. Mirrors
    /// `FilesystemWorkspace::load_published` so per-workspace consumers
    /// (tests, env-hash readers) need not branch on workspace flavour.
    pub fn load_published(&self) -> Option<std::sync::Arc<crate::published_state::PublishedRoot>> {
        self.engine.load_published()
    }

    /// Add an explicit project to the graph and rebuild the resolver.
    pub fn add_explicit_project(&self, config: VfsProjectConfig) {
        self.engine.set_configured_resolver_projects(None);
        let mut graph = self.engine.project_graph.write();
        let mut projects: Vec<VfsProjectConfig> = graph.iter().cloned().collect();
        projects.push(config);
        *graph = ProjectGraph::from_configs(projects);
        drop(graph);
        self.engine.rebuild_and_publish();
    }
}

// ── WorkspaceRead / WorkspaceAccess implementations ──
// read-only methods live on the
// `WorkspaceRead` impl; mutators stay on `WorkspaceAccess`.

impl MemoryWorkspace {
    fn read_file_in<M: verter_audit::observe::ObserveExec>(
        &self,
        canonical_id: &str,
        capture: Option<&crate::audit_sink::VfsReadCapture>,
    ) -> Option<Arc<str>> {
        // Optional capture: the per-file read clock and the audit-sink
        // fan-out. Without `semantic-observe` the probe does nothing.
        let probe = crate::audit_sink::VfsReadProbe::<M>::start(capture);

        // 1. Check overlay
        if let Some(content) = self.engine.overlay.read().get(canonical_id) {
            set_last_read_file_trace_detail::<M>(canonical_id, "layer=overlay cache=hit");
            probe.emit(
                &self.sinks,
                canonical_id,
                VfsAuditLayer::Overlay,
                true,
                content.len() as u64,
            );
            return Some(content);
        }
        // 2. Check the injected and supplied files (no disk fallback)
        let content = self.closed_file(canonical_id);
        match content.as_ref() {
            Some(content) => {
                set_last_read_file_trace_detail::<M>(canonical_id, "layer=snapshot cache=hit");
                probe.emit(
                    &self.sinks,
                    canonical_id,
                    VfsAuditLayer::Snapshot,
                    true,
                    content.len() as u64,
                );
            }
            None => {
                set_last_read_file_trace_detail::<M>(canonical_id, "layer=missing cache=miss");
                probe.emit(&self.sinks, canonical_id, VfsAuditLayer::Missing, false, 0);
            }
        }
        content
    }
}

impl crate::traits::WorkspaceRead for MemoryWorkspace {
    fn read_file(&self, canonical_id: &str) -> Option<Arc<str>> {
        self.read_file_in::<verter_audit::observe::Uncaptured>(canonical_id, None)
    }

    #[cfg(feature = "semantic-observe")]
    fn read_file_captured(
        &self,
        canonical_id: &str,
        capture: &crate::audit_sink::VfsReadCapture,
    ) -> Option<Arc<str>> {
        self.read_file_in::<verter_audit::observe::Captured>(canonical_id, Some(capture))
    }

    fn take_last_read_file_trace_detail(&self, canonical_id: &str) -> Option<String> {
        take_last_read_file_trace_detail(canonical_id)
    }

    fn file_exists(&self, canonical_id: &str) -> bool {
        self.engine.overlay.read().has_overlay(canonical_id)
            || self.engine.snapshot.read().contains(canonical_id)
            || self
                .supplied
                .as_ref()
                .is_some_and(|files| files.read(canonical_id).is_some())
    }

    fn probe_path(&self, canonical_id: &str) -> verter_session_query::resolution::PathProbe {
        if self.file_exists(canonical_id) {
            verter_session_query::resolution::PathProbe::File
        } else {
            verter_session_query::resolution::PathProbe::Absent
        }
    }

    fn resolution_event_bridge_complete(&self) -> bool {
        true
    }

    fn resolution_population(&self) -> verter_session_query::resolution::ResolutionPopulation {
        self.engine.default_resolution_population()
    }

    fn capture_resolution_world(
        &self,
    ) -> Option<Arc<crate::resolution_currency::CapturedResolutionWorld>> {
        self.engine
            .capture_published_resolution_world(self.engine.default_resolution_population())
    }

    fn realpath(&self, canonical_id: &str) -> Option<String> {
        if self.engine.overlay.read().has_overlay(canonical_id)
            || self.engine.snapshot.read().contains(canonical_id)
        {
            return Some(canonical_id.to_string());
        }
        self.supplied.as_ref()?.real_path(canonical_id)
    }

    fn read_package_manifest(&self, canonical_id: &str) -> Option<crate::types::PackageManifest> {
        self.engine.read_package_manifest(self, canonical_id)
    }

    fn preflight_resolution_inputs_bounded(
        &self,
        keys: &[verter_session_query::resolution::InputKey],
        basis: verter_session_query::resolution::ResolutionBasis,
    ) -> Result<
        crate::resolver::ResolutionInputReservationBatch,
        verter_session_query::resolution::AttemptFailure,
    > {
        crate::resolver::preflight_supported_resolution_inputs(
            keys,
            basis,
            |path| {
                Ok((
                    crate::traits::WorkspaceRead::probe_path(self, path),
                    Vec::new(),
                ))
            },
            |path| {
                let stored = if self.followed_links.includes(path) {
                    crate::traits::WorkspaceRead::realpath(self, path)
                } else {
                    crate::traits::WorkspaceRead::file_exists(self, path).then(|| path.to_owned())
                };
                Ok((stored, Vec::new()))
            },
            |manifest_path, _key| {
                let open = self.engine.overlay.read().get(manifest_path);
                let source = open.or_else(|| self.closed_file(manifest_path));
                Ok((
                    source.is_some(),
                    source.as_ref().map_or(0, |source| source.len() as u64),
                    Vec::new(),
                ))
            },
        )
    }

    fn load_preflighted_resolution_inputs(
        &self,
        reservation: &crate::resolver::ResolutionInputReservationBatch,
    ) -> Result<
        crate::resolver::LoadedResolutionInputBatch,
        verter_session_query::resolution::AttemptFailure,
    > {
        crate::resolver::load_supported_resolution_inputs(
            reservation,
            |manifest_path, expected_present, reserved_raw_bytes, key| {
                let source = crate::traits::WorkspaceRead::read_file(self, manifest_path);
                if source.is_some() != expected_present {
                    return Err(
                        verter_session_query::resolution::AttemptFailure::InputLoadIntegrity {
                            unresolved: vec![key.clone()],
                            reason: verter_session_query::resolution::InputLoadIntegrityReason::IncompleteBoundedCapture,
                        },
                    );
                }
                if source
                    .as_ref()
                    .is_some_and(|source| source.len() as u64 > reserved_raw_bytes)
                {
                    return Err(
                        verter_session_query::resolution::AttemptFailure::InputLoadIntegrity {
                            unresolved: vec![key.clone()],
                            reason: verter_session_query::resolution::InputLoadIntegrityReason::ActualOverReservation,
                        },
                    );
                }
                Ok(source.map(|source| crate::package_index::parse_package_json(&source)))
            },
        )
    }

    fn commit_loaded_resolution_inputs(&self, entries: &[crate::resolver::LoadedResolutionInput]) {
        let mut cache = self.engine.package_index.write();
        for entry in entries {
            let crate::resolver::LoadedResolutionInput::PackageManifest {
                value,
                manifest_path,
                ..
            } = entry
            else {
                continue;
            };
            match value.as_ref().and_then(|manifest| manifest.raw.as_deref()) {
                Some(raw) => {
                    let _ = cache.get_or_parse(manifest_path, raw);
                }
                None => cache.insert_not_found(manifest_path),
            }
        }
    }

    fn begin_project_resolution(
        self: Arc<Self>,
        request: crate::resolution_handoff::ProjectResolutionRequest,
        waiter: verter_execution::tasks::ExecutionTask,
        stop: verter_execution::cancellation::CancellationToken,
    ) -> crate::resolution_handoff::WorkspaceResolution {
        crate::resolution_handoff::WorkspaceResolution::new(
            self.engine.authority.registry(),
            waiter,
            stop,
            move |task, progress| {
                Box::pin(async move {
                    self.engine
                        .resolve_project_continuation(
                            self.as_ref(),
                            &request.project,
                            &request.specifier,
                            request.context,
                            task,
                            progress,
                        )
                        .await
                })
            },
        )
    }

    fn begin_resolution(
        self: Arc<Self>,
        request: crate::resolution_handoff::ResolutionRequest,
        waiter: verter_execution::tasks::ExecutionTask,
        stop: verter_execution::cancellation::CancellationToken,
    ) -> crate::resolution_handoff::WorkspaceResolution {
        crate::resolution_handoff::WorkspaceResolution::new(
            self.engine.authority.registry(),
            waiter,
            stop,
            move |task, progress| {
                Box::pin(async move {
                    let mut ledger = crate::resolver::InputResolutionLedger::new(
                        self.engine.input_resolution_budgets,
                    );
                    let operation = match request.published.as_ref() {
                        Some(published) => crate::engine::ResolutionOperation::pinned(
                            published,
                            &mut ledger,
                            &|| true,
                        ),
                        None => crate::engine::ResolutionOperation::unpinned(&mut ledger, &|| true),
                    }
                    .over(request.overlay.as_ref())
                    .in_project(request.project.as_ref());
                    self.engine
                    .resolve_import_continuation(self.as_ref(),
crate::resolution_currency::ResolutionEvidenceSource::ReaderAuthoritative,
crate::resolution_handoff::ImportRequest::new(&request.importer, &request.specifier, request.context),
operation,
task,
progress)
                    .await
                })
            },
        )
    }

    fn resolve_import(
        &self,
        importer_id: &str,
        specifier: &str,
        ctx: verter_session_query::resolution::ResolutionContext,
    ) -> Option<verter_session_query::resolution::ResolveResult> {
        self.engine.resolve_import_with_evidence(
            self,
            crate::resolution_currency::ResolutionEvidenceSource::ReaderAuthoritative,
            importer_id,
            specifier,
            ctx,
        )
    }

    fn resolve_import_outcome(
        &self,
        importer_id: &str,
        specifier: &str,
        ctx: verter_session_query::resolution::ResolutionContext,
    ) -> crate::resolution_currency::ResolutionOutcome {
        // An in-memory workspace's overlay and snapshot ARE its resolution
        // truth — there is no event-invalidated copy behind them — so reading
        // through this reader IS a live read.
        self.engine.resolve_import_outcome_with_evidence(
            self,
            crate::resolution_currency::ResolutionEvidenceSource::ReaderAuthoritative,
            importer_id,
            specifier,
            ctx,
        )
    }

    fn resolve_import_outcome_with_overlay(
        &self,
        overlay: &crate::resolution_currency::ResolutionOverlaySnapshot,
        importer_id: &str,
        specifier: &str,
        ctx: verter_session_query::resolution::ResolutionContext,
    ) -> crate::resolution_currency::ResolutionOutcome {
        let mut input_ledger =
            crate::resolver::InputResolutionLedger::new(self.engine.input_resolution_budgets);
        self.engine
            .resolve_import_outcome_for_published_in_operation(
                self,
                crate::resolution_currency::ResolutionEvidenceSource::ReaderAuthoritative,
                importer_id,
                specifier,
                ctx,
                crate::engine::ResolutionOperation::unpinned(&mut input_ledger, &|| true)
                    .over(Some(overlay)),
            )
    }

    fn resolve_import_at_published(
        &self,
        published: &Arc<crate::published_state::PublishedRoot>,
        importer_id: &str,
        specifier: &str,
        ctx: verter_session_query::resolution::ResolutionContext,
    ) -> crate::resolution_currency::ResolutionOutcome {
        self.engine.resolve_import_outcome_for_published(
            self,
            crate::resolution_currency::ResolutionEvidenceSource::ReaderAuthoritative,
            published,
            importer_id,
            specifier,
            ctx,
        )
    }

    fn resolve_import_for_project(
        &self,
        owner: &verter_session_query::resolution::ProjectOwnership,
        specifier: &str,
        ctx: verter_session_query::resolution::ResolutionContext,
    ) -> Option<verter_session_query::resolution::ResolveResult> {
        self.engine
            .resolve_import_for_project(self, owner, specifier, ctx)
    }

    fn resolve_import_for_project_outcome(
        &self,
        owner: &verter_session_query::resolution::ProjectOwnership,
        specifier: &str,
        ctx: verter_session_query::resolution::ResolutionContext,
    ) -> crate::resolution_currency::ResolutionOutcome {
        self.engine
            .resolve_import_for_project_outcome(self, owner, specifier, ctx)
    }

    fn resolve_import_from_project_outcome(
        &self,
        owner: &verter_session_query::resolution::ProjectOwnership,
        overlay: Option<&crate::resolution_currency::ResolutionOverlaySnapshot>,
        importer_id: &str,
        specifier: &str,
        ctx: verter_session_query::resolution::ResolutionContext,
    ) -> crate::resolution_currency::ResolutionOutcome {
        let mut ledger =
            crate::resolver::InputResolutionLedger::new(self.engine.input_resolution_budgets);
        self.engine
            .resolve_import_outcome_for_published_in_operation(
                self,
                crate::resolution_currency::ResolutionEvidenceSource::ReaderAuthoritative,
                importer_id,
                specifier,
                ctx,
                crate::engine::ResolutionOperation::unpinned(&mut ledger, &|| true)
                    .over(overlay)
                    .in_project(Some(owner)),
            )
    }

    fn is_workspace_owned(&self, canonical_id: &str) -> bool {
        let resolved = self.realpath(canonical_id);
        let target = resolved.as_deref().unwrap_or(canonical_id);
        self.engine.is_workspace_owned(target)
    }

    fn is_package_backed(&self, canonical_id: &str) -> bool {
        let resolved = self.realpath(canonical_id);
        let target = resolved.as_deref().unwrap_or(canonical_id);
        self.engine.is_package_backed(target)
    }

    fn content_generation(&self) -> u64 {
        self.engine.current_content_generation()
    }

    fn strict_self_root_generation(&self) -> Option<u64> {
        Some(self.engine.current_strict_self_root_generation())
    }

    fn strict_self_root_authority_id(&self) -> Option<u64> {
        Some(self.engine.strict_self_root_authority_id())
    }

    fn strict_self_root_transition_active(&self) -> bool {
        self.engine.strict_self_root_transition_active()
    }

    fn resolution_fact_generation(&self) -> u64 {
        self.engine.current_resolution_fact_generation()
    }

    fn last_content_transition_generation(&self, canonical_id: &str) -> u64 {
        self.engine.last_content_transition_generation(canonical_id)
    }

    fn freshness_readers(&self) -> Option<crate::FreshnessReaders> {
        Some(self.engine.freshness_readers())
    }

    fn record_content_transition(&self, canonical_id: &str) {
        self.engine.record_content_transition(canonical_id);
    }

    #[cfg(any(test, feature = "test-support", feature = "semantic-observe"))]
    fn vfs_provenance_snapshot(&self) -> crate::types::VfsProvenanceSnapshot {
        self.engine.vfs_provenance.snapshot()
    }

    fn resource_snapshot(&self) -> crate::traits::WorkspaceResourceSnapshot {
        self.engine.resource_snapshot()
    }

    fn reverse_deps_for(&self, canonical_id: &str) -> Vec<String> {
        self.engine.reverse_deps_for(canonical_id)
    }

    fn forward_deps_for(&self, canonical_id: &str) -> Vec<String> {
        self.engine.forward_deps_for(canonical_id)
    }

    fn known_canonicals(&self) -> Vec<String> {
        self.engine.known_canonicals()
    }

    fn snapshot_revision(&self) -> Option<u64> {
        Some(self.engine.snapshot_revision())
    }

    fn snapshot_changes_since(&self, since: Option<u64>) -> Option<crate::SnapshotChanges> {
        Some(self.engine.snapshot_changes_since(since))
    }

    fn snapshot_canonicals(&self) -> Vec<String> {
        self.engine.snapshot_canonicals()
    }

    fn overlay_canonicals(&self) -> Vec<String> {
        self.engine.overlay_canonicals()
    }

    fn dependency_snapshot(
        &self,
        canonical_id: &str,
    ) -> Option<crate::exact_resolution::DependencySnapshotView> {
        self.engine.dependency_snapshot(canonical_id)
    }

    fn read_dir(&self, dir: &str) -> Result<Vec<crate::error::DirEntry>, crate::error::VfsError> {
        let snapshot = self.engine.snapshot.read();
        let dir_prefix = if dir.ends_with('/') {
            dir.to_string()
        } else {
            format!("{dir}/")
        };

        let mut entries = std::collections::BTreeSet::new();
        for id in snapshot.ids() {
            if let Some(rest) = id.strip_prefix(&dir_prefix) {
                // Direct child: no more slashes, or first segment is a directory
                if let Some(slash_pos) = rest.find('/') {
                    let child_dir = format!("{}{}", dir_prefix, &rest[..slash_pos]);
                    entries.insert(crate::error::DirEntry {
                        path: child_dir,
                        is_dir: true,
                    });
                } else {
                    entries.insert(crate::error::DirEntry {
                        path: id.to_string(),
                        is_dir: false,
                    });
                }
            }
        }

        if entries.is_empty() {
            Err(crate::error::VfsError::NotFound(dir.to_string()))
        } else {
            Ok(entries.into_iter().collect())
        }
    }

    fn walk(
        &self,
        root: &str,
        filter_dir: &dyn Fn(&str) -> bool,
        filter_file: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<String>, crate::error::VfsError> {
        let snapshot = self.engine.snapshot.read();
        let root_prefix = if root.ends_with('/') {
            root.to_string()
        } else {
            format!("{root}/")
        };

        let mut result = Vec::new();
        for id in snapshot.ids() {
            if !id.starts_with(&root_prefix) {
                continue;
            }
            // Check all parent directories pass the filter
            let rest = &id[root_prefix.len()..];
            let mut skip = false;
            let mut dir_path = root.to_string();
            for segment in rest.split('/') {
                if rest.ends_with(segment) && !rest.contains('/') {
                    // This is the filename, not a directory
                    break;
                }
                dir_path = format!("{dir_path}/{segment}");
                if !filter_dir(&dir_path) {
                    skip = true;
                    break;
                }
            }
            if skip {
                continue;
            }
            if filter_file(id) {
                result.push(id.to_string());
            }
        }
        Ok(result)
    }

    fn is_dir(&self, path: &str) -> bool {
        let prefix = if path.ends_with('/') {
            path.to_string()
        } else {
            format!("{path}/")
        };
        let guard = self.engine.snapshot.read();
        let ids: Vec<&str> = guard.ids().collect();
        ids.iter().any(|id| id.starts_with(&prefix))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn read_ambient_lib(
        &self,
        stable_key: verter_session_query::resolution::ProjectStableKey,
        canonical_id: &str,
    ) -> Option<Arc<str>> {
        self.engine.read_ambient_lib(self, stable_key, canonical_id)
    }

    fn project_stable_key(
        &self,
        project_id: verter_session_query::resolution::ProjectId,
    ) -> Option<verter_session_query::resolution::ProjectStableKey> {
        self.engine.project_stable_key(project_id)
    }

    fn lookup_ambient_symbol(
        &self,
        consumer_project: verter_session_query::resolution::ProjectStableKey,
        symbol: &str,
    ) -> Option<verter_session_query::resolution::AmbientSymbolHit> {
        self.engine.lookup_ambient_symbol(consumer_project, symbol)
    }

    fn ambient_libs_view(&self) -> Arc<crate::ambient_lib::AmbientLibsByProject> {
        self.engine.ambient_libs_view()
    }

    fn published_root(&self) -> Option<Arc<crate::published_state::PublishedRoot>> {
        self.engine.load_published()
    }
}

impl crate::traits::WorkspaceAccess for MemoryWorkspace {
    fn fact_policy(&self) -> verter_session_query::facts::policy::FactPolicy {
        self.engine.fact_policy
    }

    #[cfg(any(test, feature = "test-support"))]
    fn install_resolution_retention(
        &self,
        account: Arc<
            dyn verter_session_query::retention::resolution_charge::ResolutionRetentionAccount,
        >,
    ) {
        self.engine.install_resolution_retention(account);
    }

    fn begin_strict_self_root_transition(&self) {
        self.engine.begin_strict_self_root_transition();
    }

    fn end_strict_self_root_transition(&self) {
        self.engine.end_strict_self_root_transition();
    }

    fn publish_owner_resolution_set(
        &self,
        owner_canonical: &str,
    ) -> Option<verter_session_query::facts::fact_cache::FactVersionRef> {
        self.engine.publish_owner_resolution_set(
            owner_canonical,
            crate::traits::WorkspaceRead::resolution_population(self),
        )
    }

    fn source_env_generation(&self) -> Option<u64> {
        Some(self.engine.current_source_env_generation())
    }

    fn reset_vfs_provenance(&self) {
        self.engine.vfs_provenance.reset();
    }

    fn record_parsed_edges(&self, canonical_id: &str, edges: &[crate::types::ParsedEdge]) {
        self.engine.record_parsed_edges(self, canonical_id, edges);
    }

    fn record_parsed_edges_many(&self, records: &[(String, Vec<crate::types::ParsedEdge>)]) {
        if !self.engine.record_parsed_edges_many(self, records) {
            for (canonical_id, edges) in records {
                self.engine.record_parsed_edges(self, canonical_id, edges);
            }
        }
    }

    fn set_exact_resolutions(
        &self,
        canonical_id: &str,
        resolutions: Vec<crate::types::ExactResolution>,
    ) -> crate::types::ExactResolutionResult {
        self.engine.set_exact_resolutions(canonical_id, resolutions)
    }

    fn record_parsed_edges_with_exact_resolutions(
        &self,
        canonical_id: &str,
        edges: &[crate::types::ParsedEdge],
        resolutions: Vec<crate::types::ExactResolution>,
    ) -> crate::types::ExactResolutionResult {
        self.engine.record_parsed_edges_with_exact_resolutions(
            self,
            canonical_id,
            edges,
            resolutions,
        )
    }

    fn replace_semantic_transitive(
        &self,
        canonical_id: &str,
        deps: std::collections::BTreeSet<String>,
    ) {
        self.engine.replace_semantic_transitive(canonical_id, deps);
    }

    fn bind_execution_registry(&self, registry: verter_execution::tasks::TaskRegistry) {
        self.engine.authority.bind(registry);
    }

    fn set_default_resolve_extensions(&self, host_extensions: Vec<String>) {
        self.engine.set_default_resolve_extensions(host_extensions);
    }

    fn notify_upsert(&self, canonical_id: &str, source: Arc<str>) {
        // R22 contract: byte-identical re-upsert is a TRUE no-op. The
        // overlay `set` returns whether content actually changed; only
        // when it did do we invalidate the package manifest and bump
        // the content generation. Bumping when nothing changed would
        // needlessly clear the lazy-resolution cache and force
        // downstream observers to re-validate.
        self.engine.mutate_overlay_upsert(canonical_id, || {
            let changed = self
                .engine
                .overlay
                .write()
                .set(canonical_id.to_string(), source);
            if changed {
                self.engine.invalidate_package_manifest(canonical_id);
            }
            ((), changed)
        });
    }

    fn notify_upsert_many(&self, records: &[(String, Arc<str>)]) {
        self.engine.mutate_overlay_upsert_many(records);
    }

    fn notify_close(&self, canonical_id: &str) {
        self.engine.mutate_overlay_close(canonical_id, || {
            self.engine.invalidate_package_manifest(canonical_id);
            let changed = self.engine.overlay.write().clear(canonical_id);
            ((), changed)
        });
    }

    fn notify_delete(&self, canonical_id: &str) {
        self.engine.mutate_overlay_close(canonical_id, || {
            let changed = self.engine.overlay.write().clear(canonical_id);
            ((), changed)
        });
        self.engine.mutate_content_for(
            canonical_id,
            true,
            Some(verter_session_query::resolution::PathProbe::Absent),
            crate::engine::BaseRealpathTransition::Known(None),
            || {
                self.engine.invalidate_package_manifest(canonical_id);
                self.engine.snapshot.write().remove(canonical_id);
                ((), true)
            },
        );
    }

    fn configure_resolver(
        &self,
        projects: Vec<verter_session_query::resolution::IdeProjectConfig>,
    ) {
        self.engine
            .set_configured_resolver_projects(Some(projects.clone()));
        let vfs_configs: Vec<crate::project_graph::VfsProjectConfig> = projects
            .into_iter()
            .map(|p| crate::project_graph::VfsProjectConfig {
                root: p.root.clone(),
                rank: crate::project_graph::ProjectRank::Explicit,
                tsconfig_path: p.tsconfig_path.clone(),
                root_files: vec![],
                extensions: vec![".vue".to_string(), ".ts".to_string(), ".tsx".to_string()],
                workspace_root: p.workspace_root.clone(),
                workspace_aliases: p.workspace_aliases.clone(),
                compiler_options: p.compiler_options.clone(),
                references: p.references.clone(),
                membership: p.membership.clone(),
            })
            .collect();
        let graph = crate::project_graph::ProjectGraph::from_configs(vfs_configs);
        *self.engine.project_graph.write() = graph;
        self.engine.rebuild_and_publish();
    }

    // ── Directory mutations (in-memory) ──

    fn write_file(&self, path: &str, content: &str) -> Result<(), crate::error::VfsError> {
        self.engine.mutate_content_for(
            path,
            true,
            Some(verter_session_query::resolution::PathProbe::File),
            crate::engine::BaseRealpathTransition::Known(Some(path.to_string())),
            || {
                self.engine.invalidate_package_manifest(path);
                mark_parent_dir_dirty(&self.engine, path);
                self.engine
                    .snapshot
                    .write()
                    .inject(path.to_string(), Arc::from(content));
                (Ok(()), true)
            },
        )
    }

    fn create_dir_all(&self, _path: &str) -> Result<(), crate::error::VfsError> {
        // Directories are implicit in MemoryWorkspace
        Ok(())
    }

    fn delete_file(&self, path: &str) -> Result<(), crate::error::VfsError> {
        self.engine.mutate_content_for(
            path,
            true,
            Some(verter_session_query::resolution::PathProbe::Absent),
            crate::engine::BaseRealpathTransition::Known(None),
            || {
                self.engine.invalidate_package_manifest(path);
                mark_parent_dir_dirty(&self.engine, path);
                self.engine.snapshot.write().remove(path);
                (Ok(()), true)
            },
        )
    }

    fn delete_dir_all(&self, path: &str) -> Result<(), crate::error::VfsError> {
        // Boundary-correct, trailing-slash-normalized subtree match
        // (also covers the exact entry): `delete_dir_all("/a/")` and
        // `delete_dir_all("/a")` remove the same id set, and a
        // byte-prefix sibling (`/ab.ts` under `/a`) never matches.
        self.engine.mutate_content_files_under(path, || {
            let mut snapshot = self.engine.snapshot.write();
            let ids_to_remove: Vec<String> = snapshot
                .ids()
                .filter(|id| path_matches_prefix(id, path))
                .map(|id| id.to_string())
                .collect();
            for id in &ids_to_remove {
                self.engine.invalidate_package_manifest(id);
                snapshot.remove(id);
            }
            drop(snapshot);
            self.engine.dir_index.write().mark_dirty_under(path);
            mark_parent_dir_dirty(&self.engine, path);
            (Ok(()), ids_to_remove, true)
        })
    }

    fn copy_file(&self, src: &str, dst: &str) -> Result<(), crate::error::VfsError> {
        let content = self
            .engine
            .snapshot
            .read()
            .read(src)
            .ok_or_else(|| crate::error::VfsError::NotFound(src.to_string()))?;
        self.engine.mutate_content_for(
            dst,
            true,
            Some(verter_session_query::resolution::PathProbe::File),
            crate::engine::BaseRealpathTransition::Known(Some(dst.to_string())),
            || {
                self.engine.invalidate_package_manifest(dst);
                mark_parent_dir_dirty(&self.engine, dst);
                self.engine
                    .snapshot
                    .write()
                    .inject(dst.to_string(), content);
                (Ok(()), true)
            },
        )
    }

    #[cfg(feature = "semantic-observe")]
    fn register_audit_sink(
        &self,
        sink: Arc<dyn crate::audit_sink::VfsAuditSink>,
    ) -> Result<crate::audit_sink::SinkHandle, crate::audit_sink::AuditSinkError> {
        Ok(self.sinks.register(sink))
    }

    #[cfg(feature = "semantic-observe")]
    fn deregister_audit_sink(
        &self,
        handle: crate::audit_sink::SinkHandle,
    ) -> Result<(), crate::audit_sink::AuditSinkError> {
        self.sinks.deregister(handle)
    }

    // ── Ambient lib registry ──

    #[cfg(not(target_arch = "wasm32"))]
    fn register_ambient_lib(
        &self,
        spec: crate::ambient_lib::AmbientLibSpec,
    ) -> Result<(), crate::ambient_lib::AmbientLibError> {
        self.engine.register_ambient_lib(self, spec)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn unregister_ambient_lib(
        &self,
        stable_key: verter_session_query::resolution::ProjectStableKey,
        canonical_id: &str,
    ) -> Result<(), crate::ambient_lib::AmbientLibError> {
        self.engine.unregister_ambient_lib(stable_key, canonical_id)
    }

    fn record_ambient_dependency(&self, consumer: &str, virtual_id: &str) {
        // Route ambient deps through the dedicated
        // `ambient_resolved` class so they survive `record_parsed_edges`
        // re-records. Previously this routed to `lazy_resolved` which is
        // cleared on every parse re-record.
        self.engine.add_ambient_resolved_dep(consumer, virtual_id);
    }

    // ── Project-scoped env-hash API ──

    fn env_hash_array_for_project(
        &self,
        project_id: verter_session_query::resolution::ProjectId,
    ) -> Option<crate::published_state::ProjectEnvHashArray> {
        let root = self.engine.load_published()?;
        root.env_hashes_by_project.get(&project_id).copied()
    }

    fn project_identity_hash_for_project(
        &self,
        project_id: verter_session_query::resolution::ProjectId,
    ) -> Option<verter_scheduler::invalidation::Hash16> {
        let root = self.engine.load_published()?;
        root.project_identity_hashes.get(&project_id).copied()
    }

    fn semantic_compiler_options_for_project(
        &self,
        project_id: verter_session_query::resolution::ProjectId,
    ) -> Option<verter_session_query::resolution::SemanticCompilerOptions> {
        let root = self.engine.load_published()?;
        root.snapshot.semantic_compiler_options(project_id)
    }

    fn workspace_default_env_hash_array(&self) -> crate::published_state::ProjectEnvHashArray {
        crate::engine::workspace_default_env_hash_array_for_engine(&self.engine)
    }

    fn workspace_default_project_identity_hash(&self) -> verter_scheduler::invalidation::Hash16 {
        crate::engine::workspace_default_project_identity_hash_for_engine(&self.engine)
    }
}

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;

#[cfg(not(any(test, feature = "semantic-observe")))]
fn set_last_read_file_trace_detail<M: verter_audit::observe::ObserveExec>(
    _canonical_id: &str,
    _detail: impl Into<String>,
) {
}

#[cfg(not(any(test, feature = "semantic-observe")))]
fn take_last_read_file_trace_detail(_canonical_id: &str) -> Option<String> {
    None
}
