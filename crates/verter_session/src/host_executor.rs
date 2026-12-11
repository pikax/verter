//! Host stage executor — connects the scheduler to real parse/analysis/compile logic.
//!
//! Implements [`StageExecutor`] by calling into the host's existing parse pipeline.
//! Each stage produces a snapshot with host-specific data that can be downcast
//! by the host facade.

use std::sync::Arc;

use verter_type_engine::instant::Instant;

use verter_language::FileLanguage;
use verter_scheduler::execution::executor::{
    ExtractedDeps, StageError, StageErrorKind, StageExecutor,
};
use verter_scheduler::node::{
    AnalysisSnapshot, ArtifactSnapshot, EmptyData, SnapshotData, SourceSnapshot,
};

use crate::types::{HostConfig, ParseSnapshot};

#[cfg(test)]
fn scheduler_dep_resolution_counts(
) -> &'static parking_lot::Mutex<rustc_hash::FxHashMap<String, u64>> {
    static COUNTS: std::sync::OnceLock<parking_lot::Mutex<rustc_hash::FxHashMap<String, u64>>> =
        std::sync::OnceLock::new();
    COUNTS.get_or_init(|| parking_lot::Mutex::new(rustc_hash::FxHashMap::default()))
}

#[cfg(test)]
pub(crate) fn reset_scheduler_dep_resolution_count_for_test(canonical_id: &str) {
    scheduler_dep_resolution_counts()
        .lock()
        .remove(canonical_id);
}

#[cfg(test)]
pub(crate) fn scheduler_dep_resolution_count_for_test(canonical_id: &str) -> u64 {
    scheduler_dep_resolution_counts()
        .lock()
        .get(canonical_id)
        .copied()
        .unwrap_or(0)
}

/// A source stage publishes nothing for a script whose parse, or the
/// walk-stack lease of its walks, was refused: the stage fails with the
/// typed [`StageErrorKind::StackUnavailable`] instead of publishing a
/// snapshot read off a program the source is not.
fn refuse_unparsed(parse_snapshot: &ParseSnapshot) -> Result<(), StageError> {
    match parse_snapshot.refused {
        Some(refused) => Err(StageError::stack_unavailable(refused.needed)),
        None => Ok(()),
    }
}

/// Host-specific data stored in a [`SourceSnapshot`].
///
/// Wraps a `ParseSnapshot` — the result of SFC tokenization, hashing, and analysis.
/// Also carries the framework-neutral parse artifact (for carrier files), the
/// file's language row, the authoritative `source_type` computed once at parse
/// time, the catalog eval-source `Arc<str>` for this source revision, and the
/// measured parse duration for performance tracking.
#[derive(Debug, verter_retention::heap_size::HeapSize)]
#[allow(dead_code)] // Fields read progressively during 3 migration
pub struct HostSourceData {
    storage: verter_retention::pinned_heap::StoragePin,
    pub(crate) parse: ParseSnapshot,
    /// Framework-neutral parse artifact from the carrier producer
    /// (`parse_vue_snapshot` wraps the Vue parse into it). Reused during
    /// compilation to avoid re-parsing. `None` for plain scripts.
    pub(crate) framework_parse:
        Option<Arc<verter_compiler::framework_common::FrameworkParseArtifact>>,
    /// A plain script's parse identity for this source revision, derived
    /// from the source bytes once here (a framework carrier's is its
    /// `framework_parse` key). `None` for carriers, and for a language
    /// with no default parse identity.
    pub(crate) script_parse_key: Option<verter_language::ParseKey>,
    /// This revision's bytes read under ANOTHER language than their own
    /// ([`snapshot_parse_key_under`]), derived on first demand. One cell
    /// suffices: the other language is the one the file is analysed under
    /// (a runtime script's declaration companion's), one per revision; a
    /// read under yet another language derives without caching.
    pub(crate) analysis_parse_key: verter_retention::pinned_heap::PinnedOnce<(
        FileLanguage,
        Option<verter_language::ParseKey>,
    )>,
    /// Sole registered envelope owner for carrier sources.
    pub(crate) structure: Option<crate::carrier_publication_store::RegisteredFileStructure>,
    #[heap_size(inline)]
    pub(crate) revision_token: crate::carrier_publication_store::HostSourceRevisionToken,
    /// The file's language row (framework carrier vs. plain script).
    pub(crate) file_language: FileLanguage,
    /// Authoritative `SourceType` for downstream type-resolution cache keys,
    /// computed once during `execute_source` with full access to the parse
    /// artifact. Readers must prefer this value over recomputing from raw
    /// source + `framework_parse` (which is unstable when `framework_parse`
    /// is dropped).
    #[heap_size(inline)]
    pub(crate) source_type: oxc_span::SourceType,
    /// Catalog eval-source for this source revision. Carriers store the
    /// backend `Arc<str>` from the retained source-stage catalog row
    /// invoked once after publication; non-carriers clone the raw source
    /// Arc. IndexedReady clones this handle — it does not recatalog.
    pub(crate) eval_source: Arc<str>,
    /// Wall-clock parse duration in milliseconds.
    pub(crate) parse_duration_ms: f64,
}

