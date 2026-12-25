//! `impl VerterHost` — read-side scheduler views.
//!
//! Contains:
//! - lock-free reads from the scheduler's `ArcSwap`-backed source,
//!   analysis, and artifact snapshots
//! - request-pinned projections of raw file state and style analyses
//!
//! These methods do not mutate the scheduler or compile cache; they are
//! the read surface consumers use to assemble compile inputs.

use std::sync::Arc;

use crate::host_executor;
use crate::types::{DiagnosticsSnapshot, EffectiveFileState};
use crate::VerterHost;

/// The content identity of one committed source record: its whole hash.
///
/// A distinct type, not the bare `Hash16` representation shared with
/// declaration and fact hashes, so a value of another hash space cannot be
/// recorded as, or compared against, a source's committed content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommittedSourceContent(verter_session_query::analysis::types::Hash16);

impl CommittedSourceContent {
    /// Content evidence from the exact source root used to validate assembly,
    /// without sampling a later live source record.
    pub fn at_source_root(
        root: &verter_scheduler::source_root::SchedulerSourceRoot,
        canonical_id: &str,
    ) -> Option<Self> {
        root.lookup(canonical_id).whole_hash().map(Self)
    }
}

impl VerterHost {
    /// Validate retained native producer facts against one current store view,
    /// refusing an authority replacement during validation.
    pub fn native_facts_are_current(
        &self,
        facts: &[verter_session_query::facts::fact_cache::FactVersionRef],
    ) -> bool {
        use verter_session_query::facts::store_view::StoreView as _;
        if facts.is_empty() {
            return true;
        }
        let Some(view) = self.resolver_store_view_read().current() else {
            return false;
        };
        let before = view.view().validation_token();
        view.view().validates_fact_signature(
            verter_session_query::facts::fact_set::FactsRef::Slice(facts),
        ) && !before.externally_superseded_by(&self.current_validation_token())
    }

    /// Get the scheduler instance.
    pub fn scheduler(&self) -> &Arc<verter_scheduler::scheduler::Scheduler> {
        &self.scheduler
    }

    /// Get the scheduler's source snapshot for a file.
    ///
    /// Returns `None` if the file hasn't been upserted or the snapshot is stale.
    /// This is a lock-free `ArcSwap` read — no contention with upsert/compile.
    pub fn scheduler_source(
        &self,
        canonical_id: &str,
    ) -> Option<Arc<verter_scheduler::node::SourceSnapshot>> {
        self.scheduler.try_get_source(canonical_id)
    }

    /// Clone the sole registered envelope owner for a committed carrier source.
    #[doc(hidden)]
    pub fn registered_file_structure(
        &self,
        canonical_id: &str,
    ) -> Option<crate::carrier_publication_store::RegisteredFileStructure> {
        let canonical_id = self.resolve_alias_or_canonical(canonical_id);
        self.scheduler
            .try_get_source(&canonical_id)?
            .downcast_data::<host_executor::HostSourceData>()?
            .structure
            .clone()
    }

    /// The syntax errors of a committed carrier's script blocks, in carrier
    /// offsets. The carrier parser reads the blocks' tags, not their code, so
    /// these are not among the diagnostics of an upsert.
    #[must_use]
    pub fn script_syntax_errors(
        &self,
        canonical_id: &str,
    ) -> Vec<verter_compiler::RecoveredSyntaxDiagnostic> {
        let canonical_id = self.resolve_alias_or_canonical(canonical_id);
        let Some(snapshot) = self.scheduler.try_get_source(&canonical_id) else {
            return Vec::new();
        };
        snapshot
            .downcast_data::<host_executor::HostSourceData>()
            .and_then(|data| data.framework_parse.as_deref())
            .map(|parse| verter_compiler::script_syntax_errors(&snapshot.source, parse))
            .unwrap_or_default()
    }

