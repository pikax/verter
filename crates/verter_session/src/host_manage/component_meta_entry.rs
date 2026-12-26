//! `host_manage::component_meta_entry` — public component-meta query
//! entry points + audit-record dispatch.
//!
//! Domain H. Holds the `evaluate_types`,
//! `get_component_meta`, and `get_component_meta_with_resolution`
//! public entry points along with the
//! [`ComponentMetaResultDb`](crate::component_meta_result_db::ComponentMetaResultDb)
//! cache hit / publish / dep-signature helpers and the audit-record
//! intake. Public surface remains rooted at `crate::host_manage::*`;
//! this file contributes a continuation `impl VerterHost { … }` block.

use std::sync::Arc;

use verter_type_engine::instant::Instant;

use crate::VerterHost;
use verter_type_engine::named_fact_tracer;

#[cfg(any(test, feature = "test-support"))]
use verter_type_engine::engine_test_knobs::TracerScope;

use super::{
    component_meta_options_fingerprint, extract_component_meta_from_resolved, ComponentMetaOptions,
};
use verter_type_engine::request_observers::{component_meta_debug, component_meta_debug_enabled};

#[cfg(test)]
thread_local! {
    /// Test-only knob: when `true`, the next
    /// [`VerterHost::validation_token_still_live`] call returns `false`
    /// (consuming the flag), forcing the publish fence to skip promotion
    /// exactly as if the snapshot had been superseded mid-flight. Lets
    /// the discriminating publish-fence test assert the cold result is
    /// NOT promoted under a superseded token without a racing thread.
    pub(crate) static PUBLISH_FENCE_FORCE_SUPERSEDE: std::cell::Cell<bool> = const {
        std::cell::Cell::new(false)
    };
}