/// The exact parse identity of `snapshot`'s own bytes read as a file of
/// `file_language`: the snapshot's identity under its own language,
/// otherwise [`crate::parse::source_parse_key_for`] over the snapshot's
/// bytes, derived once per revision ([`HostSourceData::analysis_parse_key`]).
/// It takes the snapshot, never separate bytes, so the cell can only ever
/// hold the identity of the revision that owns it.
pub(crate) fn snapshot_parse_key_under(
    snapshot: &verter_scheduler::node::SourceSnapshot,
    file_language: &FileLanguage,
) -> Option<verter_language::ParseKey> {
    let hd = snapshot.downcast_data::<HostSourceData>()?;
    if *file_language == hd.file_language {
        return hd.source_parse_key();
    }
    let derive = || crate::parse::source_parse_key_for(&snapshot.source, file_language);
    let (language, parse_key) = hd
        .analysis_parse_key
        .get_or_init(|| (file_language.clone(), derive()));
    if language == file_language {
        parse_key.clone()
    } else {
        derive()
    }
}

impl SnapshotData for HostSourceData {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl HostSourceData {
    fn pin_storage(&self, source: &Arc<str>) {
        self.storage.ensure(
            &(self, source),
            verter_retention::allocation::arc_block_bytes(std::mem::size_of::<Self>()),
            &Default::default(),
        );
    }

    /// The exact parse identity of this source revision under its runtime
    /// language, without a pass over its bytes: a carrier's is the key its
    /// framework parse recorded, a plain script's the one derived once with
    /// this snapshot ([`Self::script_parse_key`]). The identity
    /// [`verter_session_query::source::framework_parse::exact_source_parse_key`]
    /// derives from the snapshot's source (`None` where that refuses).
    pub(crate) fn source_parse_key(&self) -> Option<verter_language::ParseKey> {
        match self.framework_parse.as_deref() {
            Some(artifact) => {
                verter_session_query::source::framework_parse::carrier_source_parse_key(
                    &self.file_language,
                    crate::parse::carrier_parse_key(artifact),
                )
            }
            None => self.script_parse_key.clone(),
        }
    }