    /// Template facts of a committed carrier's own bytes, for a caller that
    /// reads one component instead of compiling it.
    ///
    /// Unlike the template of [`Self::get_analysis`], these include what the
    /// parser kept of a broken template (marked by `has_expression_errors`)
    /// and do not wait for the files other blocks name with `src`. They carry
    /// no class domains and no unused-declaration facts, and are not retained.
    #[must_use]
    pub fn own_template_analysis(
        &self,
        canonical_id: &str,
    ) -> Option<verter_session_query::analysis::template::TemplateAnalysisSnapshot> {
        let canonical_id = self.resolve_alias_or_canonical(canonical_id);
        let snapshot = self.scheduler.try_get_source(&canonical_id)?;
        let data = snapshot.downcast_data::<host_executor::HostSourceData>()?;
        let facts =
            verter_compiler::framework_common::registered_carrier_projection::template_facts_from_catalog(
                data.framework_parse.as_deref()?,
                &snapshot.source,
                verter_compiler::framework_common::registered_carrier_projection::TemplateFactsBasis::Recovered,
            )?;
        let script = self.get_analysis(&canonical_id)?;
        Some(crate::template_convert::convert_raw_to_analysis(
            (&facts).into(),
            &crate::host_resolve::template_converter_inputs(&script.imports, &script.bindings),
            &crate::template_convert::TemplateClassDomainIndex::empty(),
            None,
        ))
    }

    /// What the markup of a committed Svelte component refers to and uses,
    /// for a caller that reads one component instead of compiling it.
    ///
    /// `None` for a file that is not a Svelte component. Read from the
    /// retained parse on every call and not retained itself.
    #[must_use]
    pub fn svelte_markup(&self, canonical_id: &str) -> Option<SvelteMarkup> {
        let canonical_id = self.resolve_alias_or_canonical(canonical_id);
        let snapshot = self.scheduler.try_get_source(&canonical_id)?;
        let data = snapshot.downcast_data::<host_executor::HostSourceData>()?;
        let parsed =
            crate::typeinfo::adapters::svelte::svelte_parse(data.framework_parse.as_deref()?)?;
        let inventory = verter_compiler::svelte::template_inventory::SvelteTemplateInventory::read(
            &parsed,
            &snapshot.source,
        );
        Some(SvelteMarkup {
            references: inventory
                .references
                .iter()
                .map(crate::template_convert::identifier_reference)
                .collect(),
            inventory,
        })
    }

    /// Clone the structure and revision stamp from one committed source record.
    #[doc(hidden)]
    pub fn registered_file_structure_snapshot(
        &self,
        canonical_id: &str,
    ) -> Option<(
        crate::carrier_publication_store::RegisteredFileStructure,
        crate::carrier_publication_store::HostSourceRevisionToken,
    )> {
        let canonical_id = self.resolve_alias_or_canonical(canonical_id);
        let source = self.scheduler.try_get_source(&canonical_id)?;
        let data = source.downcast_data::<host_executor::HostSourceData>()?;
        Some((data.structure.clone()?, data.revision_token))
    }

    /// Return the projection host's local revision stamp for the same Source-stage
    /// record that owns the registered carrier structure.
    #[doc(hidden)]
    pub fn registered_source_revision_token(
        &self,
        canonical_id: &str,
    ) -> Option<crate::carrier_publication_store::HostSourceRevisionToken> {
        let canonical_id = self.resolve_alias_or_canonical(canonical_id);
        Some(
            self.scheduler
                .try_get_source(&canonical_id)?
                .downcast_data::<host_executor::HostSourceData>()?
                .revision_token,
        )
    }

    /// Return the content identity of the committed source record: its whole
    /// hash.
    ///
    /// Unlike [`Self::registered_source_revision_token`], which a cache
    /// eviction followed by an identical reload advances, this is the same
    /// for every commit of the same bytes. A reader that retains an answer
    /// derived from the source records it as dependency evidence, so evicting
    /// or resetting the file's cached state never invalidates the answer;
    /// only a commit of other bytes does.
    #[must_use]
    pub fn registered_source_whole_hash(
        &self,
        canonical_id: &str,
    ) -> Option<CommittedSourceContent> {
        let canonical_id = self.resolve_alias_or_canonical(canonical_id);
        Some(CommittedSourceContent(
            self.scheduler.try_get_source(&canonical_id)?.whole_hash,
        ))
    }