#[cfg(test)]
thread_local! {
    /// Test-only hook: runs ONCE (consuming itself) at the top of the two
    /// SHARED cold bodies (`component_meta_via_view_cold` /
    /// `component_meta_with_resolution_cold`) — AFTER the entry captured its
    /// fixed store view, BEFORE the pinned resolve dispatches. Lets a
    /// barrier-controlled view-consistency test land a dependency mutation
    /// in exactly the capture→resolve window and assert the response is
    /// view-CONSISTENT (fully the captured view's world — never a
    /// fresh-view analysis paired with capture-bound materialization).
    pub(crate) static COLD_BODY_PRE_RESOLVE_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Run (and consume) the test-only pre-resolve hook. No-op when disarmed.
#[cfg(test)]
pub(crate) fn run_cold_body_pre_resolve_hook() {
    COLD_BODY_ENTRIES.with(|count| count.set(count.get().saturating_add(1)));
    if let Some(hook) = COLD_BODY_PRE_RESOLVE_HOOK.with(|slot| slot.borrow_mut().take()) {
        hook();
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static COLD_BODY_ENTRIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// Test-only hook: runs ONCE (consuming itself) on the WARM arm of the
    /// output-bearing view entry — AFTER the warm cache entry validated
    /// against the captured view, BEFORE the output materializes. Lets a
    /// view-consistency test land a dependency mutation in exactly that
    /// window and assert the materialization runs under the SAME capture
    /// the validation used (an old-analysis/fresh-view implementation
    /// materializes the mutated world and tears).
    pub(crate) static WARM_OUTPUT_PRE_MATERIALIZE_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Run (and consume) the test-only warm pre-materialize hook. No-op when
/// disarmed.
#[cfg(test)]
pub(crate) fn run_warm_output_pre_materialize_hook() {
    if let Some(hook) = WARM_OUTPUT_PRE_MATERIALIZE_HOOK.with(|slot| slot.borrow_mut().take()) {
        hook();
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only hook between finalized output reads and warm publication
    /// evidence construction. It makes key drift at that exact boundary
    /// deterministic without invalidating the materialization read set.
    pub(crate) static WARM_OUTPUT_PRE_EVIDENCE_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_warm_output_pre_evidence_hook() {
    if let Some(hook) = WARM_OUTPUT_PRE_EVIDENCE_HOOK.with(|slot| slot.borrow_mut().take()) {
        hook();
    }
}

/// What one cold component-meta build hands back to its caller.
///
/// `completeness` is the MERGED
/// [`PublishedCompleteness`](crate::meta_resolve::PublishedCompleteness) —
/// the resolve-phase term merged with the whole-extract scope, i.e. exactly
/// the signal the publish decision gated admission on. It is carried here
/// rather than left for the caller to reconstruct because the caller has no
/// extract phase to merge: reading `resolved.completeness` off this struct
/// silently drops every extract-phase partiality source (the pre-choke
/// macro-DTO read, the fallthrough cold compute) and publishes a wire payload
/// as complete that this same compute refused to warm.
pub(crate) struct ComponentMetaColdResult {
    /// The resolved state the analysis was extracted from.
    pub(crate) resolved: crate::meta_resolve::ResolvedComponentMetaState,
    /// The projected analysis: the cell the final-result cache shares.
    pub(crate) analysis: crate::component_meta_cached_result::SharedComponentMetaAnalysis,
    /// The merged resolve + extract completeness.
    pub(crate) completeness: crate::meta_resolve::PublishedCompleteness,
    /// The admitted final result, when the cold publish produced one — the
    /// basis for this build's output publication evidence.
    pub(super) admitted: Option<
        crate::component_meta_result_db::AdmittedComponentMetaResult<
            crate::component_meta_cached_result::CachedComponentMetaResult,
        >,
    >,
}

/// The publish fence a cold component-meta compute must pass before its
/// result may warm the shared cache.
///
/// Both fields are derived from ONE captured
/// [`crate::resolver_store::BatchFixedView`]: `token` is the capture's
/// validation token and `current` is the capture's
/// [`crate::resolver_store::StoreViewRead`] arm, so neither can describe
/// a different snapshot than the one the cold compute ran under.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ColdSeedFence {
    /// The validation token of the exact view the cold compute used.
    token: crate::resolver_store::StoreViewValidationToken,
    /// Whether the manager proved that view current. A non-current
    /// (`ReturnOnly`) seed is never promoted.
    current: bool,
}

impl ColdSeedFence {
    /// Assemble a fence from a token + currentness pair that provably came
    /// from ONE store-view read (entries derive the pair from a shared
    /// [`crate::resolver_store::BatchFixedView`] capture).
    pub(crate) fn new(
        token: crate::resolver_store::StoreViewValidationToken,
        current: bool,
    ) -> Self {
        Self { token, current }
    }
}

/// Producer-owned evidence joining the exact admitted analysis result and the
/// separately-finalized output-materialization reads for one component
/// contract projection.
pub(crate) struct ComponentMetaOutputPublicationEvidence {
    pub(crate) final_result: crate::component_meta_result_db::AdmittedComponentMetaResult<
        crate::component_meta_cached_result::CachedComponentMetaResult,
    >,
    pub(crate) output_read_set: verter_session_query::facts::fact_cache::ReadSetSignature,
}

/// Materialized component-meta output plus optional cache-publication
/// evidence. Output remains caller-visible when either evidence rail refuses
/// admission; only the downstream reusable projection is then unavailable.
pub(crate) struct ComponentMetaOutputWithPublicationEvidence {
    pub(crate) output: crate::meta_resolve::ComponentMetaOutput,
    pub(crate) publication_evidence: Option<ComponentMetaOutputPublicationEvidence>,
}

fn finalized_output_signature(
    read_set: verter_session_query::facts::fact_read_set::FactReadSetFinalise,
) -> Option<verter_session_query::facts::fact_cache::ReadSetSignature> {
    match read_set {
        verter_session_query::facts::fact_read_set::FactReadSetFinalise::Ok(facts) => {
            Some(verter_session_query::facts::fact_cache::ReadSetSignature::new(facts))
        }
        verter_session_query::facts::fact_read_set::FactReadSetFinalise::NonCacheable(_)
        | verter_session_query::facts::fact_read_set::FactReadSetFinalise::MutationUnstable => None,
    }
}

/// Strip the OWNER's own `DerivedFactHash { kind: Route }` fact from a
/// `ComponentMetaResultEntry` signature before cache admission.
///
/// This is a compatibility guard for explicit legacy Route consumers. Normal
/// route-only component-meta observations use the parse-owned
/// `SyntacticRouteInterface` fact, which round-trips through `FileFacts` and is
/// deliberately unaffected by this filter.
///
/// **Why exactly this one fact.** The owner's `Route` hash is the only
/// fact in the tracer-owned signature that does NOT reliably
/// round-trip through warm validation: the owner's own `IndexedReady`
/// can lazily (re-)materialise mid-request — the cold compute's route
/// walk observes the owner's Route fact at one point of that
/// lifecycle while a later warm-hit validation reads the refreshed
/// surface. The two can disagree even with no edit, so the warm hit
/// would miss and the query cold-recompute every time — a
/// steady-state warm-cache miss / perf regression.
///
/// The filter is deliberately narrow:
///
/// - Only `kind == Route` is dropped. `DirectSource` derived facts and
///   request-bound resolution witnesses round-trip and stay.
/// - Only the OWNER's own Route fact is dropped (`canonical_id ==
///   owner_canonical`). Cross-file route facts — Route facts for the
///   route DEPS the cold compute walked — round-trip correctly and
///   MUST stay so an edit to a route dep still invalidates the
///   owner's warm hit.
/// - The owner's `FileWholeHash` fact is untouched, so owner-content
///   edits still invalidate the warm hit.
///
/// Returns the input unchanged (cloned into a fresh `Arc`) when no
/// owner-Route fact is present.
///
/// `pub(crate)` so the `resolve_component_meta` warm-cache publish
/// boundaries (`component_meta_methods.rs`) apply the identical filter —
/// the two cache paths must reach the same warm-validation outcome for
/// the same owner.
pub(crate) fn strip_owner_route_fact(
    owner_canonical: &str,
    facts: &[verter_session_query::facts::fact_cache::FactVersionRef],
) -> Arc<[verter_session_query::facts::fact_cache::FactVersionRef]> {
    let filtered: Vec<verter_session_query::facts::fact_cache::FactVersionRef> = facts
        .iter()
        .filter(|fact| {
            !matches!(
                fact,
                verter_session_query::facts::fact_cache::FactVersionRef::DerivedFactHash {
                    canonical_id,
                    kind: verter_session_query::facts::fact_cache::DerivedFactKind::Route,
                    ..
                } if **canonical_id == *owner_canonical
            )
        })
        .cloned()
        .collect();
    Arc::from(filtered.into_boxed_slice())
}

/// Project already-published macro shapes onto the legacy Rust evaluation API.
/// This data-only adapter runs after resolution, outside component-meta compute,
/// and adopts the resolution's completeness through the shared handoff.
pub(super) fn evaluated_types_at_api_boundary(
    resolved: crate::meta_resolve::ResolvedComponentMetaState,
) -> Option<verter_session_query::analysis::type_expand::ExpandedComponentTypes> {
    use verter_session_query::analysis::type_expand::{
        ExpandedField, ExpandedObjectShape, ExpansionResult,
    };

    fn copy_shape_fields(
        fields: &mut Vec<ExpandedField>,
        owner: verter_type_expr::TopLevelOwnerId,
        shape: &ExpansionResult<ExpandedObjectShape>,
    ) {
        for property in &shape.value.properties {
            let field = ExpandedField::from_source_position(
                property.name.clone(),
                owner,
                property.ty.clone(),
                None,
                property.optional,
                shape.exactness,
                shape.execution_status,
                shape
                    .diagnostics
                    .iter()
                    .filter(|diagnostic| {
                        diagnostic.property_name.as_deref() == Some(property.name.as_str())
                    })
                    .cloned()
                    .collect(),
                property.declared_in_macro_type_arg,
                verter_type_expr::ResolutionProvenance::FrameworkSurface,
            );
            if let Some(existing) = fields
                .iter_mut()
                .find(|existing| existing.name == field.name)
            {
                *existing = field;
            } else {
                fields.push(field);
            }
        }
    }

    let owners: Vec<_> = resolved
        .snapshot
        .macros
        .iter()
        .map(|mac| mac.owner)
        .collect();
    let mut evaluated = resolved.into_evaluated_types()?;
    for shape in &evaluated.define_props {
        if let Some(owner) = owners.get(shape.macro_index) {
            copy_shape_fields(&mut evaluated.props, *owner, &shape.result);
        }
    }
    for shape in &evaluated.define_emits {
        if let Some(owner) = owners.get(shape.macro_index) {
            copy_shape_fields(&mut evaluated.emits, *owner, &shape.result);
        }
    }
    Some(evaluated)
}

impl VerterHost {
    pub fn evaluate_types(
        &self,
        canonical_or_alias: &str,
    ) -> Option<verter_session_query::analysis::type_expand::ExpandedComponentTypes> {
        self.provenance
            .evaluate_types_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let resolved = self.resolve_component_meta(
            canonical_or_alias,
            verter_type_engine::semantic_query::ProjectionMode::Expanded,
        )?;
        evaluated_types_at_api_boundary(resolved)
    }

    /// Single native component-meta query.
    ///
    /// Uses `resolve_component_meta(Expanded)` as the single enrichment owner,
    /// then projects the result through the analysis-owned `extract_component_meta`.
    ///
    /// Wires this through
    /// [`ComponentMetaResultDb`](crate::component_meta_result_db::ComponentMetaResultDb):
    /// the method consults the project-global result cache first, revalidates
    /// the cached entry's dep-signature against the live host, and only falls
    /// back to the cold resolver path on miss or stale signature. The cold
    /// build publishes through the cooperative-admission completion-fence
    /// path: the published entry's dep-signature is revalidated against the
    /// live host before it warms the shared cache, so a result torn by a
    /// mid-flight change is discarded rather than published as torn state.
    ///
    /// Returns `None` if the file doesn't exist.
    ///
    /// An aborted computation (a cancelled request, a superseded view) also
    /// returns `None`: it publishes nothing. [`Self::try_get_component_meta`]
    /// names the abort.
    pub fn get_component_meta(
        &self,
        canonical_or_alias: &str,
    ) -> Option<crate::ComponentMetaDelivery> {
        self.try_get_component_meta(canonical_or_alias)
            .ok()
            .flatten()
    }

    /// [`Self::get_component_meta`], naming an aborted computation.
    pub fn try_get_component_meta(
        &self,
        canonical_or_alias: &str,
    ) -> Result<
        Option<crate::ComponentMetaDelivery>,
        verter_type_engine::semantic_query::ExecutionAbort,
    > {
        self.provenance
            .get_component_meta_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let started = component_meta_debug_enabled().then(Instant::now);
        let canonical = self.resolve_alias_or_canonical(canonical_or_alias);

        // The request exists before the probe. A retained refusal replays
        // its request spend only when a request is at its entry state, and
        // the per-request cache counters attribute the hit or miss to that
        // request. Installing after the probe dropped both.
        let _ctx_guard = self.install_request_budget_context_if_none(
            self.next_request_id(),
            canonical.as_str(),
            false,
        );

        if let Some(warm) = self.try_component_meta_cache_hit(canonical.as_str()) {
            if let Some(started) = started {
                component_meta_debug(format!(
                    "get_component_meta owner={} warm-cache hit took {:?}",
                    canonical,
                    started.elapsed(),
                ));
            }
            return Ok(Some(warm));
        }

        // Cold build through the SHARED pinned cold body
        // (`component_meta_via_view_cold`) with a base `HostViewRef` view
        // and ONE captured `BatchFixedView`: the publish fence, the
        // extraction context, AND the resolve executor all derive from that
        // single capture, so the resolve can never open a second unrelated
        // store view and pair a fresh-view analysis with the capture-bound
        // extraction context (the torn-result race). The cold body installs
        // the `with_fact_tracer` scope (R24: cold-path only — the warm-hit
        // fast path above returned before reaching here) and routes the
        // seal + admission decision through `publish_if_admissible`.
        //
        // Snapshot the project generation BEFORE the cold compute
        // dispatches any work. The carrier
        // (`fact_dep_signature`) validates only file-content
        // whole-hashes; a `ProjectGeneration` reset (tsconfig /
        // path-alias / SDK / workspace-folder change) bumps no file
        // content, so without this snapshot a
        // `bump_project_generation_and_evict` racing this cold publish
        // could strand a stale-by-project-generation entry whose
        // carrier still validates. The published entry stamps the
        // snapshotted generation; `ComponentMetaResultDb::get_with_view`
        // rejects on warm read when the live generation differs.
        let validated_at_generation = self.project_type_store.current_project_generation();
        let view = crate::session_view::HostViewRef::new(self);
        let fixed = self.capture_batch_fixed_view(&view);
        let seed_fence = ColdSeedFence::new(fixed.captured_validation_token(), fixed.is_current());
        let overlay = std::sync::Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
        verter_audit::specialise!(crate::capture::installed_mode() => M, {
            let host_ctx = crate::resolver_core::HostResolverContext::<'_, M>::from_cold_seed(
                self,
                fixed.cold_seed(),
                overlay,
            );
            let ctx: &dyn crate::resolver_core::HostRequestContext<M> = &host_ctx;
            let dispatch =
                &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::new(ctx);
            let Some(cold) = self.component_meta_via_view_cold(
                canonical.as_str(),
                &view,
                &fixed,
                ctx,
                dispatch,
                &seed_fence,
                validated_at_generation,
            )?
            else {
                return Ok(None);
            };
            let delivery =
                crate::ComponentMetaDelivery::from_completeness(cold.analysis, cold.completeness.get());

            if let Some(started) = started {
                component_meta_debug(format!(
                    "get_component_meta owner={} cold took {:?}",
                    canonical,
                    started.elapsed(),
                ));
            }
            Ok(Some(delivery))
        })
    }

    /// The component's declared members only: [`Self::try_get_component_meta`]
    /// without the attributes and listeners it passes on to its root.
    ///
    /// Those take every attribute type of the root element, which costs far
    /// more than the members do. Their fields stay empty here, so this
    /// answer is not the component's metadata: it is never published as its
    /// result, and each call computes it anew. A component whose inherited
    /// surface alone is partial is complete here.
    pub fn try_get_declared_component_meta(
        &self,
        canonical_or_alias: &str,
    ) -> Result<
        Option<crate::ComponentMetaDelivery>,
        verter_type_engine::semantic_query::ExecutionAbort,
    > {
        let canonical = self.resolve_alias_or_canonical(canonical_or_alias);
        let _ctx_guard = self.install_request_budget_context_if_none(
            self.next_request_id(),
            canonical.as_str(),
            false,
        );
        // One capture serves the resolve and the extraction, as it does for
        // the published result.
        let view = crate::session_view::HostViewRef::new(self);
        let fixed = self.capture_batch_fixed_view(&view);
        let (executor_view, executor_fp) = fixed.executor_fixed_view();
        let resolved = self.resolve_component_meta_with_view_and_fixed(
            canonical.as_str(),
            verter_type_engine::semantic_query::ProjectionMode::Expanded,
            &view,
            Some((executor_view, executor_fp, fixed.is_current())),
        );
        let overlay = std::sync::Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
        verter_audit::specialise!(crate::capture::installed_mode() => M, {
            let host_ctx = crate::resolver_core::HostResolverContext::<'_, M>::from_cold_seed(
                self,
                fixed.cold_seed(),
                overlay,
            );
            let ctx: &dyn crate::resolver_core::HostRequestContext<M> = &host_ctx;
            let Some(resolved) = resolved else {
                return absent_unless_aborted(ctx);
            };
            let dispatch =
                &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::new(ctx);
            let extract = extract_component_meta_from_resolved(
                self,
                canonical.as_str(),
                &resolved,
                false, // include_fallthrough
                ctx,
                dispatch,
            );
            let completeness = crate::meta_resolve::PublishedCompleteness::merged(
                resolved.completeness,
                extract.completeness,
            );
            if let Some(abort) =
                verter_type_engine::semantic_query::ExecutionAbort::observed_in(completeness.get())
            {
                return Err(abort);
            }
            Ok(Some(crate::ComponentMetaDelivery::from_completeness(
                crate::component_meta_cached_result::shared_component_meta_analysis(
                    extract.analysis,
                ),
                completeness.get(),
            )))
        })
    }

    /// Output-bearing BASE-HOST component-meta entry: produce the
    /// session-owned [`crate::meta_resolve::ComponentMetaOutput`] envelope
    /// (all 11 materialized wire type lanes), warm-cache-aware, with the
    /// materialization ALWAYS driven inside the same validated view the
    /// analysis was served under. The envelope carries no resolution
    /// sidecar (the audited
    /// [`Self::get_component_meta_output_with_resolution`] entry and the
    /// payload entries carry it); the materialized type lanes are fully
    /// resolved either way.
    ///
    /// Wraps the shared view-core with a base [`crate::session_view::HostViewRef`]
    /// and ONE captured [`crate::resolver_store::BatchFixedView`] — the warm
    /// probe validates against that capture's proven-current view and the
    /// materialization context seeds from the SAME capture, so a warm
    /// analysis can never be paired with a different view's dispatch.
    ///
    /// A materialization failure is the typed
    /// [`crate::meta_resolve::ComponentMetaOutputError`] (fail-closed; a
    /// present-but-unraisable source never silently materializes as
    /// `Unknown`). `Ok(None)` = the component does not resolve. An output
    /// failure never suppresses the independently-complete ANALYSIS cache
    /// entry the cold path publishes.
    pub fn get_component_meta_output(
        &self,
        canonical_or_alias: &str,
    ) -> Result<
        Option<crate::meta_resolve::ComponentMetaOutput>,
        crate::meta_resolve::ComponentMetaFailure,
    > {
        // The synchronous entry drives the request's pollable root
        // ([`Self::begin_component_meta_output`]) to its answer.
        self.begin_component_meta_output(canonical_or_alias)
            .drive(self.scheduler())
    }

    /// Output-bearing VIEW entry pinned to a caller-captured
    /// [`crate::resolver_store::BatchFixedView`]: the overlay/session,
    /// fixed-view scalar, and fixed-view batch surfaces all route here (the
    /// batch threads ONE capture into every per-item call — no extra
    /// per-item store-view reads).
    ///
    /// View fence (both arms):
    ///
    /// - **Warm.** The warm probe validates against the capture's
    ///   proven-current OVERLAID view; on a hit the output materializes
    ///   under a request context seeded from the SAME capture's cold seed —
    ///   the analysis and the materialization dispatch observe one snapshot.
    /// - **Cold.** The shared cold body resolves + extracts + publishes the
    ///   analysis under the capture's cold seed, then the output
    ///   materializes under that SAME context BEFORE it drops — never
    ///   "resolve, return, then materialize under a second unrelated view".
    ///
    /// Cache rails: the ANALYSIS cache publish happens inside the cold body
    /// BEFORE materialization and is never suppressed by an output failure;
    /// the output materialization runs in its OWN fact-tracer scope so its
    /// dependencies never fold into the analysis entry's fact signature
    /// (output dependencies are traced separately by the encoded-payload
    /// lane that admits encoded results).
    ///
    /// `with_resolution` selects whether the envelope carries the narrowed
    /// resolution sidecar (and the session-owned registry name-overlay
    /// finalize that comes with it).
    pub(crate) fn get_component_meta_output_via_view_with_fixed_store_view(
        &self,
        canonical_or_alias: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: &crate::resolver_store::BatchFixedView,
        with_resolution: bool,
    ) -> Result<
        Option<crate::meta_resolve::ComponentMetaOutput>,
        crate::meta_resolve::ComponentMetaFailure,
    > {
        self.get_component_meta_output_via_view_with_publication_evidence(
            canonical_or_alias,
            view,
            fixed,
            with_resolution,
        )
        .map(|output| output.map(|output| output.output))
    }

    /// [`Self::get_component_meta_output_via_view_with_fixed_store_view`] as
    /// a pollable computation, under its caller's request context.
    pub(crate) async fn get_component_meta_output_via_view_with_fixed_store_view_pollable(
        &self,
        canonical_or_alias: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: &crate::resolver_store::BatchFixedView,
        with_resolution: bool,
    ) -> Result<
        Option<crate::meta_resolve::ComponentMetaOutput>,
        crate::meta_resolve::ComponentMetaFailure,
    > {
        self.get_component_meta_output_via_view_with_publication_evidence_pollable(
            canonical_or_alias,
            view,
            fixed,
            with_resolution,
        )
        .await
        .map(|output| output.map(|output| output.output))
    }

    /// Evidence-bearing core of
    /// [`Self::get_component_meta_output_via_view_with_fixed_store_view`].
    /// The public output path discards this evidence; the background
    /// component-contract publisher retains it as one opaque witness.
    pub(crate) fn get_component_meta_output_via_view_with_publication_evidence(
        &self,
        canonical_or_alias: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: &crate::resolver_store::BatchFixedView,
        with_resolution: bool,
    ) -> Result<
        Option<ComponentMetaOutputWithPublicationEvidence>,
        crate::meta_resolve::ComponentMetaFailure,
    > {
        let canonical = self.resolve_alias_or_canonical(canonical_or_alias);
        if view.is_tombstoned(canonical.as_str()) {
            return Ok(None);
        }
        // Budget context spans the warm-path materialization AND the cold
        // resolve+extract+materialize — the projection-op fuse is armed for
        // every output raise. Install-if-none so a batch / outer caller
        // keeps its context.
        let _budget_ctx_guard = self.install_request_budget_context_if_none(
            self.next_request_id(),
            canonical.as_str(),
            self.config.audit_timing_capture && self.config.audit_enabled,
        );
        let _task = verter_execution::tasks::ExecutionScope::enter(&self.task_registry);
        verter_execution::blocking::drive_pending(
            verter_execution::blocking::WaitFamily::ResolverFlight,
            verter_execution::blocking::on_heap(|| {
                self.get_component_meta_output_via_view_with_publication_evidence_pollable(
                    canonical_or_alias,
                    view,
                    fixed,
                    with_resolution,
                )
            })
            .as_mut(),
        )
    }

    /// [`Self::get_component_meta_output_via_view_with_publication_evidence`]
    /// as a pollable computation: a cold component's resolve suspends where
    /// capturing its inputs waits. It runs under its caller's request
    /// context, whose budget arms every output raise.
    pub(crate) async fn get_component_meta_output_via_view_with_publication_evidence_pollable(
        &self,
        canonical_or_alias: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: &crate::resolver_store::BatchFixedView,
        with_resolution: bool,
    ) -> Result<
        Option<ComponentMetaOutputWithPublicationEvidence>,
        crate::meta_resolve::ComponentMetaFailure,
    > {
        let canonical = self.resolve_alias_or_canonical(canonical_or_alias);
        if view.is_tombstoned(canonical.as_str()) {
            return Ok(None);
        }

        // Warm probe against the capture's proven-current overlaid view.
        if let Some((cache_key, cached_entry)) =
            self.try_component_meta_cache_entry_with_view(canonical.as_str(), view, fixed)
        {
            let cached = &cached_entry.payload;
            let overlay =
                std::sync::Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
            // SESSION-BOUND materialization context (the session-bound
            // counterpart of `HostResolverContext::from_cold_seed`, same
            // fence: the overlaid cold seed + its currentness): an
            // output-time raise that replays a producing route
            // (`ensure_indexed_ready_serve` on the owning SFC — the macro
            // hot mirror, the member-path / callable-params replays) must
            // observe the SAME session view the analysis was served under;
            // the base-bound context cannot serve an overlay-only
            // canonical, failing those raises typed. A base-passthrough
            // view falls through to the host's standard reads — identical
            // behavior for non-overlay callers.
            verter_audit::specialise!(crate::capture::installed_mode() => M, {
                let host_ctx = crate::resolver_core::SessionResolverContext::<'_, M>::from_cold_seed(
                    self,
                    view,
                    fixed.cold_seed(),
                    overlay,
                );
                let ctx: &dyn crate::resolver_core::HostRequestContext<M> = &host_ctx;
                let dispatch =
                    &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::new(ctx);
                let seed = with_resolution.then(|| {
                    crate::meta_resolve::output::ComponentMetaResolutionSeed::from_template(
                        &cached.resolution_template,
                    )
                });
                // Output-dependency tracing stays SEPARATE from any outer
                // analysis tracer scope (none is active on the warm path).
                let (output, output_read_set) = named_fact_tracer!(
                    &verter_type_engine::fact_signature_helpers::FactTracerBasisSource::from_ctx(ctx),
                    TracerScope::ComponentMetaOutput,
                    || {
                        #[cfg(test)]
                        run_warm_output_pre_materialize_hook();
                        verter_type_engine::fact_signature_helpers::observe_fact_signature(
                            &cached_entry.read_set_signature.facts,
                        );
                        crate::meta_resolve::projectors::build_component_meta_output(
                            ctx,
                            dispatch,
                            canonical.as_str(),
                            cached.analysis.0.clone(),
                            seed,
                            // A warm entry only exists when the merged term was
                            // Complete, but the claim is stated rather than
                            // assumed: the publish decision that admitted this
                            // entry gated on exactly this value.
                            crate::meta_resolve::PublishedCompleteness::from_admitted_cache_entry(
                                cached.resolution_template.completeness,
                            ),
                        )
                    }
                );
                let output = output?;
                let output_read_set = finalized_output_signature(output_read_set);
                #[cfg(test)]
                run_warm_output_pre_evidence_hook();
                let publication_evidence =
                    output_read_set.map(|output_read_set| ComponentMetaOutputPublicationEvidence {
                        final_result: crate::component_meta_result_db::AdmittedComponentMetaResult {
                            key: cache_key,
                            owner_whole_hash: cached.whole_hash,
                            entry: cached_entry.clone(),
                        },
                        output_read_set,
                    });
                return Ok(Some(ComponentMetaOutputWithPublicationEvidence {
                    output,
                    publication_evidence,
                }));
            })
        }

        if let Some(retained) =
            self.replay_component_meta_refusal_with_view(canonical.as_str(), view, fixed)
        {
            let overlay =
                std::sync::Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
            verter_audit::specialise!(crate::capture::installed_mode() => M, {
                let session_ctx = crate::resolver_core::SessionResolverContext::<'_, M>::from_cold_seed(
                    self,
                    view,
                    fixed.cold_seed(),
                    overlay,
                );
                let ctx: &dyn crate::resolver_core::HostRequestContext<M> = &session_ctx;
                let dispatch =
                    &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::new(ctx);
                let analysis = retained.recovery.analysis.0.clone();
                let signature = retained.read_set_signature.clone();
                let seed = with_resolution.then(|| {
                    crate::meta_resolve::output::ComponentMetaResolutionSeed::from_template(
                        &retained.recovery.resolution_template,
                    )
                });
                let completeness = crate::meta_resolve::PublishedCompleteness::from_retained_refusal(
                    retained.completeness,
                );
                let (output, _output_read_set) = named_fact_tracer!(
                    &verter_type_engine::fact_signature_helpers::FactTracerBasisSource::from_ctx(ctx),
                    TracerScope::ComponentMetaOutput,
                    || {
                        verter_type_engine::fact_signature_helpers::observe_fact_signature(
                            &signature.facts,
                        );
                        crate::meta_resolve::projectors::build_component_meta_output(
                            ctx,
                            dispatch,
                            canonical.as_str(),
                            analysis,
                            seed,
                            completeness,
                        )
                    }
                );
                let output = output?;
                return Ok(Some(ComponentMetaOutputWithPublicationEvidence {
                    output,
                    publication_evidence: None,
                }));
            })
        }

        // Cold: shared cold body (publishes the analysis cache entry
        // independently of the output result), then materialize under ONE
        // session-bound context derived from the SAME capture. Extraction
        // can replay macro DTO routes, so it must retain `view` just like
        // output materialization; a base-bound context cannot materialize an
        // exact declaration whose canonical exists only in the overlay.
        let validated_at_generation = self.project_type_store.current_project_generation();
        let seed_fence = ColdSeedFence::new(fixed.captured_validation_token(), fixed.is_current());
        let overlay = std::sync::Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
        verter_audit::specialise!(crate::capture::installed_mode() => M, {
            let session_ctx = crate::resolver_core::SessionResolverContext::<'_, M>::from_cold_seed(
                self,
                view,
                fixed.cold_seed(),
                overlay,
            );
            let ctx: &dyn crate::resolver_core::HostRequestContext<M> = &session_ctx;
            // The cold body suspends where capturing the owner's inputs
            // waits, so its dispatcher is one a suspended computation owns.
            let suspendable =
                verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::suspendable(
                    ctx,
                );
            let dispatch = suspendable.dispatch();
            suspendable.run(async {
                let Some(ComponentMetaColdResult {
                    resolved,
                    analysis: meta,
                    completeness,
                    admitted,
                }) = verter_execution::blocking::on_heap(|| {
                    self.component_meta_via_view_cold_pollable(
                        canonical.as_str(),
                        view,
                        fixed,
                        ctx,
                        dispatch,
                        &seed_fence,
                        validated_at_generation,
                    )
                })
                .await?
                else {
                    return Ok(None);
                };
                let seed = with_resolution.then(|| {
                    crate::meta_resolve::output::ComponentMetaResolutionSeed::from_resolved_state(&resolved)
                });
                // SEPARATE tracer scope: output-materialization dependencies never
                // fold into the analysis entry's fact signature (the cold body's
                // tracer already sealed + published above). Reuse the SAME live
                // session context that extraction used.
                let (output, output_read_set) = named_fact_tracer!(
                    &verter_type_engine::fact_signature_helpers::FactTracerBasisSource::from_ctx(ctx),
                    TracerScope::ComponentMetaOutput,
                    || {
                        if let Some(final_result) = admitted.as_ref() {
                            verter_type_engine::fact_signature_helpers::observe_fact_signature(
                                &final_result.entry.read_set_signature.facts,
                            );
                        }
                        crate::meta_resolve::projectors::build_component_meta_output(
                            ctx,
                            dispatch,
                            canonical.as_str(),
                            meta.0.clone(),
                            seed,
                            completeness,
                        )
                    }
                );
                let output = output?;
                let publication_evidence = admitted
                    .zip(finalized_output_signature(output_read_set))
                    .map(
                        |(final_result, output_read_set)| ComponentMetaOutputPublicationEvidence {
                            final_result,
                            output_read_set,
                        },
                    );
                Ok(Some(ComponentMetaOutputWithPublicationEvidence {
                    output,
                    publication_evidence,
                }))
            })
            .await
        })
    }

    /// View-aware variant of [`get_component_meta`].
    ///
    /// The supplied [`crate::session_view::SessionView`] is consulted
    /// for cache-key derivation (R17) and dep-signature revalidation
    /// (R19). This is the entry point sessions use to thread their
    /// per-overlay view into the consumer path so two sessions with
    /// conflicting overlays admit distinct multi-candidate slots in
    /// `ComponentMetaResultDb`.
    ///
    /// **Tombstone semantics.** If `view.is_tombstoned(canonical)` is
    /// `true`, the canonical is treated as deleted from the session's
    /// perspective and the call returns `None` without consulting the
    /// base host's cache. Base-only views (`HostView`,
    /// `HostViewRef`) never tombstone.
    ///
    /// An aborted computation also returns `None`: it publishes nothing.
    pub fn get_component_meta_via_view(
        &self,
        canonical_or_alias: &str,
        view: &dyn crate::session_view::SessionView,
    ) -> Option<crate::ComponentMetaDelivery> {
        // No caller-captured fixed view: the body takes its own store-view
        // reads and runs the per-call overlay pre-warm.
        self.get_component_meta_via_view_inner(canonical_or_alias, view, None)
            .ok()
            .flatten()
    }

    /// [`Self::get_component_meta_via_view`] pinned to a caller-captured
    /// [`crate::resolver_store::BatchFixedView`].
    ///
    /// The batch coordinator captures ONE fixed view (after pre-warming the
    /// overlays ONCE) and threads it into every per-job call, so the warm
    /// probe, the cold-seed extraction context, and the request executor
    /// all share that single snapshot instead of each per-job call taking
    /// its own `resolver_store_view_read()` — the O(N)→O(1) warm-batch read
    /// collapse for the analysis (struct-returning) path, matching the
    /// payload path. The caller is responsible for having run
    /// `prewarm_view_overlays` once before capturing the fixed view; this
    /// variant does NOT pre-warm per call. Promotion stays FENCED: the
    /// fixed view's captured token gates the publish.
    pub(crate) fn get_component_meta_via_view_with_fixed_store_view(
        &self,
        canonical_or_alias: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: &crate::resolver_store::BatchFixedView,
    ) -> Result<
        Option<crate::ComponentMetaDelivery>,
        verter_type_engine::semantic_query::ExecutionAbort,
    > {
        self.get_component_meta_via_view_inner(canonical_or_alias, view, Some(fixed))
    }

    fn get_component_meta_via_view_inner(
        &self,
        canonical_or_alias: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: Option<&crate::resolver_store::BatchFixedView>,
    ) -> Result<
        Option<crate::ComponentMetaDelivery>,
        verter_type_engine::semantic_query::ExecutionAbort,
    > {
        self.provenance
            .get_component_meta_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let started = component_meta_debug_enabled().then(Instant::now);
        let canonical = self.resolve_alias_or_canonical(canonical_or_alias);

        // Tombstone detection (R17): a session's overlay-Delete is the
        // explicit signal — never inferred from `source().is_none()`,
        // which fires for unloaded canonicals too.
        if view.is_tombstoned(canonical.as_str()) {
            return Ok(None);
        }

        // Overlay-priority pre-warm: thread the view through a
        // `SessionResolverContext` and pre-warm IndexedReady for the
        // owner AND every canonical the view carries an overlay for
        // (R20 multi-candidate isolation). The pre-warm publishes
        // overlay candidates under their content hashes so cross-file
        // resolver-tier reads inside the cold compute observe the
        // overlay for deps, not just the owner.
        //
        // When a caller-captured fixed view is supplied (the batch path),
        // the caller already ran this pre-warm ONCE before capturing the
        // fixed view — re-running it per job would defeat the O(1) goal AND
        // could publish overlay artifacts the captured fixed view cannot
        // observe (it was snapshotted before the per-job pre-warm). Skip it.
        //
        // The direct (non-batch) caller pre-warms, then captures its OWN
        // fixed view (AFTER the pre-warm so the capture observes the
        // pre-warmed overlay candidates): downstream, the warm probe, the
        // extraction context, the publish fence, AND the pinned resolve
        // executor all derive from ONE capture — never a per-stage fresh
        // read that a concurrent mutation could tear apart.
        let captured_fixed;
        let fixed = match fixed {
            Some(fixed) => fixed,
            None => {
                crate::host_manage::overlay_priority::prewarm_view_overlays(self, view);
                captured_fixed = self.capture_batch_fixed_view(view);
                &captured_fixed
            }
        };

        // The request exists before the warm probe. A retained refusal
        // replays its request spend only when a request is at its entry
        // state; installing after the probe drops that replay and the cold
        // producer runs again. Install-if-none, so a batch or outer context
        // keeps its own request. The same guard arms the projection-budget
        // fuse across the cold resolve and the fallthrough extract.
        let _view_budget_ctx_guard = self.install_request_budget_context_if_none(
            self.next_request_id(),
            canonical.as_str(),
            self.config.audit_timing_capture && self.config.audit_enabled,
        );

        // Try the view-aware warm cache fast path.
        if let Some(warm) =
            self.try_component_meta_cache_hit_with_view_inner(canonical.as_str(), view, fixed)
        {
            if let Some(started) = started {
                component_meta_debug(format!(
                    "get_component_meta_via_view owner={} warm-cache hit took {:?}",
                    canonical,
                    started.elapsed(),
                ));
            }
            return Ok(Some(warm));
        }

        // Cold build. The view's overlay content (when present) has
        // been pre-warmed into `FileArtifactStore` under the overlay's
        // content hash via `materialize_overlay_indexed_ready` above,
        // so resolver-tier reads through
        // [`SessionResolverContext`](crate::resolver_core::SessionResolverContext)
        // see the overlay. The view's hash is used to publish the
        // result so the cache slot is keyed under the overlay hash —
        // R20 multi-candidate isolation: two sessions with different
        // overlays admit distinct candidate slots in the resolved-
        // meta cache.
        //
        // Install `with_fact_tracer` outer scope so the materialiser
        // `observe` wiring accumulates a real `FactReadSet` that
        // becomes the candidate's `fact_dep_signature`. R24: tracer
        // installs on cold-path only; warm-hits returned above.
        //
        // Snapshot the project generation BEFORE the cold compute
        // dispatches any work. See `get_component_meta` above for the
        // race rationale — a `bump_project_generation_and_evict`
        // landing while this cold publish is in flight would otherwise
        // strand a stale-by-project-generation entry whose carrier
        // still validates on file-content terms.
        let validated_at_generation = self.project_type_store.current_project_generation();
        // Publish fence + cold-seed view from the ONE capture (batch-
        // supplied or the direct caller's own, above): its captured token +
        // currentness — the same single-snapshot the executor's promotion
        // fence gates on. The base token recheck covers any epoch /
        // generation / env / identity shift landing during this cold
        // window; the session overlay identity is fixed for the request
        // (`view` does not change mid-request), so the base token is the
        // sound recheck rail here too. A non-current capture declines
        // promotion.
        let seed_fence = ColdSeedFence {
            token: fixed.captured_validation_token(),
            current: fixed.is_current(),
        };
        let overlay = std::sync::Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
        verter_audit::specialise!(crate::capture::installed_mode() => M, {
            let session_ctx = crate::resolver_core::SessionResolverContext::<'_, M>::from_cold_seed(
                self,
                view,
                fixed.cold_seed(),
                overlay,
            );
            let ctx: &dyn crate::resolver_core::HostRequestContext<M> = &session_ctx;
            let dispatch =
                &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::new(ctx);
            let Some(cold) = self.component_meta_via_view_cold(
                canonical.as_str(),
                view,
                fixed,
                ctx,
                dispatch,
                &seed_fence,
                validated_at_generation,
            )?
            else {
                return Ok(None);
            };
            let delivery =
                crate::ComponentMetaDelivery::from_completeness(cold.analysis, cold.completeness.get());

            if let Some(started) = started {
                component_meta_debug(format!(
                    "get_component_meta_via_view owner={} cold took {:?}",
                    canonical,
                    started.elapsed(),
                ));
            }
            Ok(Some(delivery))
        })
    }

    /// The SHARED view-path cold body: resolve PINNED to the caller's
    /// captured fixed view, extract under the caller's request-bound
    /// `ctx`, and publish the analysis result to the shared cache under the
    /// caller's fence — returning BOTH the resolved state and the analysis
    /// so an output-bearing caller can materialize the envelope under the
    /// SAME still-alive `ctx` (invariant: the analysis-cache publish is
    /// INDEPENDENT of any later output-materialization outcome).
    ///
    /// `fixed` is REQUIRED: every caller derives `ctx` / `seed_fence` from
    /// ONE captured [`crate::resolver_store::BatchFixedView`] and the
    /// resolve executor pins to that same capture — an unpinned resolve
    /// here would open its own store view and could pair a fresh-view
    /// analysis with the capture-bound extraction/materialization context
    /// (the torn-result race).
    pub(crate) fn component_meta_via_view_cold<M: verter_audit::observe::ObserveExec>(
        &self,
        canonical: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: &crate::resolver_store::BatchFixedView,
        ctx: &dyn crate::resolver_core::HostRequestContext<M>,
        dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
            '_,
            crate::resolver_core::HostCapabilities<M>,
        >,
        seed_fence: &ColdSeedFence,
        validated_at_generation: u64,
    ) -> Result<Option<ComponentMetaColdResult>, verter_type_engine::semantic_query::ExecutionAbort>
    {
        let _task = verter_execution::tasks::ExecutionScope::enter(&self.task_registry);
        verter_execution::blocking::drive_pending(
            verter_execution::blocking::WaitFamily::ResolverFlight,
            verter_execution::blocking::on_heap(|| {
                self.component_meta_via_view_cold_pollable(
                    canonical,
                    view,
                    fixed,
                    ctx,
                    dispatch,
                    seed_fence,
                    validated_at_generation,
                )
            })
            .as_mut(),
        )
    }

    /// [`Self::component_meta_via_view_cold`] as a pollable computation: the
    /// resolve suspends where capturing the owner's inputs waits, and the
    /// compute keeps its trace across that suspension.
    pub(crate) async fn component_meta_via_view_cold_pollable<
        M: verter_audit::observe::ObserveExec,
    >(
        &self,
        canonical: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: &crate::resolver_store::BatchFixedView,
        ctx: &dyn crate::resolver_core::HostRequestContext<M>,
        dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
            '_,
            crate::resolver_core::HostCapabilities<M>,
        >,
        seed_fence: &ColdSeedFence,
        validated_at_generation: u64,
    ) -> Result<Option<ComponentMetaColdResult>, verter_type_engine::semantic_query::ExecutionAbort>
    {
        #[cfg(test)]
        run_cold_body_pre_resolve_hook();
        // Pin the request executor to the caller's fixed view (FENCED), so
        // the resolve shares the capture's snapshot rather than re-reading.
        let (executor_view, executor_fp) = fixed.executor_fixed_view();
        let executor_fixed = Some((executor_view, executor_fp, fixed.is_current()));
        let results = crate::component_meta_result_admission::ComponentMetaResultPublish::new(
            dispatch,
            self.project_type_store().component_meta_results(),
        );
        let refusal_query = &dispatch.component_meta_refusal_query(canonical);
        let results = &results;
        // The compute and its resolve are built on the heap: a cold compute
        // nests deep, and a synchronous caller drives it on its own stack.
        let ((resolved_opt, meta_opt), admitted) = verter_execution::blocking::on_heap(move || {
            results.compute_and_admit_with_entry_pollable(
                canonical,
                "view-aware path",
                async move {
                    let resolve = verter_execution::blocking::on_heap(move || {
                        self.resolve_component_meta_with_view_and_fixed_admission_pollable(
                            canonical,
                            verter_type_engine::semantic_query::ProjectionMode::Expanded,
                            view,
                            executor_fixed,
                        )
                    });
                    let (mut resolved, admission) = match resolve.await {
                        Some(pair) => pair,
                        None => return (None, None),
                    };
                    let extract = extract_component_meta_from_resolved(
                        self, canonical, &resolved, true, // include_fallthrough
                        ctx, dispatch,
                    );
                    self.merge_extraction_facts_into_admitted_resolved_meta(
                        canonical,
                        verter_type_engine::semantic_query::ProjectionMode::Expanded,
                        view.fingerprint(),
                        &mut resolved,
                        extract.fallthrough_fact_versions.as_deref(),
                        admission.as_ref(),
                    );
                    (
                        Some(resolved),
                        Some((
                            crate::component_meta_cached_result::shared_component_meta_analysis(
                                extract.analysis,
                            ),
                            extract.completeness,
                        )),
                    )
                },
                move |computed, evidence| {
                    let (Some(resolved), Some((meta, extract_completeness))) = computed else {
                        return crate::component_meta_result_db::ComponentMetaPublishDecision::no_value(
                        );
                    };
                    let final_completeness = resolved.completeness.merge(*extract_completeness);
                    let admission = dispatch.component_meta_admission_proof(refusal_query, evidence);
                    self.component_meta_publish_decision_with_view(
                        canonical,
                        view,
                        resolved,
                        meta.clone(),
                        validated_at_generation,
                        seed_fence,
                        final_completeness,
                        refusal_query,
                        admission,
                    )
                },
            )
        })
        .await;
        let (Some(resolved), Some((meta, extract_completeness))) = (resolved_opt, meta_opt) else {
            return absent_unless_aborted(ctx);
        };
        // The SAME merged signal the publish decision above gated on. Returning
        // the resolve term alone here is what let an output-bearing caller
        // serialize a wire payload as complete while this very compute refused
        // to warm it.
        let completeness = crate::meta_resolve::PublishedCompleteness::merged(
            resolved.completeness,
            extract_completeness,
        );
        // An aborted computation publishes nothing (its partial result was
        // never admitted either).
        if let Some(abort) =
            verter_type_engine::semantic_query::ExecutionAbort::observed_in(completeness.get())
        {
            return Err(abort);
        }
        // The caller-visible resolution carries the same merged status the
        // refusal ledger sealed. Leaving the resolve-only completeness here
        // made a replay report the extract's reasons and the first delivery
        // report a narrower set. `synthesis_should_suppress` stays the
        // resolve-phase flag: a fallthrough trip that lands only in the
        // extract must not flip it, or a clean no-macro resolve looks like
        // a synthesis failure.
        let mut resolved = resolved;
        resolved.completeness = completeness.get();
        Ok(Some(ComponentMetaColdResult {
            resolved,
            analysis: meta,
            completeness,
            admitted,
        }))
    }

    /// Canonical builder for the
    /// [`crate::component_meta_result_db::ComponentMetaResultKey`] slot
    /// key. Every warm-lookup and cold-publish site MUST route through
    /// this one builder so the R21 split env axes are sourced identically
    /// on both sides — the env hashes
    /// (`host_view_env_hashes_for(canonical)`) and
    /// `host_view_project_identity_for(canonical)` are view-independent
    /// (they key on the owning project, not file content), so a lookup
    /// and the publish that warmed it compute the same key and a
    /// content-unchanged owner warm-hits. The owner content version stays
    /// the value-side candidate discriminant (NOT a key field, R6).
    pub(crate) fn component_meta_result_key(
        &self,
        canonical: &str,
        options: &ComponentMetaOptions,
    ) -> crate::component_meta_result_db::ComponentMetaResultKey {
        let env = self.host_view_env_hashes_for(canonical);
        crate::component_meta_result_db::ComponentMetaResultKey {
            owner_canonical: Arc::from(canonical),
            options_fingerprint: component_meta_options_fingerprint(options),
            project_identity: self.host_view_project_identity_for(canonical),
            parse_env_hash: env.parse_env_hash,
            resolve_env_hash: env.resolve_env_hash,
            type_env_hash: env.type_env_hash,
            lib_env_hash: env.lib_env_hash,
        }
    }

    /// Refusal identity for `canonical` on this dispatch.
    ///
    /// A probe that runs before a request context exists uses the host cap
    /// (zero means the legacy 2000), an empty paid set, and a zero context.
    /// That is the identity a fresh cold demand seals after the context is
    /// installed.
    fn component_meta_refusal_query<M: verter_audit::observe::ObserveExec>(
        &self,
        dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
            '_,
            crate::resolver_core::HostCapabilities<M>,
        >,
        canonical: &str,
    ) -> crate::component_meta_result_db::ComponentMetaRefusalQuery {
        let mut query = dispatch.component_meta_refusal_query(canonical);
        if verter_type_engine::request_context::current_request_context().is_none() {
            let cap = self.config.projection_op_budget;
            query.profile.request_operations = if cap == 0 { 2000 } else { cap };
            query.entry_allowance = 0;
            query.context = 0;
            query.entered_isolated = true;
        }
        query
    }

    /// Retained refusal for a view-aware probe. A missing current view is a
    /// miss the success probe already counted.
    pub(crate) fn replay_component_meta_refusal_with_view(
        &self,
        canonical: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: &crate::resolver_store::BatchFixedView,
    ) -> Option<
        crate::component_meta_result_db::ComponentMetaRetainedRefusal<
            crate::component_meta_cached_result::CachedComponentMetaResult,
        >,
    > {
        if view.is_tombstoned(canonical) {
            return None;
        }
        let owner_whole_hash = view.content_hash_for(canonical).or_else(|| {
            self.shallow_file_state(canonical)
                .map(|state| state.whole_hash)
        })?;
        let key = self.component_meta_result_key(canonical, &ComponentMetaOptions::default());
        let current_view = fixed.current_view()?;
        let overlay = std::sync::Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
        verter_audit::specialise!(crate::capture::installed_mode() => M, {
            let ctx =
                crate::resolver_core::HostResolverContext::<'_, M>::from_current_in(self, current_view, overlay);
            let dispatch =
                verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::new(&ctx);
            let query = self.component_meta_refusal_query(&dispatch, canonical);
            crate::component_meta_result_admission::ComponentMetaResultRead::new(
                &dispatch,
                self.project_type_store().component_meta_results(),
                self.provenance(),
            )
            .replay_refusal(&key, owner_whole_hash, &query)
        })
    }

    /// Look up the project-global final-result cache for the
    /// owner and return the warm payload only when its recorded fact
    /// signature revalidates against the live store view. Returns
    /// `None` on any miss, stale entry, or missing shallow state.
    fn try_component_meta_cache_hit(
        &self,
        canonical: &str,
    ) -> Option<crate::ComponentMetaDelivery> {
        let shallow = self.shallow_file_state(canonical)?;
        let owner_whole_hash = shallow.whole_hash;
        let key = self.component_meta_result_key(canonical, &ComponentMetaOptions::default());
        // Fact-precise validation is the sole cache oracle:
        // `ComponentMetaResultDb::get_with_view` validates the entry's
        // `read_set_signature.facts` against the live `HostStoreView`
        // and counts a warm hit only when validation passes and the
        // value is returned. The DB stores
        // `CachedComponentMetaResult { analysis, resolution_template, ... }`
        // so the with_resolution path can rehydrate without re-running
        // the cold resolver; the plain `get_component_meta` warm path
        // returns only the analysis projection.
        //
        // The warm validator accepts ONLY a `CurrentHostStoreView`: a
        // known-stale `StoreViewRead::ReturnOnly` (the manager could not
        // prove the snapshot current under sustained churn) is a cache
        // MISS — accounting it as one and returning `None` falls the caller
        // to the cold recompute path, which never false-validates a
        // superseded entry against an already-mutated dependency.
        let Some(current_view) = self.resolver_store_view_read().current() else {
            crate::component_meta_result_admission::record_component_meta_result_miss(
                self.provenance(),
            );
            return None;
        };
        let overlay = std::sync::Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
        verter_audit::specialise!(crate::capture::installed_mode() => M, {
            let ctx =
                crate::resolver_core::HostResolverContext::<'_, M>::from_current_in(self, &current_view, overlay);
            let dispatch =
                verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::new(&ctx);
            let read = crate::component_meta_result_admission::ComponentMetaResultRead::new(
                &dispatch,
                self.project_type_store().component_meta_results(),
                self.provenance(),
            );
            if let Some(entry) = read.peek(&key, owner_whole_hash) {
                return Some(crate::ComponentMetaDelivery::complete(
                    entry.payload.analysis.clone(),
                ));
            }
            let query = self.component_meta_refusal_query(&dispatch, canonical);
            read.replay_refusal(&key, owner_whole_hash, &query)
                .map(|retained| {
                    crate::ComponentMetaDelivery::refusal(
                        retained.recovery.analysis.clone(),
                        retained.status,
                    )
                })
        })
    }

    /// View-aware warm-cache fast path for component-meta queries.
    ///
    /// Like [`try_component_meta_cache_hit`] but derives the owner
    /// content version (the candidate DISCRIMINANT — NOT the cache key,
    /// which is the content-free [`crate::component_meta_result_db::ComponentMetaResultKey`])
    /// from `view.content_hash_for(canonical)` instead of the base
    /// host's `shallow_file_state(canonical).whole_hash`. This is the
    /// R17 + R18 wiring: sessions construct an
    /// [`crate::session_view::SessionView`] over their overlay state
    /// and the consumer path consults it for the candidate discriminant,
    /// so two sessions with conflicting overlays admit distinct
    /// CANDIDATES in ONE content-free slot of the multi-candidate
    /// substrate.
    ///
    /// The `view.content_hash_for(canonical)` lookup increments
    /// `provenance.view_aware_cache_key_lookups`. A `None` return
    /// from the view falls through to the base host's
    /// `shallow_file_state` — but the increment fires either way so
    /// callers observe that the consumer path consulted the view.
    /// View-aware warm-cache probe against a caller-captured fixed view.
    ///
    /// The warm probe validates against the fixed view's PROVEN-CURRENT
    /// overlaid snapshot instead of taking a fresh
    /// `resolver_store_view_read()` — the per-job read elimination for the
    /// analysis path (the direct, non-batch caller captures its own fixed
    /// view once per call). A fixed view whose capture was non-current
    /// (`current_view() == None`) misses to cold, exactly as a fresh
    /// non-current read would.
    fn try_component_meta_cache_hit_with_view_inner(
        &self,
        canonical: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: &crate::resolver_store::BatchFixedView,
    ) -> Option<crate::ComponentMetaDelivery> {
        if let Some((_, entry)) =
            self.try_component_meta_cache_entry_with_view(canonical, view, fixed)
        {
            return Some(crate::ComponentMetaDelivery::complete(
                entry.payload.analysis.clone(),
            ));
        }
        self.replay_component_meta_refusal_with_view(canonical, view, fixed)
            .map(|retained| {
                crate::ComponentMetaDelivery::refusal(
                    retained.recovery.analysis.clone(),
                    retained.status,
                )
            })
    }

    /// Entry-returning core of the view-aware warm probe: the exact key that
    /// was validated plus the FULL cached payload (analysis + resolution
    /// template), for consumers that need more than the analysis projection
    /// (the output-bearing entries seed their resolution sidecar from the
    /// cached template without a rehydrate). Validation semantics identical to
    /// [`Self::try_component_meta_cache_hit_with_view_inner`].
    fn try_component_meta_cache_entry_with_view(
        &self,
        canonical: &str,
        view: &dyn crate::session_view::SessionView,
        fixed: &crate::resolver_store::BatchFixedView,
    ) -> Option<(
        crate::component_meta_result_db::ComponentMetaResultKey,
        std::sync::Arc<
            crate::component_meta_result_db::ComponentMetaResultEntry<
                crate::component_meta_cached_result::CachedComponentMetaResult,
            >,
        >,
    )> {
        // Owner-canonical tombstone short-circuit: a canonical the
        // session deleted has no meaningful component-meta result and
        // must NOT collapse onto a base cache slot. `content_hash_for`
        // returns `None` for a tombstone, but the `or_else` fallback
        // below would then derive an `owner_whole_hash` from the base
        // host's `shallow_file_state` (still reporting pre-delete
        // content — a session delete is an overlay, it never mutates
        // the base host), keying the warm lookup at the base slot.
        // Reject before the fallback. The sole caller
        // (`get_component_meta_via_view`) already guards the owner
        // tombstone; this is defence-in-depth so the method honours
        // its own contract independent of the caller.
        if view.is_tombstoned(canonical) {
            return None;
        }
        self.provenance
            .view_aware_cache_key_lookups
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let owner_whole_hash = view.content_hash_for(canonical).or_else(|| {
            // View did not know about the canonical — fall back to
            // the base host's shallow file state. This branch covers
            // canonicals the session never touched.
            self.shallow_file_state(canonical).map(|s| s.whole_hash)
        })?;
        let key = self.component_meta_result_key(canonical, &ComponentMetaOptions::default());
        // Fact-precise validation is the sole cache oracle:
        // `ComponentMetaResultDb::get_with_view` validates the entry's
        // `read_set_signature.facts` against the resolver-tier
        // `HostStoreView` and counts a warm hit only when validation
        // passes and the value is returned.
        //
        // The validation view is OVERLAY-AWARE so a candidate whose
        // cross-file dep facts are pinned to BASE content is rejected
        // when the session overlays or tombstones a dep — the
        // overlay-aware per-canonical snapshots re-root parse /
        // derived-fact validators at the session's CURRENT content
        // identity. Without the overlay, a session that mutates a
        // dependency of an owner whose own whole-hash is unchanged
        // would return the stale base candidate.
        //
        // Currentness is preserved across the overlay (Q4): the overlay
        // re-roots per-canonical snapshots on a base view the manager
        // already proved current, so the overlaid view is current too. A
        // non-current base never reaches the overlay — the `current()`
        // miss-to-cold runs FIRST, so the overlay can never LAUNDER a
        // `ReturnOnly` base into a validating view.
        // The proven-current OVERLAY-AWARE view for validation. The capture
        // (`fixed.current_view()`) is ALREADY overlaid once by
        // `capture_batch_fixed_view` and shared across jobs, so it is used
        // directly with NO per-job copy-on-write (re-applying the overlay per
        // job was the O(N²) regression); the direct non-batch caller
        // captures its own fixed view once per call, so the same single-COW
        // discipline holds there. A non-current capture exposes no current
        // view and misses to cold, so the overlay can never LAUNDER a
        // non-current base into a validating view (the `current()` miss runs
        // FIRST).
        let current_view = match fixed.current_view() {
            Some(current) => current,
            None => {
                crate::component_meta_result_admission::record_component_meta_result_miss(
                    self.provenance(),
                );
                return None;
            }
        };
        {
            let overlay =
                std::sync::Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
            verter_audit::specialise!(crate::capture::installed_mode() => M, {
                let ctx = crate::resolver_core::HostResolverContext::<'_, M>::from_current_in(
                    self,
                    current_view,
                    overlay,
                );
                let dispatch =
                    verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::new(&ctx);
                crate::component_meta_result_admission::ComponentMetaResultRead::new(
                    &dispatch,
                    self.project_type_store().component_meta_results(),
                    self.provenance(),
                )
                .peek(&key, owner_whole_hash)
            })
        }
        .map(|entry| (key, entry))
    }

    /// Publish-fence token recheck.
    ///
    /// Returns `true` iff promotion is admissible, gating on TWO
    /// conditions:
    ///
    /// 1. **Seed currentness.** `seed.current` is the
    ///    [`crate::resolver_store::StoreViewRead`] currentness of the view
    ///    the cold compute actually ran under. A non-current
    ///    (`StoreViewRead::ReturnOnly`) seed means the manager could not
    ///    prove the snapshot current under sustained churn; its result is
    ///    return-only and MUST NOT warm the shared cache regardless of the
    ///    token recheck.
    /// 2. **No mid-flight external supersession.** `seed.token` is the
    ///    validation token DERIVED FROM the seed view itself
    ///    ([`crate::resolver_store::HostStoreView::validation_token`]) —
    ///    not a separately-sampled live token — so the fence rechecks the
    ///    exact snapshot the compute used. If an external content /
    ///    project / env / identity / overlay mutation landed mid-flight
    ///    the live token now externally supersedes it and the result is
    ///    return-only.
    ///
    /// The EXTERNAL-supersession check deliberately excludes the additive
    /// artifact / load generations: the cold compute
    /// legitimately publishes `IndexedReady` artifacts and loads
    /// its deps as its OWN work, so folding those would self-fence
    /// promotion. The `validated_at_generation` gate is a subset of this
    /// token; the token recheck additionally covers `store_view_epoch` +
    /// env + identity.
    ///
    /// On any decline the result is still returned to the caller (the
    /// promotion alone is dropped).
    fn validation_token_still_live(
        &self,
        seed: &ColdSeedFence,
        canonical: &str,
        path_label: &str,
    ) -> bool {
        // Test-only: force the fence to observe a superseded token once,
        // exercising the skip branch deterministically without a racing
        // mid-flight mutation.
        #[cfg(test)]
        if PUBLISH_FENCE_FORCE_SUPERSEDE.with(|c| {
            if c.get() {
                c.set(false);
                true
            } else {
                false
            }
        }) {
            return false;
        }
        // A non-current seed is never promotable: the manager could not
        // prove the snapshot the compute ran under was current, so the
        // result is return-only by the StoreViewRead contract — it must
        // not warm the shared cache even if the external token happens to
        // still match.
        if !seed.current {
            tracing::debug!(
                target: "verter::audit::record",
                file = %canonical,
                path = %path_label,
                "skipping component-meta cache promotion: cold compute seeded by a non-current store view",
            );
            return false;
        }
        // EXTERNAL-supersession check only — see the doc above for the
        // excluded additive dimensions. The token is the one derived from
        // the seed view, so this compares the exact snapshot the compute
        // used against the live host.
        if !seed
            .token
            .externally_superseded_by(&self.current_validation_token())
        {
            return true;
        }
        tracing::debug!(
            target: "verter::audit::record",
            file = %canonical,
            path = %path_label,
            "skipping component-meta cache promotion: validation token superseded mid-flight",
        );
        false
    }

    /// Seal a cold producer's tracer and run `publish` only when the
    /// result is admissible to the shared cache — the single admission
    /// decision point for the three component-meta cold producers.
    ///
    /// Two by-value refusals, consistent with every other admission
    /// point:
    ///
    /// - **Fenced serve.** A traced compute that consumed a FENCED
    ///   (ReturnOnly, `store_published == false`) `IndexedReady` serve
    ///   derived its payload from a superseded artifact while its fact
    ///   stamps are read from the LIVE state — an entry the read-side
    ///   fact rail cannot reject. The seed-fence token recheck inside
    ///   the publish only covers mutations landing AFTER the seed
    ///   capture; this consult refuses on the serve's own publication
    ///   status even when the token still matches.
    ///
    /// On a refusal the producer still returns the freshly
    /// computed value to its caller (return-only semantics) — only the
    /// cache publish is skipped.
    /// Publish the cold-build result into the project-global
    /// final-result cache, keyed under the view's content hash for the
    /// owner.
    ///
    /// Mirror of [`publish_component_meta_cache_entry`] that consults
    /// the supplied [`crate::session_view::SessionView`] for the
    /// owner's content hash so sessions with conflicting overlays
    /// admit distinct multi-candidate slots. Falls through to the
    /// base host's `shallow_file_state` if the view does not know
    /// about the canonical.
    fn component_meta_publish_decision_with_view(
        &self,
        canonical: &str,
        view: &dyn crate::session_view::SessionView,
        resolved: &crate::meta_resolve::ResolvedComponentMetaState,
        meta: crate::component_meta_cached_result::SharedComponentMetaAnalysis,
        validated_at_generation: u64,
        seed_fence: &ColdSeedFence,
        final_completeness: verter_type_engine::semantic_query::ResultCompleteness,
        refusal_query: &crate::component_meta_result_db::ComponentMetaRefusalQuery,
        admission: crate::component_meta_result_db::FinalComponentAdmissionProof,
    ) -> crate::component_meta_result_db::ComponentMetaPublishDecision<
        crate::component_meta_cached_result::CachedComponentMetaResult,
    > {
        // Successful admission stays complete-only. An eligible refusal
        // (certified divergence, this operation profile, or an isolated
        // root) is retained with its original status. Every other partial,
        // including a missing input or an abort, stays return-only.
        let refusal_class = match component_meta_refusal_gate(final_completeness, admission) {
            ComponentMetaRefusalGate::Publish => None,
            ComponentMetaRefusalGate::Retain(class) => Some(class),
            ComponentMetaRefusalGate::Ineligible => {
                #[cfg(feature = "semantic-observe")]
                tracing::debug!(
                    target: "verter::audit::record",
                    file = %canonical,
                    "skipping component-meta cache promotion (view-aware path): partial result is not an eligible refusal",
                );
                return crate::component_meta_result_db::ComponentMetaPublishDecision::return_only(
                    verter_audit::NonAdmissionReason::PartialResult,
                );
            }
        };
        // Publish fence: a superseded or non-current snapshot never warms
        // the shared cache.
        if !self.validation_token_still_live(seed_fence, canonical, "view-aware path") {
            return crate::component_meta_result_db::ComponentMetaPublishDecision::return_only(
                verter_audit::NonAdmissionReason::GenerationSuperseded,
            );
        }
        let Some(whole_hash) = view
            .content_hash_for(canonical)
            .or_else(|| self.shallow_file_state(canonical).map(|s| s.whole_hash))
        else {
            return crate::component_meta_result_db::ComponentMetaPublishDecision::return_only(
                verter_audit::NonAdmissionReason::UnresolvedProvenance,
            );
        };
        let key = self.component_meta_result_key(canonical, &ComponentMetaOptions::default());
        let resolution_template =
            crate::component_meta_cached_result::ResolutionTemplate::from_resolved_state(resolved);
        let cached = crate::component_meta_cached_result::CachedComponentMetaResult {
            analysis: meta,
            resolution_template,
            canonical_id: Arc::from(canonical),
            whole_hash,
        };
        publish_or_retain_component_meta(
            refusal_class,
            key,
            whole_hash,
            cached,
            validated_at_generation,
            final_completeness,
            refusal_query,
        )
    }

    /// Publish the cold-build result into the project-global
    /// final-result cache. The recorded fact signature carries every
    /// transitive file fact the resolver observed while producing the
    /// result. A later lookup revalidates the full fact signature
    /// against the live store view so an edit to *any* file the
    /// resolver touched invalidates the cached payload — not just edits
    /// to the owner itself.
    ///
    /// **Suppression gate.** When graph-native slot-binding synthesis
    /// observed a fatal `QueryError` (`BudgetExceeded`,
    /// `UnstableState`, walker `cache_suppress`),
    /// `resolved.synthesis_should_suppress` is `true` and the
    /// final-result cache write is skipped. Subsequent requests
    /// cold-recompute. The synthesis output remains available to the
    /// caller so partial diagnostics still surface — only the cache
    /// promotion is gated.
    pub(super) fn component_meta_publish_decision(
        &self,
        canonical: &str,
        resolved: &crate::meta_resolve::ResolvedComponentMetaState,
        meta: crate::component_meta_cached_result::SharedComponentMetaAnalysis,
        validated_at_generation: u64,
        seed_fence: &ColdSeedFence,
        final_completeness: verter_type_engine::semantic_query::ResultCompleteness,
        refusal_query: &crate::component_meta_result_db::ComponentMetaRefusalQuery,
        admission: crate::component_meta_result_db::FinalComponentAdmissionProof,
    ) -> crate::component_meta_result_db::ComponentMetaPublishDecision<
        crate::component_meta_cached_result::CachedComponentMetaResult,
    > {
        // Same classification as the view-aware decision: complete facts
        // publish, eligible refusals are retained, and every other partial
        // stays return-only.
        let refusal_class = match component_meta_refusal_gate(final_completeness, admission) {
            ComponentMetaRefusalGate::Publish => None,
            ComponentMetaRefusalGate::Retain(class) => Some(class),
            ComponentMetaRefusalGate::Ineligible => {
                #[cfg(feature = "semantic-observe")]
                tracing::debug!(
                    target: "verter::audit::record",
                    file = %canonical,
                    "skipping component-meta cache promotion: partial result is not an eligible refusal",
                );
                return crate::component_meta_result_db::ComponentMetaPublishDecision::return_only(
                    verter_audit::NonAdmissionReason::PartialResult,
                );
            }
        };
        // Publish fence: recheck the seed view's validation token against
        // the live host immediately before promotion, AND decline a
        // non-current seed. A token mismatch means the snapshot the cold
        // compute ran under was superseded mid-flight (epoch / generation
        // / env / identity changed); a non-current seed means the manager
        // never proved the snapshot current. Either skips the promotion so
        // a torn-from-a-stale-or-unprovable-snapshot result never warms
        // the shared cache. The result is still returned to the caller
        // (return-only semantics).
        if !self.validation_token_still_live(seed_fence, canonical, "base path") {
            return crate::component_meta_result_db::ComponentMetaPublishDecision::return_only(
                verter_audit::NonAdmissionReason::GenerationSuperseded,
            );
        }
        let Some(shallow) = self.shallow_file_state(canonical) else {
            return crate::component_meta_result_db::ComponentMetaPublishDecision::return_only(
                verter_audit::NonAdmissionReason::UnresolvedProvenance,
            );
        };
        let whole_hash = shallow.whole_hash;
        let key = self.component_meta_result_key(canonical, &ComponentMetaOptions::default());
        let resolution_template =
            crate::component_meta_cached_result::ResolutionTemplate::from_resolved_state(resolved);
        let cached = crate::component_meta_cached_result::CachedComponentMetaResult {
            analysis: meta,
            resolution_template,
            canonical_id: Arc::from(canonical),
            whole_hash,
        };
        publish_or_retain_component_meta(
            refusal_class,
            key,
            whole_hash,
            cached,
            validated_at_generation,
            final_completeness,
            refusal_query,
        )
    }

    /// Monotonic request-id generator — the host's only request-id
    /// authority, so every record in its audit store is keyed in one id
    /// space. Starts at 1; zero is reserved for "not populated" (see
    /// `ResolvedComponentMetaState::request_id`).
    pub(crate) fn next_request_id(&self) -> u64 {
        use std::sync::atomic::Ordering;
        self.request_id_counter.fetch_add(1, Ordering::Relaxed) + 1
    }
}