    /// The exact artifact key of this source revision for `canonical` under
    /// `parse_env_hash`, built from the snapshot's own content hash, language
    /// and parse identity: one snapshot, no pass over the source.
    pub(crate) fn artifact_key(
        &self,
        canonical: Arc<str>,
        parse_env_hash: verter_session_query::analysis::types::Hash16,
    ) -> Option<verter_session_query::source::artifact_key::FileArtifactKey> {
        self.source_parse_key().map(|parse_key| {
            verter_session_query::source::artifact_key::FileArtifactKey::for_parse_identity(
                canonical,
                self.parse.whole_hash,
                parse_key,
                self.file_language.clone(),
                parse_env_hash,
            )
        })
    }
}

/// Pre-computed Arc-wrapped views of immutable `ScriptAnalysisSnapshot` fields.
///
/// Built once during `execute_analysis()` from the parse results. These fields
/// are never mutated after construction, so Arc sharing across all `get_analysis()`
/// calls is safe and avoids repeated cloning.
#[derive(Debug, Clone, verter_retention::heap_size::HeapSize)]
#[allow(dead_code)] // Fields are part of the get_analysis surface.
pub struct AnalysisArcs {
    pub(crate) module_references: verter_session_query::analysis::file_analysis::SharedList<
        verter_session_query::analysis::types::AnalyzedModuleReference,
    >,
    pub(crate) macros: verter_session_query::analysis::file_analysis::SharedList<
        verter_session_query::analysis::types::AnalyzedMacro,
    >,
    pub(crate) macro_type_deps: verter_session_query::analysis::file_analysis::SharedList<
        verter_session_query::analysis::types::MacroTypeDep,
    >,
    pub(crate) vue_api_calls: verter_session_query::analysis::file_analysis::SharedList<
        verter_session_query::analysis::types::VueApiCallSite,
    >,
    pub(crate) dom_query_calls: verter_session_query::analysis::file_analysis::SharedList<
        verter_session_query::analysis::script_snapshot::DomQueryCallSite,
    >,
    pub(crate) css_var_manipulations: verter_session_query::analysis::file_analysis::SharedList<
        verter_session_query::analysis::types::CssVarManipulation,
    >,
    pub(crate) script_binding_occurrences:
        verter_session_query::analysis::file_analysis::SharedList<
            verter_session_query::analysis::types::ScriptBindingOccurrence,
        >,
    pub(crate) store_usages: verter_session_query::analysis::file_analysis::SharedList<
        verter_session_query::analysis::types::StoreUsage,
    >,
    pub(crate) store_definitions: verter_session_query::analysis::file_analysis::SharedList<
        verter_session_query::analysis::types::StoreDefinition,
    >,
}

impl AnalysisArcs {
    /// Build Arc-wrapped caches from a script analysis snapshot.
    pub(crate) fn from_analysis(
        sa: &verter_session_query::analysis::script_snapshot::ScriptAnalysisSnapshot,
    ) -> Self {
        Self {
            module_references: verter_session_query::analysis::file_analysis::SharedList::new(
                sa.module_references.clone(),
            ),
            macros: verter_session_query::analysis::file_analysis::SharedList::new(
                sa.macros.clone(),
            ),
            macro_type_deps: verter_session_query::analysis::file_analysis::SharedList::new(
                sa.macro_type_deps.clone(),
            ),
            vue_api_calls: verter_session_query::analysis::file_analysis::SharedList::new(
                sa.vue_api_calls.clone(),
            ),
            dom_query_calls: verter_session_query::analysis::file_analysis::SharedList::new(
                sa.dom_query_calls.clone(),
            ),
            css_var_manipulations: verter_session_query::analysis::file_analysis::SharedList::new(
                sa.css_var_manipulations.clone(),
            ),
            script_binding_occurrences:
                verter_session_query::analysis::file_analysis::SharedList::new(
                    sa.script_binding_occurrences.clone(),
                ),
            store_usages: verter_session_query::analysis::file_analysis::SharedList::new(
                sa.store_usages.clone(),
            ),
            store_definitions: verter_session_query::analysis::file_analysis::SharedList::new(
                sa.store_definitions.clone(),
            ),
        }
    }
}

/// Host-specific data stored in an [`AnalysisSnapshot`].
///
/// Contains real script analysis, export signatures, style analyses, and
/// pre-computed Arc-wrapped analysis fields for cheap sharing.
#[derive(Debug, verter_retention::heap_size::HeapSize)]
#[allow(dead_code)] // arcs field is part of the get_analysis surface.
pub struct HostAnalysisData {
    storage: verter_retention::pinned_heap::StoragePin,
    pub(crate) script_analysis:
        Arc<verter_session_query::analysis::script_snapshot::ScriptAnalysisSnapshot>,
    pub(crate) export_signatures: Vec<verter_session_query::analysis::types::ExportSignature>,
    pub(crate) style_analyses: verter_session_query::analysis::file_analysis::SharedList<
        verter_session_query::analysis::style::StyleBlockAnalysis,
    >,
    pub(crate) markup_class_tokens: verter_session_query::analysis::file_analysis::SharedList<
        verter_session_query::analysis::template::MarkupClassToken,
    >,
    pub(crate) arcs: AnalysisArcs,
}

impl SnapshotData for HostAnalysisData {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl HostAnalysisData {
    fn charged(self) -> Self {
        self.storage.ensure(
            &self,
            verter_retention::allocation::arc_block_bytes(std::mem::size_of::<Self>()),
            &Default::default(),
        );
        self
    }
}

/// Host-specific data stored in an [`ArtifactSnapshot`].
///
/// Contains compiled virtual files and diagnostics from a compile slot.
/// Fields are accessed via `downcast_data::<HostArtifactData>()` which the
/// compiler's static analysis cannot see through.
#[derive(Debug)]
#[allow(dead_code)] // Read via Any::downcast_ref in scheduler_artifact_outputs/diagnostics
pub struct HostArtifactData {
    /// Shared with the session slot so source invalidation preserves the last actual serve.
    pub(crate) last_access_tick: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) outputs:
        rustc_hash::FxHashMap<crate::types::VirtualNodeKind, crate::types::CachedVirtualFile>,
    pub(crate) diagnostics: crate::types::DiagnosticsSnapshot,
}

impl SnapshotData for HostArtifactData {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Stage executor that calls into the host's parse pipeline.
///
/// For the Source stage, calls `parse_vue_snapshot` or `parse_non_sfc_snapshot`.
/// Analysis and Artifact stages delegate back to the host facade (the scheduler
/// provides coordination, the host provides domain logic).
pub struct HostStageExecutor {
    #[cfg(any(test, feature = "test-support"))]
    pin_context: verter_retention::pinned_heap::PinContext,
    pub config: HostConfig,
    pub workspace: Arc<parking_lot::RwLock<Arc<dyn verter_workspace::WorkspaceAccess>>>,
    /// Host-owned provenance counters. The executor bumps `sfc_parses`
    /// once per Vue SFC structure parse so the cold-build dedup
    /// counters observe scheduler-stage parses (rayon workers have no
    /// capture-token TLS).
    pub provenance: Arc<crate::meta_provenance::MetaProvenance>,
    pub source_authority:
        Arc<verter_language::registered_source_authority::RegisteredSourceAuthority>,
    pub grammar_authority: Arc<verter_language::carrier_grammar::CarrierGrammarAuthority>,
    pub publication_store: Arc<crate::carrier_publication_store::CarrierPublicationStore>,
    pub host_instance: crate::carrier_publication_store::HostInstanceId,
    pub registered_envelope_ingest: Arc<
        parking_lot::Mutex<
            rustc_hash::FxHashMap<
                String,
                crate::carrier_publication_store::RegisteredFileStructure,
            >,
        >,
    >,
}

impl HostStageExecutor {
    pub fn new(
        config: HostConfig,
        workspace: Arc<parking_lot::RwLock<Arc<dyn verter_workspace::WorkspaceAccess>>>,
        provenance: Arc<crate::meta_provenance::MetaProvenance>,
        source_authority: Arc<
            verter_language::registered_source_authority::RegisteredSourceAuthority,
        >,
        grammar_authority: Arc<verter_language::carrier_grammar::CarrierGrammarAuthority>,
        publication_store: Arc<crate::carrier_publication_store::CarrierPublicationStore>,
        host_instance: crate::carrier_publication_store::HostInstanceId,
        registered_envelope_ingest: Arc<
            parking_lot::Mutex<
                rustc_hash::FxHashMap<
                    String,
                    crate::carrier_publication_store::RegisteredFileStructure,
                >,
            >,
        >,
    ) -> Self {
        Self {
            #[cfg(any(test, feature = "test-support"))]
            pin_context: Default::default(),
            config,
            workspace,
            provenance,
            source_authority,
            grammar_authority,
            publication_store,
            host_instance,
            registered_envelope_ingest,
        }
    }
}

impl HostStageExecutor {
    #[cfg_attr(feature = "semantic-observe", hotpath::measure)]
    /// The source stage's snapshot of `content`: see [`StageExecutor::execute_source`].
    fn source_snapshot(
        &self,
        canonical_id: &str,
        file_language: FileLanguage,
        content: Arc<str>,
        generation: u64,
        incarnation: u64,
    ) -> Result<SourceSnapshot, StageError> {
        #[cfg(any(test, feature = "test-support"))]
        let _pin_scope = self.pin_context.enter_for_test();
        // Every ingress names this host's scheduler node object as well as
        // its generation: a removed or reset file's successor restarts its
        // generation sequence, so the generation alone could repeat a
        // retired revision for different bytes.
        let revision_token = crate::carrier_publication_store::HostSourceRevisionToken {
            host_instance: self.host_instance,
            source_version: verter_scheduler::node::SourceVersion {
                incarnation,
                generation,
            },
        };
        // Carrier dispatch: a framework CARRIER file whose catalog frontend
        // is installed routes source-stage parse through the publication
        // store. EVERY OTHER framework row (a framework TEMPLATE, an
        // unregistered carrier adapter, a same-adapter NON-carrier language)
        // is the typed unsupported-language state — never a silent empty,
        // never a panic. Plain scripts take the script parse path. The
        // dispatchable predicate is keyed on the FULL `(adapter_id, carrier
        // language id)` row, never adapter id alone.
        let dispatchable_carrier = match (
            file_language.adapter_id(),
            file_language.carrier_language_id(),
        ) {
            (Some(adapter_id), Some(carrier_language_id))
                if verter_compiler::framework_common::registered_carrier_projection::registered_frontend_for(
                    adapter_id,
                    carrier_language_id,
                )
                .is_some() =>
            {
                Some((adapter_id, carrier_language_id))
            }
            _ => None,
        };
        if let (None, Some(adapter_id)) = (dispatchable_carrier, file_language.adapter_id()) {
            // A framework row that is NOT a dispatchable carrier (template,
            // unregistered carrier, same-adapter non-carrier) is unsupported.
            return Err(StageError::unsupported_language(adapter_id.clone()));
        }

        // Per-file timing capture is gated on the active request's
        // `audit_timing_capture` flag. The host's own `parse_duration_ms`
        // on `HostSourceData` keeps its existing semantics; the audit
        // ledger push happens only when timing capture is on AND a
        // request context is installed.
        #[cfg(feature = "semantic-observe")]
        let timing_on = verter_audit::specialise!(crate::capture::installed_mode() => M, {
            verter_type_engine::request_observers::capture_timing_enabled::<M>(&verter_type_engine::request_observers::CaptureTargets::installed::<M>())
        });

        #[cfg(test)]
        let _catalog_host = crate::parse::CatalogEvalSourceHostGuard::new(self.host_instance.get());

        let parse_start = Instant::now();

        let snapshot = if let Some((adapter_id, carrier_language_id)) = dispatchable_carrier {
            use verter_language::registered_source_authority::{
                CanonicalFileId, FileIncarnation, SourceGeneration,
            };
            // Retain the identity-bound semantic row (adapter × registered
            // frontend epoch × Semantic) before any parse or publication.
            let semantic =
                crate::parse::retained_semantic_for_source_stage(adapter_id, carrier_language_id)
                    .ok_or_else(|| StageError::new("semantic catalog miss for carrier identity"))?;
            let ingested = self.registered_envelope_ingest.lock().remove(canonical_id);
            let (framework_parse, structure) = if let Some(structure) = ingested {
                let registered = structure.envelope().source();
                if registered.canonical().as_str() != canonical_id
                    || registered.bytes() != content.as_ref()
                    || registered.resolved_file_language() != &file_language
                {
                    return Err(StageError::new(
                        "registered envelope/source identity mismatch",
                    ));
                }
                (Arc::clone(structure.artifact()), structure)
            } else {
                // The registration names the scheduler node object that
                // committed these bytes, so it lives and retires with that
                // file lifetime: a removed or reset file's successor restarts
                // at the same generation and must never mint the retired
                // registration's snapshot or artifact identity.
                let canonical = CanonicalFileId::new(canonical_id);
                let file_incarnation = FileIncarnation::new(incarnation);
                let registered = self
                    .source_authority
                    .register_source(
                        canonical.clone(),
                        file_incarnation,
                        SourceGeneration::new(generation),
                        file_language.clone(),
                        Arc::clone(&content),
                    )
                    .map_err(|_| StageError::new("registered source authority rejected source"))?;
                // Retract the base registrations of every node object this one
                // replaced. Node incarnations increase across replacement, so a
                // late stage of a retired node never retracts its successor;
                // overlay registrations belong to their own views.
                self.source_authority
                    .retain_incarnations(&canonical, |registered| {
                        registered.get()
                            & crate::host_manage::overlay_materialize::OVERLAY_INCARNATION_BIT
                            != 0
                            || registered >= file_incarnation
                    });
                // Registered-identity fact read: the grammar comes from
                // the file's frontend catalog row, keyed adapter ×
                // carrier language. A miss (unregistered carrier, or a
                // row without a grammar fact) fails closed — never
                // another framework's grammar.
                let grammar_config = crate::carrier_publication_store::registered_carrier_grammar(
                    adapter_id,
                    carrier_language_id,
                )
                .ok_or_else(|| StageError {
                    message: format!(
                        "registered frontend for framework language adapter \
                                 '{adapter_id}' carries no registered grammar fact"
                    ),
                    kind: StageErrorKind::UnsupportedLanguage {
                        adapter_id: adapter_id.clone(),
                    },
                })?;
                let accepted = self
                    .grammar_authority
                    .accept_registered_source(&self.source_authority, &registered, grammar_config)
                    .map_err(|err| {
                        StageError::new(format!("registered grammar rejected source: {err:?}"))
                    })?;
                let request = crate::carrier_publication_store::PublicationRequestContext::new(
                    crate::carrier_publication_store::AuditRequestId::new(generation),
                    crate::carrier_publication_store::PublicationSurface::ProjectionHost,
                    verter_execution::cancellation::current_job_cancellation_token()
                        .unwrap_or_default(),
                    registered.snapshot_id().clone(),
                );
                let published = self.publication_store.publish_or_get(&accepted, request);
                // A projection refused its stack, on this stage or on the one
                // whose parse this stage shared, is the typed refusal.
                if let crate::carrier_publication_store::PublicationOutcome::Failed(
                    crate::carrier_publication_store::CarrierParseFailure::ParserRejected(reject),
                ) = &published
                {
                    if let verter_language::SyntaxReject::StackUnavailable { needed, .. } =
                        &**reject
                    {
                        return Err(StageError::stack_unavailable(*needed));
                    }
                }
                let envelope = match published {
                    crate::carrier_publication_store::PublicationOutcome::Published(envelope)
                    | crate::carrier_publication_store::PublicationOutcome::Adopted(envelope) => {
                        envelope
                    }
                    failure => {
                        return Err(StageError::new(format!(
                            "carrier publication did not admit: {failure:?}"
                        )))
                    }
                };
                (
                    Arc::clone(envelope.artifact()),
                    crate::carrier_publication_store::RegisteredFileStructure::new(envelope),
                )
            };
            let eval_source = crate::parse::invoke_retained_semantic_eval_source(
                semantic,
                content.as_ref(),
                framework_parse.as_ref(),
            );
            let mut parse_snapshot = crate::parse::carrier_snapshot_from_eval_source(
                canonical_id,
                &content,
                self.config.effective_scope(),
                &file_language,
                &self.provenance,
                &framework_parse,
                eval_source.as_ref(),
            )
            .ok_or_else(|| {
                StageError::new("published carrier artifact does not match its registered language")
            })?;
            refuse_unparsed(&parse_snapshot)?;
            // Sealed-identity wire tokens attach ONCE at record build, so
            // every serve reuses the stored styles Arc unchanged.
            crate::parse::attach_style_block_tokens(&structure, &mut parse_snapshot.style_analyses);
            crate::block_content::attach_external_request_tokens(
                &structure,
                revision_token,
                &mut parse_snapshot.external_requests,
            );
            let parse_duration_ms = parse_start.elapsed().as_secs_f64() * 1000.0;
            let source_type =
                imported_eval_source_type(&file_language, Some(framework_parse.as_ref()));
            SourceSnapshot {
                source: content,
                whole_hash: parse_snapshot.whole_hash,
                semantic_hash: parse_snapshot.semantic_hash,
                generation,
                incarnation,
                data: Arc::new(HostSourceData {
                    storage: Default::default(),
                    parse: parse_snapshot,
                    framework_parse: Some(framework_parse),
                    script_parse_key: None,
                    analysis_parse_key: Default::default(),
                    structure: Some(structure),
                    revision_token,
                    file_language,
                    source_type,
                    eval_source,
                    parse_duration_ms,
                }),
            }
        } else {
            let parse_snapshot = crate::parse::parse_non_sfc_snapshot(
                canonical_id,
                &content,
                &file_language,
                &self.provenance,
            );
            refuse_unparsed(&parse_snapshot)?;
            let parse_duration_ms = parse_start.elapsed().as_secs_f64() * 1000.0;
            let source_type = imported_eval_source_type(&file_language, None);
            // The one derivation of this revision's parse identity: every
            // artifact key read afterwards reuses it.
            let script_parse_key =
                verter_session_query::source::framework_parse::exact_source_parse_key(
                    &content,
                    &file_language,
                    None,
                );
            SourceSnapshot {
                source: Arc::clone(&content),
                whole_hash: parse_snapshot.whole_hash,
                semantic_hash: parse_snapshot.semantic_hash,
                generation,
                incarnation,
                data: Arc::new(HostSourceData {
                    storage: Default::default(),
                    parse: parse_snapshot,
                    framework_parse: None,
                    script_parse_key,
                    analysis_parse_key: Default::default(),
                    structure: None,
                    revision_token,
                    file_language,
                    source_type,
                    eval_source: content,
                    parse_duration_ms,
                }),
            }
        };

        if let Some(data) = snapshot.downcast_data::<HostSourceData>() {
            data.pin_storage(&snapshot.source);
        }

        // Push per-file parse-timing into the active request's
        // accumulator when timing capture is on. The lower-phase is
        // bundled with parse for both Vue and non-SFC sources here, so
        // `lower_ns` is reported as `0` — the parse total carries the
        // observable `parse_ns` for the request's critical-path
        // accounting.
        #[cfg(feature = "semantic-observe")]
        if timing_on {
            let total_ns = parse_start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
            if let Some(acc) = verter_type_engine::request_context::current_accumulator() {
                acc.push_file_parse_timing(
                    verter_type_engine::request_footprint::FileParseTiming {
                        canonical_id: Arc::from(canonical_id),
                        parse_ns: total_ns,
                        lower_ns: 0,
                    },
                );
            }
        }

        // Test harness hook: when a CaptureToken is bound on the current
        // thread, increment the parse-count for `canonical_id`. The
        // scheduler invokes this path on rayon worker threads, so the
        // harness's thread-local lookup is ABSENT on workers — tests
        // that assert on parse counts must arrange to bind the token on
        // the same thread that calls back into the parse path. Tests in
        // the smoke suite call `with_active_capture(...)` directly to
        // simulate a parse-completion event without touching the
        // scheduler. Returns immediately when no token is bound (the
        // production hot path).
        #[cfg(any(test, feature = "test-support"))]
        verter_type_engine::capture_token::with_active_capture(|t| {
            t.record_parse(canonical_id);
        });

        Ok(snapshot)
    }
}

impl StageExecutor for HostStageExecutor {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// The source stage is one operation: a parse or walk-stack lease
    /// refused its stack anywhere inside it (the carrier projection, the
    /// script parse, the template facts, the evaluation source) leaves a
    /// product built from an empty program in place of the source's, so
    /// the stage publishes nothing and fails with the typed refusal.
    fn execute_source(
        &self,
        canonical_id: &str,
        file_language: FileLanguage,
        content: Arc<str>,
        generation: u64,
        incarnation: u64,
    ) -> Result<SourceSnapshot, StageError> {
        let (snapshot, refused) = verter_parser::oxc_parse::refusals_within(|| {
            self.source_snapshot(
                canonical_id,
                file_language,
                content,
                generation,
                incarnation,
            )
        });
        match refused {
            Some(refused) => Err(StageError::stack_unavailable(refused.needed)),
            None => snapshot,
        }
    }