    /// Return the content-free schema-8 projection for one committed carrier.
    /// The projection is derived solely from the registered envelope.
    pub fn ordered_sfc_structure(
        &self,
        canonical_id: &str,
    ) -> Option<verter_session_query::analysis::component_meta::OrderedSfcStructureAnalysis> {
        let structure = self.registered_file_structure(canonical_id)?;
        Some(crate::host_resolve::ordered_sfc_structure_analysis(
            &structure,
        ))
    }

    /// Get the scheduler's analysis snapshot for a file.
    pub fn scheduler_analysis(
        &self,
        canonical_id: &str,
    ) -> Option<Arc<verter_scheduler::node::AnalysisSnapshot>> {
        self.scheduler.try_get_analysis(canonical_id)
    }

    /// Get export signatures from the scheduler's analysis snapshot.
    ///
    /// This is the lock-free read path — returns data from the scheduler's
    /// `ArcSwap` snapshots without touching any host RwLock.
    pub fn scheduler_export_signatures(
        &self,
        canonical_id: &str,
    ) -> Option<Vec<verter_session_query::analysis::types::ExportSignature>> {
        let snap = self.scheduler.try_get_analysis(canonical_id)?;
        let data = snap.downcast_data::<host_executor::HostAnalysisData>()?;
        Some(data.export_signatures.clone())
    }

    /// Get script analysis from the scheduler's analysis snapshot.
    ///
    /// Returns an `Arc::clone` of the shared snapshot — a refcount bump, not a
    /// deep copy of the ~18 owned vectors. Callers that need an owned copy call
    /// `.as_ref().clone()`.
    pub fn scheduler_script_analysis(
        &self,
        canonical_id: &str,
    ) -> Option<Arc<verter_session_query::analysis::script_snapshot::ScriptAnalysisSnapshot>> {
        let snap = self.scheduler.try_get_analysis(canonical_id)?;
        let data = snap.downcast_data::<host_executor::HostAnalysisData>()?;
        Some(Arc::clone(&data.script_analysis))
    }

    /// Get compiled virtual files from the scheduler's artifact snapshot.
    ///
    /// Returns the compile output for a specific profile if available.
    #[allow(dead_code)] // Tested via scheduler_tests; LSP will call once migrated
    pub(crate) fn scheduler_artifact_outputs(
        &self,
        canonical_id: &str,
        profile_hash: u64,
    ) -> Option<rustc_hash::FxHashMap<crate::types::VirtualNodeKind, crate::types::CachedVirtualFile>>
    {
        let snap = self
            .scheduler
            .try_get_artifact(canonical_id, profile_hash)?;
        let data = snap.downcast_data::<host_executor::HostArtifactData>()?;
        Some(data.outputs.clone())
    }

    /// Get artifact diagnostics from the scheduler's artifact snapshot.
    #[allow(dead_code)] // Tested via scheduler_tests; LSP will call once migrated
    pub(crate) fn scheduler_artifact_diagnostics(
        &self,
        canonical_id: &str,
        profile_hash: u64,
    ) -> Option<DiagnosticsSnapshot> {
        let snap = self
            .scheduler
            .try_get_artifact(canonical_id, profile_hash)?;
        let data = snap.downcast_data::<host_executor::HostArtifactData>()?;
        Some(data.diagnostics.clone())
    }