#[cfg(test)]
#[path = "component_meta_entry_tests.rs"]
mod component_meta_entry_tests;

#[cfg(test)]
#[path = "component_meta_entry_depth_tests.rs"]
mod component_meta_entry_depth_tests;

/// Classification shared by the view-aware and base publish decisions.
/// The debug line stays at each caller: the two messages differ.
enum ComponentMetaRefusalGate {
    Publish,
    Retain(crate::component_meta_result_db::ComponentMetaRefusalClass),
    Ineligible,
}

fn component_meta_refusal_gate(
    final_completeness: verter_type_engine::semantic_query::ResultCompleteness,
    admission: crate::component_meta_result_db::FinalComponentAdmissionProof,
) -> ComponentMetaRefusalGate {
    if !final_completeness.is_partial() {
        return ComponentMetaRefusalGate::Publish;
    }
    match crate::component_meta_result_db::classify_final_component_retention(
        final_completeness,
        admission,
    ) {
        crate::component_meta_result_db::FinalComponentRetention::Retain(class) => {
            ComponentMetaRefusalGate::Retain(class)
        }
        crate::component_meta_result_db::FinalComponentRetention::Complete
        | crate::component_meta_result_db::FinalComponentRetention::NotAdmitted => {
            ComponentMetaRefusalGate::Ineligible
        }
    }
}