    fn extract_deps(&self, canonical_id: &str, source: &SourceSnapshot) -> ExtractedDeps {
        let host_data = match source.downcast_data::<HostSourceData>() {
            Some(d) => d,
            None => return ExtractedDeps::default(),
        };
        let parse = &host_data.parse;
        let workspace = self.workspace.read().clone();
        let resolve_dep = |specifier: &str, kind| {
            #[cfg(test)]
            {
                *scheduler_dep_resolution_counts()
                    .lock()
                    .entry(canonical_id.to_string())
                    .or_default() += 1;
            }
            match workspace
                .resolve_import_outcome(
                    canonical_id,
                    specifier,
                    verter_session_query::resolution::ResolutionContext {
                        phase: verter_session_query::resolution::ResolvePhase::CodegenBlocker,
                        kind,
                    },
                )
                .into_publication()
            {
                verter_workspace::ResolutionPublication::Admitted(admitted) => admitted
                    .into_result()
                    .map(|resolution| resolution.source_id),
                // Stage ordering is import-graph bookkeeping: it takes every
                // complete answer, retained or not.
                verter_workspace::ResolutionPublication::Unretained(unretained) => unretained
                    .into_result()
                    .map(|resolution| resolution.source_id),
                verter_workspace::ResolutionPublication::Refused(_) => None,
            }
        };

        let mut blocker_ids = Vec::new();

        // Blocker IDs from macro type deps (defineProps<ExternalType>(), etc.).
        // These files must reach Analysis before this file's Artifact can proceed,
        // because the Artifact stage needs resolved type shapes for codegen.
        for dep in &parse.script_analysis.macro_type_deps {
            if dep.import_source.starts_with('.') || dep.import_source.starts_with("../") {
                let Some(resolved) = resolve_dep(
                    &dep.import_source,
                    verter_session_query::resolution::ResolveRequestKind::TypeImport,
                ) else {
                    return ExtractedDeps::default();
                };
                blocker_ids.push(resolved);
            }
            // Bare specifier deps (e.g. "motion") are resolved via the workspace
            // resolver, not here. They'll be handled when exact resolutions are set.
        }

        ExtractedDeps {
            forward_deps: Vec::new(),
            blocker_ids,
        }
    }