    /// Get style analyses from the scheduler's analysis snapshot.
    pub fn scheduler_style_analyses(
        &self,
        canonical_id: &str,
    ) -> Option<
        verter_session_query::analysis::file_analysis::SharedList<
            verter_session_query::analysis::style::StyleBlockAnalysis,
        >,
    > {
        let snap = self.scheduler.try_get_analysis(canonical_id)?;
        let data = snap.downcast_data::<host_executor::HostAnalysisData>()?;
        Some(data.style_analyses.clone())
    }

    /// Override-aware file state for a profile.
    ///
    /// When a content override exists for `profile`, returns the override's
    /// synthetic source, meta, script_analysis, and framework_parse. Otherwise
    /// returns raw scheduler data. Returns `None` if file not in scheduler.
    pub(crate) fn effective_file_state(
        &self,
        canonical_id: &str,
        profile: Option<u64>,
    ) -> Option<EffectiveFileState> {
        let snap = self.scheduler.try_get_source(canonical_id)?;
        self.effective_file_state_from_snapshot(&snap, canonical_id, profile)
    }

    /// [`Self::effective_file_state`] over a CALLER-HELD source
    /// snapshot.
    ///
    /// The compile pipeline reads the scheduler source exactly once
    /// per request and derives every content-determined compile input
    /// — the compiled bytes, the script analysis, and the
    /// `whole_hash` that keys a `Content`-mode publish — from that
    /// single snapshot. An independent re-read here could observe a
    /// newer source version than the rest of the request, pairing
    /// bytes from one content version with the key hash of another.
    /// Returns `None` when the snapshot carries no host source data.
    pub(crate) fn effective_file_state_from_snapshot(
        &self,
        snap: &Arc<verter_scheduler::node::SourceSnapshot>,
        _canonical_id: &str,
        profile: Option<u64>,
    ) -> Option<EffectiveFileState> {
        use crate::host_executor::HostSourceData;

        let hd = snap.downcast_data::<HostSourceData>()?;

        let _ = profile;

        // One effective-file-state projection duplicates the whole parse
        // snapshot's analysis surface per call.
        verter_audit::attribute!(AnalysisSnapshotCopy);
        Some(EffectiveFileState {
            source: snap.source.clone(),
            file_language: hd.file_language.clone(),
            meta: hd.parse.meta.clone(),
            script_analysis: hd.parse.script_analysis.clone(),
            framework_parse: hd.framework_parse.clone(),
            script_parse_key: hd.script_parse_key.clone(),
            whole_hash: hd.parse.whole_hash,
        })
    }

    /// Raw style analyses from the scheduler.
    ///
    /// Processed block content is compiler input and never mutates the carrier's
    /// authored analysis. Returns `None` if the file is not in the scheduler.
    pub(crate) fn effective_style_analyses(
        &self,
        canonical_id: &str,
        _profile: Option<u64>,
    ) -> Option<Vec<verter_session_query::analysis::style::StyleBlockAnalysis>> {
        use crate::host_executor::HostAnalysisData;

        let analysis_snap = self.scheduler.try_get_analysis(canonical_id)?;
        let ad = analysis_snap.downcast_data::<HostAnalysisData>()?;
        let raw = &ad.style_analyses;

        Some(raw.as_ref().clone())
    }
}

/// The markup of one Svelte component; see [`VerterHost::svelte_markup`].
#[derive(Debug, Clone)]
pub struct SvelteMarkup {
    /// The inventory's references, in the form template analysis has them.
    pub references: Vec<verter_session_query::analysis::template::TemplateIdentifierReference>,
    pub inventory: verter_compiler::svelte::template_inventory::SvelteTemplateInventory,
}

impl SvelteMarkup {
    /// The markup's own declaration of the component `usage` names, in the
    /// form template analysis has it.
    #[must_use]
    pub fn declaration_of(
        &self,
        usage: &verter_compiler::svelte::template_inventory::SvelteComponentUsage,
    ) -> Option<verter_session_query::analysis::template::TemplateIdentifierDeclaration> {
        usage
            .declaration
            .as_ref()
            .map(crate::template_convert::identifier_declaration)
    }
}