fn publish_or_retain_component_meta(
    refusal_class: Option<crate::component_meta_result_db::ComponentMetaRefusalClass>,
    key: crate::component_meta_result_db::ComponentMetaResultKey,
    whole_hash: verter_session_query::analysis::types::Hash16,
    cached: crate::component_meta_cached_result::CachedComponentMetaResult,
    validated_at_generation: u64,
    final_completeness: verter_type_engine::semantic_query::ResultCompleteness,
    refusal_query: &crate::component_meta_result_db::ComponentMetaRefusalQuery,
) -> crate::component_meta_result_db::ComponentMetaPublishDecision<
    crate::component_meta_cached_result::CachedComponentMetaResult,
> {
    if let Some(class) = refusal_class {
        let Some(status) = crate::component_meta_result_db::final_component_refusal_status(
            final_completeness.reasons(),
        ) else {
            return crate::component_meta_result_db::ComponentMetaPublishDecision::return_only(
                verter_audit::NonAdmissionReason::PartialResult,
            );
        };
        return crate::component_meta_result_db::ComponentMetaPublishDecision::retain_refusal(
            key,
            whole_hash,
            crate::component_meta_result_db::refusal_identity_for(class, refusal_query),
            status,
            final_completeness,
            std::sync::Arc::new(cached),
            validated_at_generation,
        );
    }
    crate::component_meta_result_db::ComponentMetaPublishDecision::publish(
        key,
        whole_hash,
        std::sync::Arc::new(cached),
        validated_at_generation,
    )
}

/// A cold computation that produced no value: absent, unless its request was
/// cancelled, in which case the missing value is the abort and nothing is
/// published.
pub(super) fn absent_unless_aborted<T, M: verter_audit::observe::ObserveExec>(
    ctx: &dyn verter_type_engine::resolver_core::resolver_context::ResolverContext<
        crate::resolver_core::HostCapabilities<M>,
    >,
) -> Result<Option<T>, verter_type_engine::semantic_query::ExecutionAbort> {
    if ctx.request_flags().is_cancelled() {
        Err(verter_type_engine::semantic_query::ExecutionAbort::Cancelled)
    } else {
        Ok(None)
    }
}