    fn execute_analysis(
        &self,
        _canonical_id: &str,
        source: &SourceSnapshot,
        generation: u64,
    ) -> Result<AnalysisSnapshot, StageError> {
        #[cfg(any(test, feature = "test-support"))]
        let _pin_scope = self.pin_context.enter_for_test();
        // `AnalysisScope::NONE` deliberately carries no analysis payload.
        // Avoid materialising the Arc-wrapped read views for the empty
        // snapshot: bundler/stateless hosts still cross the scheduler's
        // Analysis commit fence, but have no analysis facts to publish.
        if self.config.effective_scope().is_empty() {
            return Ok(AnalysisSnapshot::new_empty(generation));
        }
        // In the current host architecture, analysis is computed during parse.
        // Extract the real data from HostSourceData and commit it in the
        // AnalysisSnapshot so read-side consumers get real payloads.
        if let Some(host_data) = source.downcast_data::<HostSourceData>() {
            let arcs = AnalysisArcs::from_analysis(&host_data.parse.script_analysis);
            Ok(AnalysisSnapshot {
                generation,
                incarnation: source.incarnation,
                data: Arc::new(
                    HostAnalysisData {
                        storage: Default::default(),
                        // `Arc::clone` of the shared snapshot — refcount bump, not
                        // a deep copy of ~18 owned vectors.
                        script_analysis: Arc::clone(&host_data.parse.script_analysis),
                        export_signatures: host_data.parse.export_signatures.clone(),
                        style_analyses:
                            verter_session_query::analysis::file_analysis::SharedList::new(
                                host_data.parse.style_analyses.clone(),
                            ),
                        markup_class_tokens:
                            verter_session_query::analysis::file_analysis::SharedList::new(
                                host_data.parse.markup_class_tokens.clone(),
                            ),
                        arcs,
                    }
                    .charged(),
                ),
            })
        } else {
            Ok(AnalysisSnapshot::new_empty(generation))
        }
    }

    fn execute_artifact(
        &self,
        _canonical_id: &str,
        _source: &SourceSnapshot,
        _analysis: &AnalysisSnapshot,
        profile_hash: u64,
        generation: u64,
    ) -> Result<ArtifactSnapshot, StageError> {
        // Compilation requires the full host context (CompileProfile, external sources).
        // The host facade handles compilation directly using scheduler snapshots as input.
        Ok(ArtifactSnapshot {
            generation,
            profile_hash,
            data: Arc::new(EmptyData),
        })
    }
}

/// Re-export of the pure source-type helper owned by [`crate::parse`].
///
/// Owner of the single source-type computation: on native the scheduler calls
/// this once at [`HostStageExecutor::execute_source`] time and stores the result
/// on [`HostSourceData::source_type`]. Downstream cache-key callers must prefer
/// the scheduler-stored value (via [`crate::VerterHost::authoritative_source_type_for`])
/// over recomputing — recomputation with `framework_parse: None` produces a
/// different `SourceType` than with `Some(artifact)` for the same `.vue` file
/// whose `<script>` block uses `lang="tsx"` / `lang="jsx"` / `lang="js"`.
///
/// The underlying function lives in [`crate::parse::imported_eval_source_type`]
/// so WASM-only fall-back paths can reach it without the scheduler feature.
pub(crate) use crate::parse::imported_eval_source_type;

#[cfg(test)]
#[path = "stack_refusal_tests.rs"]
mod stack_refusal_tests;
