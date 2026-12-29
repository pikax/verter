#![deny(missing_docs)]
//! The Svelte resolution leg — the executor-private resolver for one Svelte
//! source family.
//!
//! [`resolve_svelte_surface`] is the executor's `PlannedDemand::SvelteSurface`
//! arm. It READS the owner's typed Svelte facts
//! ([`SvelteScriptFacts`](verter_semantic::analysis::framework_facts::svelte::SvelteScriptFacts))
//! — the SAME parse-domain inventory the synth consumed, provenance-validated —
//! and dispatches the captured `TypeExpr`(s) through the ONE shared resolver
//! (`navigate_param_to_object_surface` → `lower_type_expr_in_scope_with_context`
//! in `Navigate` + `project_shallow_surface_from_base(… published(Shallow))`),
//! then folds the result into a SINGLE-SOURCE [`MacroSurfaceDtos`] bundle. It is
//! NOT a second resolver: every type read routes through the borrowed request facade.
//!
//! The legacy `<slot>` inventory ([`SvelteSurfaceSource::LegacySlotInventory`])
//! is the only source read from the typed parse CARRIER (the `<slot>` elements
//! live in template markup, not the script) — a structural walk over the typed
//! [`ParsedSvelte`](verter_compiler::svelte::ParsedSvelte) template tree, NEVER a
//! source-text scan.

use std::sync::Arc;

use verter_compiler::svelte::parser::template_ast::{
    SvelteAttributeKind, SvelteElementKind, SvelteNode,
};
use verter_semantic::analysis::framework_facts::svelte::{
    ExactSveltePropsCalls, SvelteInstanceExport, SvelteLegacyProp, SvelteScriptFacts,
};
use verter_session_query::analysis::types::{
    AnalyzedMacroKind, AnalyzedPropField, AnalyzedSlotField, AnalyzedSlotFieldBinding,
    TypeResolutionSource,
};
use verter_type_engine::fact_signature_helpers::ReadSetSignatureExt as _;
use verter_type_expr::facts::SvelteSnippetImportFact;
use verter_type_expr::locators::AuthoredTypePayloadRef;
use verter_type_expr::{
    PublicationPolicy, ResolutionExactness, ResolutionProvenance, TypeExpr, TypePublication,
    UnknownValue,
};

use verter_protocol::typeinfo::graph::FrameworkSurfaceKind;

use crate::framework::script_facts::ScriptFactEvidence;
use crate::framework::surface_store::{FullKey, StoredSurfaceDto};
use crate::output_sinks::OutputProjector;
use crate::typeinfo::framework_surface::resolved_surface_access::ResolvedSurfaceAccess;
use crate::typeinfo::framework_surface::results::{
    resolved_emit_payload_publication, EmitsSurface, MacroSurfaceDtos, ModelBinding, ModelSurface,
    PropsSurface, ResolvedEmitOccurrence, ResolvedMacroPayload, ResolvedOutcome,
};
use crate::typeinfo::framework_surface::svelte_callable_role::classify_svelte_callable_role;
use crate::typeinfo::framework_surface::vue_exec::{
    emits_from_typeinfo_surface, navigate_param_to_object_surface, props_from_typeinfo_surface,
    VueMacroSurface,
};
use crate::typeinfo::framework_surface::{SvelteSurfaceKey, SvelteSurfaceSource};
use crate::typeinfo::surface::{TypeInfoSurface, TypeInfoSurfaceEntry};
use crate::typeinfo::surface_resolution::{adopt_surface, adopt_surface_claim};
use crate::typeinfo::types::TypeInfoQueryLevel;
use verter_type_engine::project_semantic_dispatch::callable_view::{
    CallableNodeView, PositionalParamNode,
};
use verter_type_engine::resolver_core::ResolverContext;
use verter_type_engine::semantic_query::{
    DisplayNeeds, PartialReasonSet, ProjectionMode, ProjectionReductionContext, QueryResult,
    ScopeId, SemanticNodeData, SemanticNodeId, SemanticQueryValue, ValueRootKey,
};
use verter_type_engine::semantic_query_memo::SemanticGraphStore;

crate::output_sinks::define_output_capability! {
    /// The Svelte framework-surface executor's output-sink capability: the
    /// Svelte resolution leg here holds this to materialize a graph node into
    /// a sealed output carrier and unwrap it. Its constructor is visible ONLY
    /// within `crate::typeinfo::framework_surface::svelte_exec` — NOT the
    /// whole `typeinfo` subtree — so no `typeinfo` sibling can mint it
    /// (planted `TypeinfoSvelteSurfaceOutputCap::new` outside this leaf is
    /// `E0624`).
    pub(crate) struct TypeinfoSvelteSurfaceOutputCap;
    mint: pub(in crate::typeinfo::framework_surface::svelte_exec)
}

/// The wire framework-surface kind a Svelte source family's DTO bundle is keyed
/// under in the surface store (the store column matches the wire kind the bundle
/// contributes to). The two SLOTS source families share the `Slots` column but
/// stay collision-free via the `source` remainder.
fn store_kind_for_source(source: SvelteSurfaceSource) -> FrameworkSurfaceKind {
    match source {
        SvelteSurfaceSource::RunesProps | SvelteSurfaceSource::LegacyExportLet => {
            FrameworkSurfaceKind::Props
        }
        SvelteSurfaceSource::Bindable => FrameworkSurfaceKind::Model,
        SvelteSurfaceSource::SnippetProps | SvelteSurfaceSource::LegacySlotInventory => {
            FrameworkSurfaceKind::Slots
        }
        SvelteSurfaceSource::LegacyDispatcher | SvelteSurfaceSource::CallbackPropEvents => {
            FrameworkSurfaceKind::Emits
        }
        SvelteSurfaceSource::InstanceExports => FrameworkSurfaceKind::Expose,
    }
}

/// Resolve ONE Svelte source family into a single-source [`MacroSurfaceDtos`]
/// bundle.
///
/// The result outcome distinguishes:
/// - [`ResolvedOutcome::Resolved`] — the family is PRESENT (possibly empty); the
///   single relevant DTO slot is filled (supported-empty for a present-but-empty
///   family);
/// - [`ResolvedOutcome::Missing`] — the component has NO declaration site for
///   this family (no `$props()`, no dispatcher, no legacy slots, …).
#[must_use]
pub(crate) fn resolve_svelte_surface<M: verter_audit::observe::ObserveExec>(
    ctx: &dyn crate::resolver_core::HostRequestContext<M>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner: &str,
    source: SvelteSurfaceSource,
) -> ResolvedMacroPayload {
    // Refuse BEFORE any surface is computed: a host that does not admit the
    // Svelte adapter has no Svelte surface store.
    let Some(surfaces) = dispatch.host_attachment().svelte_surfaces() else {
        return ResolvedOutcome::Unsupported {
            diagnostics: vec!["the Svelte adapter is not admitted by this host".to_string()],
        };
    };
    // Load the CURRENT (overlay-aware) `IndexedReady` BEFORE touching the cache,
    // so the content-addressed key carries the live overlay `whole_hash`. An
    // unloaded owner has no surface and no cache entry.
    let Some(indexed) = ctx
        .ensure_indexed_ready_serve(owner)
        .map(|serve| serve.indexed)
    else {
        return ResolvedOutcome::Missing;
    };
    let whole_hash = indexed.whole_hash;
    let owner_arc: Arc<str> = Arc::from(owner);

    // The framework-neutral key plus the Svelte adapter's typed remainder (one
    // source family per row). Content-addressed via `owner_whole_hash`.
    let key = FullKey {
        kind: store_kind_for_source(source),
        query_level: TypeInfoQueryLevel::FullMetadata,
        canonical: Arc::clone(&owner_arc),
        owner_whole_hash: whole_hash,
        adapter_key: SvelteSurfaceKey { source },
    };
    let generation = ctx.request_flags().current_project_generation();

    // Warm read against the SAME `ctx` view the surface resolves under — a
    // carrier edit (a cross-file dependency the captured `TypeExpr` reaches)
    // invalidates the entry lazily via the recorded fact signature + generation.
    if let Some(cached) = crate::framework::surface_store::read_framework_surface(
        surfaces,
        &key,
        |facts| dispatch.validates_fact_signature(facts),
        generation,
    ) {
        cached.read_set_signature.bubble_via_tls();
        return ResolvedOutcome::Resolved(Arc::clone(&cached.dto_bundle));
    }

    // Cold compute under an installed fact tracer so the CROSS-FILE facts the
    // captured-`TypeExpr` resolution reads enter the entry's `ReadSetSignature`.
    let _completeness_scope =
        verter_type_engine::request_context::ColdComputeCompletenessScope::enter();
    let (outcome, finalise) = verter_type_engine::fact_signature_helpers::install_fact_tracer(
        &verter_type_engine::fact_signature_helpers::FactTracerBasisSource::from_ctx(ctx),
        || compute_svelte_surface(ctx, dispatch, owner, source),
    );
    let completeness = verter_type_engine::request_context::current_cold_compute_completeness();
    let outcome = if completeness.is_partial() {
        let diagnostics = partial_diagnostic_messages(completeness.reasons());
        match outcome {
            ResolvedOutcome::Resolved(value) => ResolvedOutcome::Partial { value, diagnostics },
            ResolvedOutcome::Partial {
                value,
                diagnostics: mut existing,
            } => {
                existing.extend(diagnostics);
                existing.sort();
                existing.dedup();
                ResolvedOutcome::Partial {
                    value,
                    diagnostics: existing,
                }
            }
            // A contributing read tripped after the family was identified but
            // before it could materialize a row. Preserve an explicit empty
            // carrier as PARTIAL; laundering this to `Missing` would make the
            // public surface look like an ordinary absent macro. The empty
            // carrier is unavailable, not a supported-empty closed domain.
            ResolvedOutcome::Missing | ResolvedOutcome::Unsupported { .. } => {
                ResolvedOutcome::Partial {
                    value: non_authoritative_membership(),
                    diagnostics,
                }
            }
        }
    } else {
        outcome
    };
    let non_cacheable_read_observed = matches!(
        &finalise,
        verter_session_query::facts::fact_read_set::FactReadSetFinalise::NonCacheable(_)
    );

    // ReturnOnly never publishes — a surface resolved from a served-without-
    // publication (fenced) artifact must not enter the shared store (its
    // cross-file facts validate against the live view). Serve the freshly
    // computed bundle WITHOUT caching.
    if non_cacheable_read_observed {
        return outcome;
    }
    // Only a complete `Resolved` bundle warms the cache, and only with a
    // non-overflowed observation set (the no-poison invariant). `Missing` /
    // `Partial` / `Unsupported` flow through without warming.
    if let ResolvedOutcome::Resolved(dtos) = &outcome {
        if let verter_session_query::facts::fact_read_set::FactReadSetFinalise::Ok(facts) = finalise
        {
            let entry = StoredSurfaceDto {
                dto_bundle: Arc::clone(dtos),
                read_set_signature: verter_session_query::facts::fact_cache::ReadSetSignature::new(
                    facts,
                ),
                validated_at_generation: generation,
            };
            return ResolvedOutcome::Resolved(Arc::clone(&surfaces.insert(key, entry).dto_bundle));
        }
    }
    outcome
}

/// The cold per-source resolution (no caching) — dispatched under the fact
/// tracer by [`resolve_svelte_surface`].
fn compute_svelte_surface<M: verter_audit::observe::ObserveExec>(
    ctx: &dyn crate::resolver_core::HostRequestContext<M>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner: &str,
    source: SvelteSurfaceSource,
) -> ResolvedMacroPayload {
    if source == SvelteSurfaceSource::LegacySlotInventory {
        return resolve_legacy_slot_inventory(ctx, owner);
    }
    // The typed Svelte facts (provenance-validated) for every script-derived
    // family, resolved against the executor's ONE request view `ctx` (NOT
    // a second `current_store_view_for_query`). The legacy-slot family reads the
    // content-addressed parse carrier instead.
    let facts = ctx.svelte_script_facts(owner);

    let resolve = |facts: &SvelteFactObservations<'_>| match source {
        SvelteSurfaceSource::RunesProps => resolve_runes_props(ctx, dispatch, owner, Some(facts)),
        SvelteSurfaceSource::LegacyExportLet => resolve_legacy_export_let(Some(facts)),
        SvelteSurfaceSource::Bindable => resolve_bindable(ctx, dispatch, owner, Some(facts)),
        SvelteSurfaceSource::SnippetProps => {
            resolve_snippet_props(ctx, dispatch, owner, Some(facts))
        }
        SvelteSurfaceSource::LegacySlotInventory => resolve_legacy_slot_inventory(ctx, owner),
        SvelteSurfaceSource::LegacyDispatcher => {
            resolve_dispatcher(ctx, dispatch, owner, Some(facts))
        }
        SvelteSurfaceSource::CallbackPropEvents => {
            resolve_callback_prop_events(ctx, dispatch, owner, Some(facts))
        }
        SvelteSurfaceSource::InstanceExports => {
            resolve_instance_exports(dispatch, owner, Some(facts))
        }
    };

    match facts {
        ScriptFactEvidence::Exact(exact) => {
            let observations = SvelteFactObservations::exact(exact.facts());
            resolve(&observations)
        }
        ScriptFactEvidence::Partial(partial) => {
            let observations =
                SvelteFactObservations::conservative(partial.conservative_svelte_observations());
            let outcome = resolve(&observations);
            match partial.exact_syntax() {
                Some(_) => match source {
                    SvelteSurfaceSource::RunesProps
                    | SvelteSurfaceSource::LegacyExportLet
                    | SvelteSurfaceSource::Bindable
                    | SvelteSurfaceSource::CallbackPropEvents
                    | SvelteSurfaceSource::InstanceExports => outcome,
                    SvelteSurfaceSource::SnippetProps | SvelteSurfaceSource::LegacyDispatcher => {
                        script_fact_partial(outcome)
                    }
                    SvelteSurfaceSource::LegacySlotInventory => {
                        unreachable!("legacy slots return before script-fact resolution")
                    }
                },
                None => {
                    verter_debug_assert_ne!(source, SvelteSurfaceSource::LegacySlotInventory);
                    script_fact_partial(outcome)
                }
            }
        }
        ScriptFactEvidence::Unavailable(_) | ScriptFactEvidence::NotApplicable(_) => {
            script_fact_partial(ResolvedOutcome::Missing)
        }
    }
}

struct SvelteFactObservations<'a> {
    props_type: Option<&'a AuthoredTypePayloadRef>,
    /// Exact `$props()` inventory — authored public-key geometry.
    ///
    /// On the `exact` arm only. Absence is authoritative: empty means no
    /// `$props()` call, not "not computed". `None` on the conservative
    /// arm so partial/unavailable evidence cannot synthesise a surface.
    props_calls: Option<&'a ExactSveltePropsCalls>,
    prop_defaults: Vec<&'a verter_session_query::analysis::types::AnalyzedDefaultValue>,
    bindable_members: Vec<&'a String>,
    legacy_props: Vec<&'a SvelteLegacyProp>,
    snippet_imports: Vec<SvelteSnippetImportFact>,
    dispatcher_events: Option<&'a AuthoredTypePayloadRef>,
    instance_exports: Vec<&'a SvelteInstanceExport>,
}

impl<'a> SvelteFactObservations<'a> {
    fn exact(facts: &'a SvelteScriptFacts) -> Self {
        Self {
            props_type: facts.syntax().props_type.as_ref(),
            props_calls: Some(facts.syntax().props_calls()),
            prop_defaults: facts.syntax().prop_defaults.iter().collect(),
            bindable_members: facts.syntax().bindable_members.iter().collect(),
            legacy_props: facts.syntax().legacy_props.iter().collect(),
            snippet_imports: facts.resolution().snippet_imports.iter().cloned().collect(),
            dispatcher_events: facts.resolution().dispatcher_events.as_ref(),
            instance_exports: facts.syntax().instance_exports.iter().collect(),
        }
    }

    fn conservative(
        observations: crate::framework::script_facts::ConservativeSvelteScriptObservations<'a>,
    ) -> Self {
        let mut facts = Self {
            props_type: None,
            props_calls: None,
            prop_defaults: Vec::new(),
            bindable_members: Vec::new(),
            legacy_props: Vec::new(),
            snippet_imports: Vec::new(),
            dispatcher_events: None,
            instance_exports: Vec::new(),
        };
        observations
            .props_type()
            .visit(|value| facts.props_type = Some(value));
        observations
            .prop_defaults()
            .visit(|value| facts.prop_defaults.push(value));
        observations
            .bindable_members()
            .visit(|value| facts.bindable_members.push(value));
        observations
            .legacy_props()
            .visit(|value| facts.legacy_props.push(value));
        observations
            .resolved_snippet_imports()
            .visit(|value| facts.snippet_imports.push(value.clone()));
        observations
            .dispatcher_events()
            .visit(|value| facts.dispatcher_events = Some(value));
        observations
            .instance_exports()
            .visit(|value| facts.instance_exports.push(value));
        facts
    }
}

/// Empty membership whose absence is not a producer claim of an exact closed domain.
fn non_authoritative_membership() -> Arc<MacroSurfaceDtos> {
    Arc::new(MacroSurfaceDtos {
        domain_guarantee: Some(
            verter_session_query::analysis::component_meta::MetadataFactGuarantee::default(),
        ),
        ..MacroSurfaceDtos::default()
    })
}

/// Keep a typed producer claim. Members without one stay a lower bound;
/// an empty surface without one is unavailable rather than exact absence.
fn retain_membership_claim(mut dtos: MacroSurfaceDtos) -> MacroSurfaceDtos {
    if dtos.domain_guarantee.is_some() {
        return dtos;
    }
    let has_surface = dtos.props.is_some()
        || dtos.emits.is_some()
        || dtos.slots.is_some()
        || !dtos.exposed_fields.is_empty();
    dtos.domain_guarantee = Some(if has_surface {
        verter_session_query::analysis::component_meta::MetadataFactGuarantee {
            kind: 2,
            causes: vec![104],
            open: true,
        }
    } else {
        verter_session_query::analysis::component_meta::MetadataFactGuarantee::default()
    });
    dtos
}

fn script_fact_partial(outcome: ResolvedMacroPayload) -> ResolvedMacroPayload {
    let value = match outcome {
        ResolvedOutcome::Resolved(value) | ResolvedOutcome::Partial { value, .. } => {
            Arc::new(retain_membership_claim((*value).clone()))
        }
        ResolvedOutcome::Unsupported { .. } | ResolvedOutcome::Missing => {
            non_authoritative_membership()
        }
    };
    ResolvedOutcome::Partial {
        value,
        diagnostics: vec![
            "Svelte script facts were unavailable, so absence is not authoritative.".to_string(),
        ],
    }
}

/// Stable output messages for the typed partiality accumulated by one Svelte
/// framework-surface demand. The typed [`PartialReasonSet`] remains the cache
/// admission authority; these strings are the existing DTO diagnostic rail.
fn partial_diagnostic_messages(reasons: PartialReasonSet) -> Vec<String> {
    let mut diagnostics = Vec::new();
    if reasons.contains(PartialReasonSet::PROJECTION_WORK_LIMIT) {
        diagnostics.push("Type expansion exceeded Verter's safe evaluation budget.".to_string());
    }
    if reasons.contains(PartialReasonSet::CONNECTED_QUERY_DEPTH_LIMIT) {
        diagnostics.push(
            "Type evaluation exceeded Verter's safe connected-query depth limit.".to_string(),
        );
    }
    if reasons.contains(PartialReasonSet::CONNECTED_MEMORY_LIMIT) {
        diagnostics.push("Type evaluation exceeded Verter's safe memory budget.".to_string());
    }
    if reasons.contains(PartialReasonSet::MISSING_DEPENDENCY) {
        diagnostics.push(
            "A referenced type's imported dependency could not be resolved; the surface is              published as a partial subset."
                .to_string(),
        );
    }
    if diagnostics.is_empty() {
        diagnostics.push("Type evaluation produced a safe partial result.".to_string());
    }
    diagnostics
}

/// Svelte-private mint seal. With no constructor reachable outside
/// `svelte_exec`, the only code that can place a `SvelteSurfaceSeal` into a
/// [`SvelteResolvedSurface`] — and therefore the only code that can mint one —
/// is the `svelte_exec`-private [`macro_surface_shell`].
struct SvelteSurfaceSeal;

/// A RESOLVED Svelte macro surface — Svelte's OWN sealed resolved-surface
/// token, minted ONLY inside `svelte_exec` after its resolver produced the
/// surface. It is NOT a [`ResolvedVueSurface`]: Svelte does not mint the Vue
/// token from a public `VueMacroSurface` shell (that would re-open the
/// forgeability the Vue minter's privatization closed).
///
/// It wraps a resolution-derived [`VueMacroSurface`] carrier (the shared
/// surface carrier both frameworks normalize off) plus a private
/// [`SvelteSurfaceSeal`], and drives the SAME shared per-kind normalizers
/// through the sealed [`ResolvedSurfaceAccess`] trait — no second normalizer,
/// no extra allocation (the accessor borrows).
///
/// The type is `pub(in crate::typeinfo::framework_surface)` so the trait module
/// [`crate::typeinfo::framework_surface::resolved_surface_access`] (the SOLE
/// implementor of [`ResolvedSurfaceAccess`]) can name it for the impl, while the
/// CONSTRUCTOR ([`macro_surface_shell`], module-private) and the private
/// [`SvelteSurfaceSeal`] field keep `svelte_exec` the only minter — a sibling
/// cannot construct one (private fields) and cannot implement the accessor (the
/// supertrait seal is private to the trait module).
pub(in crate::typeinfo::framework_surface) struct SvelteResolvedSurface {
    surface: VueMacroSurface,
    member_source_base: Option<verter_type_expr::locators::AuthoredBodyLocator>,
    _seal: SvelteSurfaceSeal,
}

impl SvelteResolvedSurface {
    fn with_member_source_base(
        mut self,
        base: verter_type_expr::locators::AuthoredBodyLocator,
    ) -> Self {
        self.member_source_base = Some(base);
        self
    }

    /// The captured source body belonging to this resolved surface.
    pub(in crate::typeinfo::framework_surface) fn member_source_base(
        &self,
    ) -> Option<&verter_type_expr::locators::AuthoredBodyLocator> {
        self.member_source_base.as_ref()
    }

    /// The resolution-derived carrier the shared normalizers read, by borrow.
    /// Exposed to the trait module
    /// [`crate::typeinfo::framework_surface::resolved_surface_access`] while the
    /// private `surface` field + the [`SvelteSurfaceSeal`] keep the token
    /// unmintable and unmodifiable outside `svelte_exec`.
    pub(in crate::typeinfo::framework_surface) fn surface_carrier(&self) -> &VueMacroSurface {
        &self.surface
    }
}

/// Wrap a resolution-derived [`TypeInfoSurface`] in the carrier and mint
/// Svelte's OWN sealed [`SvelteResolvedSurface`] token so the shared per-kind
/// normalizers (`props_from_typeinfo_surface` / `emits…` /
/// `svelte_snippet_slots…`) consume it through [`ResolvedSurfaceAccess`]. The
/// carrier holds the Svelte owner so member scopes fall back to the owner file;
/// `macro_index` / `macro_call_span` are synthetic (the surface members carry
/// their own per-member spans).
///
/// The Svelte path is a RESOLUTION sink too: the `surface` is a navigated /
/// filtered surface this module resolved, so minting the sealed token here
/// (rather than handing a bare `&VueMacroSurface` to the now-token-gated
/// normalizers, or minting the Vue token from a forgeable shell) keeps both Vue
/// and Svelte on ONE sealed-surface discipline while each owns its own token.
fn macro_surface_shell(
    surface: TypeInfoSurface,
    macro_kind: AnalyzedMacroKind,
    owner: &str,
) -> SvelteResolvedSurface {
    SvelteResolvedSurface {
        surface: VueMacroSurface {
            surface,
            macro_kind,
            owner_canonical: Arc::from(owner),
            macro_index: 0,
            macro_call_span: verter_span::Span::default(),
            level: TypeInfoQueryLevel::FullMetadata,
            // The Svelte shell wraps an already-navigated surface; the
            // compile-facing surface-arm channel is Vue-collector-only.
            unresolved_surface_arms: Vec::new(),
        },
        _seal: SvelteSurfaceSeal,
        member_source_base: None,
    }
}

/// Props for an untyped `$props()` destructure, from authored public-key
/// geometry. Reached only with no authored props type. One row per
/// enumerated key, no type annotation (`unknown`). Optionality comes
/// from the shared `prop_defaults` pass.
///
/// Stays `Missing` when:
///
/// - there is no exact inventory (partial/unavailable must never
///   synthesise a surface);
/// - there is no `$props()` call (sealed negative evidence). `Missing`
///   tells the public API projector to ask the legacy `export let`
///   surface; present-but-empty would hide every legacy prop.
///
/// An open key set (rest or `let props = $props()`) is a complete open
/// domain with no enumerated members. `Missing` would let the classifier
/// publish that open set as exact closed absence.
///
/// `prop_origins` stays empty: an untyped key has no type declaration.
fn runes_props_from_destructure_geometry(
    facts: &SvelteFactObservations<'_>,
) -> ResolvedMacroPayload {
    let Some(props_calls) = facts.props_calls else {
        return ResolvedOutcome::Missing;
    };
    let mut fields: Vec<crate::typeinfo::framework_surface::results::ResolvedPropField> =
        Vec::new();
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for call in props_calls.iter() {
        if call.has_rest {
            return ResolvedOutcome::Resolved(Arc::new(MacroSurfaceDtos {
                domain_guarantee: Some(
                    verter_session_query::analysis::component_meta::MetadataFactGuarantee::complete(
                        true,
                    ),
                ),
                ..Default::default()
            }));
        }
        for key in &call.public_keys {
            if !seen.insert(key.name.as_str()) {
                continue;
            }
            let analysis = AnalyzedPropField {
                name: key.name.clone(),
                // Optionality is applied below from the shared defaults pass.
                is_optional: false,
                // The authored public-key token, carrier-absolute.
                span: key.span,
                // No authored type: downstream renders `unknown`.
                type_annotation: None,
                payload: None,
                type_expr_scope: None,
                description: None,
                tags: Vec::new(),
                resolution_source: TypeResolutionSource::Rust,
                resolution_error: None,
                declared_in_macro_type_arg: false,
                constructor_bindings: Vec::new(),
            };
            fields.push(
                crate::typeinfo::framework_surface::results::ResolvedPropField::from_source_position(
                    analysis,
                    verter_type_expr::facts::SourcePosition::unannotated(),
                    verter_type_expr::PropCallableRole::Other,
                ),
            );
        }
    }
    if fields.is_empty() {
        return ResolvedOutcome::Missing;
    }
    let default_keys: std::collections::HashSet<&str> =
        facts.prop_defaults.iter().map(|d| d.key.as_str()).collect();
    for row in &mut fields {
        if default_keys.contains(row.analysis.name.as_str()) {
            row.analysis.is_optional = true;
        }
    }
    ResolvedOutcome::Resolved(Arc::new(MacroSurfaceDtos {
        props: Some(PropsSurface {
            fields,
            index_signatures: Vec::new(),
            prop_defaults: facts
                .prop_defaults
                .iter()
                .map(|default| (*default).clone())
                .collect(),
            prop_origins: Vec::new(),
        }),
        ..Default::default()
    }))
}

/// PROPS from the runes `$props()` type: navigate the captured props type to its
/// one-level object surface through the shared engine and normalize as props.
fn resolve_runes_props<M: verter_audit::observe::ObserveExec>(
    ctx: &dyn ResolverContext<crate::resolver_core::HostCapabilities<M>>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner: &str,
    facts: Option<&SvelteFactObservations<'_>>,
) -> ResolvedMacroPayload {
    let Some(facts) = facts else {
        return ResolvedOutcome::Missing;
    };
    let Some(props_type) = facts.props_type else {
        // No authored props TYPE. The component may still declare props: an
        // untyped `let { label, disabled = false } = $props()` names its public
        // keys in the destructure itself, and that geometry is exact,
        // span-bearing syntax evidence. Publish it rather than reporting the
        // component propless — an empty surface here reaches TypeScript as
        // `Component<{}>`, which rejects every prop the author declared.
        return runes_props_from_destructure_geometry(facts);
    };
    // Navigate the props type to its one-level object surface ONCE, then derive
    // BOTH the published prop fields (via the shared normalizer) AND the
    // per-member declaration ORIGINs from the SAME surface — the surface's
    // per-member `origin.canonical_file` is the heritage-aware declaration file
    // (the file the member's `name`/`: T` is written in), so a member inherited
    // from an imported base reports THAT base's file, not the props_type's.
    let (adopted, guarantee) = adopt_surface_claim(navigate_param_to_object_surface(
        ctx, dispatch, owner, props_type,
    ));
    // A complete surface (closed or open) classifies callable roles. An
    // approximate subset publishes the members it built and keeps the claim.
    // No surface and an unavailable claim both publish an empty props vector
    // with that claim attached, so a missing `$props` type is not exact absence.
    let (mut fields, prop_origins) = if guarantee.kind == 1 {
        match adopted {
            Some(surface) => {
                let prop_origins = prop_origins_from_surface(owner, &surface);
                let callable_roles = surface
                    .members
                    .iter()
                    .filter(|member| member.visibility.is_public())
                    .filter_map(|member| {
                        member.published_name().map(|name| {
                            (
                                name.to_string(),
                                classify_svelte_callable_role(
                                    dispatch,
                                    member.value,
                                    &facts.snippet_imports,
                                ),
                            )
                        })
                    })
                    .collect::<std::collections::HashMap<_, _>>();
                let fields = props_from_typeinfo_surface(
                    ctx,
                    dispatch,
                    &macro_surface_shell(surface, AnalyzedMacroKind::DefineProps, owner)
                        .with_member_source_base(props_type.locator.clone()),
                );
                let fields = fields
                    .into_iter()
                    .map(|mut field| {
                        field.callable_role = callable_roles
                            .get(&field.analysis.name)
                            .cloned()
                            .unwrap_or_default();
                        field
                    })
                    .collect();
                (fields, prop_origins)
            }
            None => (Vec::new(), Vec::new()),
        }
    } else {
        match adopted {
            Some(surface) => {
                let prop_origins = prop_origins_from_surface(owner, &surface);
                let fields = props_from_typeinfo_surface(
                    ctx,
                    dispatch,
                    &macro_surface_shell(surface, AnalyzedMacroKind::DefineProps, owner)
                        .with_member_source_base(props_type.locator.clone()),
                );
                (fields, prop_origins)
            }
            None => (Vec::new(), Vec::new()),
        }
    };
    // Apply runtime DEFAULTS DIRECTLY (the Svelte path does NOT use Vue's
    // analyzer default-merge path): a prop with a captured default is OPTIONAL
    // on the surface (`required = !is_optional` downstream), and the default
    // VALUE rides the framework-neutral `prop_defaults` SIDECAR.
    let default_keys: std::collections::HashSet<&str> =
        facts.prop_defaults.iter().map(|d| d.key.as_str()).collect();
    for row in &mut fields {
        if default_keys.contains(row.analysis.name.as_str()) {
            row.analysis.is_optional = true;
        }
    }
    let dtos = MacroSurfaceDtos {
        domain_guarantee: Some(guarantee),
        props: Some(PropsSurface {
            fields,
            index_signatures: Vec::new(),
            prop_defaults: facts
                .prop_defaults
                .iter()
                .map(|default| (*default).clone())
                .collect(),
            prop_origins,
        }),
        ..Default::default()
    };
    ResolvedOutcome::Resolved(Arc::new(dtos))
}

/// Derive each prop's MEMBER-DECLARATION origin from the resolved props object
/// surface (the framework-neutral sidecar).
///
/// The origin is the member's DECLARATION provenance (where the prop's
/// `name`/`: T` is written), NOT its value-type provenance. The shared
/// resolver already records this per-member axis on
/// [`SurfaceMemberOrigin::canonical_file`](crate::typeinfo::surface::SurfaceMemberOrigin):
/// the heritage-aware file the member's declaration lives in. A member
/// inherited from an imported `Base` reports THAT base's file (an Import hop);
/// a member declared in a local/inline props type reports the owner file (a
/// Local hop), INCLUDING a primitive-typed member (it is still DECLARED
/// somewhere). A synthetic / multi-origin member (a union common-member, a
/// mapped-produced member) carries NO single declaration file → NO entry
/// (never guessed).
fn prop_origins_from_surface(
    owner: &str,
    surface: &TypeInfoSurface,
) -> Vec<crate::typeinfo::framework_surface::results::PropOriginEntry> {
    let mut origins = Vec::new();
    for member in surface.members.iter() {
        if !member.visibility.is_public() {
            continue;
        }
        let Some(prop_name) = member.published_name() else {
            continue;
        };
        let Some(origin) = member_declaration_origin(owner, member) else {
            continue;
        };
        origins.push(
            crate::typeinfo::framework_surface::results::PropOriginEntry {
                prop_name: prop_name.to_string(),
                origin,
            },
        );
    }
    origins
}

/// Build a [`PropOrigin`](crate::typeinfo::framework_surface::results::PropOrigin)
/// for ONE surface member from its DECLARATION provenance. Returns `None` when
/// the member has no single declaration file (a synthetic / multi-origin
/// member). The hop chain is derived purely from the per-member declaration
/// file vs the owner: same file ⇒ a `Local` hop; a different file ⇒ an `Import`
/// hop pointing at the declaring module (the member was reached cross-file —
/// an imported props interface, a heritage base in another file).
fn member_declaration_origin(
    owner: &str,
    member: &crate::typeinfo::surface::TypeInfoSurfaceMember,
) -> Option<crate::typeinfo::framework_surface::results::PropOrigin> {
    use crate::typeinfo::framework_surface::results::{OriginHop, PropOrigin};
    use verter_session_query::declarations::metadata::ResolvedDeclarationKind;
    use verter_session_query::declarations::metadata::ResolvedTypeDeclaration;

    let canonical_file = member.origin.canonical_file.as_ref()?;
    let canonical_source = canonical_file.as_ref().to_string();
    let member_name = member.published_name()?.to_string();
    let span = member
        .origin
        .declaration_span
        .as_ref()
        .map(|cspan| cspan.span)
        .or_else(|| member.name_span.as_ref().map(|cspan| cspan.span))
        .unwrap_or_default();

    let declaration = ResolvedTypeDeclaration {
        requested_name: member_name.clone(),
        declaration_id: None,
        resolved_name: member_name.clone(),
        canonical_source: canonical_source.clone(),
        owner: if canonical_source == owner {
            verter_type_expr::TopLevelOwnerId::instance(0)
        } else {
            verter_type_expr::TopLevelOwnerId::ordinary_file()
        },
        span,
        // A surface member is not itself a named interface/alias/class
        // declaration — its declaration kind is the MEMBER declaration, which
        // the surface does not classify. Report Unknown rather than fabricate a
        // kind; the load-bearing provenance is the file + name + span + hop.
        kind: ResolvedDeclarationKind::Unknown,
        text: None,
    };

    let chain = if canonical_source == owner {
        vec![OriginHop::Local]
    } else {
        vec![OriginHop::Import {
            from: canonical_source,
            specifier: None,
            imported_name: member_name,
        }]
    };

    Some(PropOrigin { declaration, chain })
}

/// PROPS from legacy `export let` props. The legacy props carry no type
/// information at the script-fact layer, so each surfaces as an
/// annotation-less prop (optional when it declares a default).
fn resolve_legacy_export_let(facts: Option<&SvelteFactObservations<'_>>) -> ResolvedMacroPayload {
    let Some(facts) = facts else {
        return ResolvedOutcome::Missing;
    };
    if facts.legacy_props.is_empty() {
        return ResolvedOutcome::Missing;
    }
    let fields = facts
        .legacy_props
        .iter()
        .map(|prop| legacy_prop_field(prop))
        .collect::<Vec<_>>();
    let dtos = MacroSurfaceDtos {
        props: Some(PropsSurface {
            fields,
            index_signatures: Vec::new(),
            ..Default::default()
        }),
        ..Default::default()
    };
    ResolvedOutcome::Resolved(Arc::new(dtos))
}

/// One legacy `export let` prop as an annotation-less row. The legacy
/// capture carries no authored type annotation, so the field is locator-less
/// (`payload: None` paired with a `None` scope — never a fabricated
/// position) and its source is the PROVEN unannotated absence; consumers
/// treat the annotation-less prop as loose (`any`-equivalent).
fn legacy_prop_field(
    prop: &SvelteLegacyProp,
) -> crate::typeinfo::framework_surface::results::ResolvedPropField {
    crate::typeinfo::framework_surface::results::ResolvedPropField::from_source_position(
        AnalyzedPropField {
            name: prop.name.clone(),
            // A prop with a default value is optional.
            is_optional: prop.default_value.is_some(),
            span: verter_span::Span::default(),
            type_annotation: None,
            payload: None,
            type_expr_scope: None,
            description: None,
            tags: Vec::new(),
            resolution_source: TypeResolutionSource::Rust,
            resolution_error: None,
            declared_in_macro_type_arg: false,
            constructor_bindings: Vec::new(),
        },
        verter_type_expr::facts::SourcePosition::unannotated(),
        verter_type_expr::PropCallableRole::Other,
    )
}

/// MODEL from `$bindable()` props: each bindable member's prop is its
/// `$props()`-typed member. The model name is the member name; the binding's
/// prop type is the member's value type (resolved shallow through the shared
/// engine via the runes-props surface).
fn resolve_bindable<M: verter_audit::observe::ObserveExec>(
    ctx: &dyn ResolverContext<crate::resolver_core::HostCapabilities<M>>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner: &str,
    facts: Option<&SvelteFactObservations<'_>>,
) -> ResolvedMacroPayload {
    let Some(facts) = facts else {
        return ResolvedOutcome::Missing;
    };
    if facts.bindable_members.is_empty() {
        return ResolvedOutcome::Missing;
    }
    // Resolve the props surface once and pick the bindable members from it.
    // An INCOMPLETE props-surface resolution records its typed reason before
    // the bindable rows degrade to their name-only form — the enclosing
    // cold-compute scope turns the outcome PARTIAL.
    let props_fields: Vec<crate::typeinfo::framework_surface::results::ResolvedPropField> = facts
        .props_type
        .as_ref()
        .copied()
        .and_then(|props_type| {
            adopt_surface(navigate_param_to_object_surface(
                ctx, dispatch, owner, props_type,
            ))
            .map(|surface| (surface, props_type.locator.clone()))
        })
        .map(|(surface, base)| {
            props_from_typeinfo_surface(
                ctx,
                dispatch,
                &macro_surface_shell(surface, AnalyzedMacroKind::DefineProps, owner)
                    .with_member_source_base(base),
            )
        })
        .unwrap_or_default();

    let bindings = facts
        .bindable_members
        .iter()
        .map(|name| {
            let row = props_fields
                .iter()
                .find(|row| row.analysis.name.as_str() == name.as_str());
            let prop = row
                .map(|row| row.analysis.clone())
                .unwrap_or_else(|| AnalyzedPropField {
                    name: name.as_str().to_string(),
                    is_optional: false,
                    span: verter_span::Span::default(),
                    type_annotation: None,
                    // A `$bindable()` member with no resolved `$props` field
                    // has no authored annotation position — the honest
                    // locator-less form (`payload: None` paired with a `None`
                    // scope), never a fabricated position.
                    payload: None,
                    type_expr_scope: None,
                    description: None,
                    tags: Vec::new(),
                    resolution_source: TypeResolutionSource::Rust,
                    resolution_error: None,
                    declared_in_macro_type_arg: false,
                    constructor_bindings: Vec::new(),
                });
            ModelBinding {
                name: name.as_str().to_string(),
                prop,
                value: row.and_then(|row| row.member_type.clone()),
                source: row.and_then(|row| row.authority.source().cloned()),
            }
        })
        .collect();
    let dtos = MacroSurfaceDtos {
        model: Some(ModelSurface { bindings }),
        ..Default::default()
    };
    ResolvedOutcome::Resolved(Arc::new(dtos))
}

/// SLOTS from snippet-typed `$props()` members: project the props surface,
/// retain only members whose exact symbol identity proves the typed
/// [`verter_type_expr::PropCallableRole::SvelteSnippet`] role, then normalize
/// those members as slots.
fn resolve_snippet_props<M: verter_audit::observe::ObserveExec>(
    ctx: &dyn ResolverContext<crate::resolver_core::HostCapabilities<M>>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner: &str,
    facts: Option<&SvelteFactObservations<'_>>,
) -> ResolvedMacroPayload {
    let Some(facts) = facts else {
        return ResolvedOutcome::Missing;
    };
    let Some(props_type) = facts.props_type.as_ref() else {
        return ResolvedOutcome::Missing;
    };
    // An INCOMPLETE props-surface resolution records its typed reason; the
    // enclosing cold-compute scope then publishes the snippet surface as
    // PARTIAL instead of laundering it into an ordinary absent macro.
    let (surface, guarantee) = adopt_surface_claim(navigate_param_to_object_surface(
        ctx, dispatch, owner, props_type,
    ));
    let Some(surface) = surface else {
        return snippet_claim_outcome(guarantee);
    };

    let filtered = retain_svelte_snippet_members(&surface, |member| {
        classify_svelte_callable_role(dispatch, member.value, &facts.snippet_imports)
    });
    if filtered.members.is_empty() {
        return snippet_claim_outcome(guarantee);
    }
    // Typed role proof has already filtered every member before the callable
    // reader becomes reachable.
    let rows = svelte_snippet_slots_from_typeinfo_surface(
        dispatch,
        &macro_surface_shell(filtered, AnalyzedMacroKind::DefineSlots, owner),
        Some(&props_type.locator),
    );
    let (slots, slot_return_publications) = rows.into_iter().unzip();
    let dtos = MacroSurfaceDtos {
        domain_guarantee: Some(guarantee),
        slots: Some(slots),
        slot_return_publications,
        ..Default::default()
    };
    ResolvedOutcome::Resolved(Arc::new(dtos))
}

/// A complete closed snippet domain with no snippet members is absence.
/// An open, approximate, or unavailable claim stays on an empty slot list
/// so the classifier cannot promote it to exact absence.
fn snippet_claim_outcome(
    guarantee: verter_session_query::analysis::component_meta::MetadataFactGuarantee,
) -> ResolvedMacroPayload {
    if guarantee.kind == 1 && !guarantee.open {
        return ResolvedOutcome::Missing;
    }
    ResolvedOutcome::Resolved(Arc::new(MacroSurfaceDtos {
        domain_guarantee: Some(guarantee),
        slots: Some(Vec::new()),
        ..Default::default()
    }))
}

/// The SVELTE-SPECIFIC snippet-slot normalizer.
///
/// Unlike Vue's shared `slots_from_typeinfo_surface` (which surfaces ONLY a
/// slot callable's FIRST-parameter object), a Svelte `Snippet<[a, b]>` exposes
/// EVERY positional parameter as an ordered slot binding. For each validated
/// snippet member this:
///
/// 1. reads the snippet's positional binding NODES through the shared
///    [`CallableNodeView::validated_snippet_positional_params`] — the
///    carrier-preserving peel reads an un-instantiated `Snippet<Params>`
///    carrier's `Params` directly, a realized `Function` fallback skips the
///    leading `this` parameter and expands a rest-tuple parameter
///    (`...args: [item: Item, index: number]`) into one binding per tuple
///    element, and a UNION / INTERSECTION of arms combines by index
///    (intersecting each positional binding's types, the Vue multi-arm rule);
/// 2. materializes each binding node ONCE at the terminal
///    [`materialize_snippet_slot_bindings`] DTO sink (label from the
///    element/param label, `arg{index}` fallback) — this normalizer makes NO
///    decision on any materialized value.
///
/// The ordered `bindings` vector IS the positional order (no explicit position
/// field). The binding type is the typed-IR element type (typed-IR only — no
/// source slicing).
fn svelte_snippet_slots_from_typeinfo_surface<M: verter_audit::observe::ObserveExec>(
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    resolved: &impl ResolvedSurfaceAccess,
    return_base: Option<&verter_type_expr::locators::AuthoredBodyLocator>,
) -> Vec<(AnalyzedSlotField, Option<TypePublication>)> {
    let macro_surface = resolved.macro_surface();

    // Node-domain demand identity. `Navigate` so a carrier-wrapped snippet
    // (`Snippet<Args>` with `Args` a `DeclRef`-to-tuple) resolves its `Params`.
    // The binding types are minted shallow at the terminal sink regardless.
    let context = verter_type_engine::semantic_query::ProjectionReductionContext::published(
        verter_type_engine::semantic_query::ProjectionMode::Navigate,
    );
    macro_surface
        .surface
        .members
        .iter()
        .filter(|member| member.visibility.is_public())
        .filter_map(|member| {
            let name = member.published_name()?.to_string();
            // The validated-snippet positional binding NODES, decided ENTIRELY in
            // the node domain through the shared `CallableNodeView` (which
            // carrier-preserving-peels the `Snippet<Params>` carrier and reads its
            // uninstantiated `Params` — resolving a `DeclRef`-to-tuple `Params`
            // to its ordered elements).
            // A fail-closed `None` (an unresolved `Params` carrier) drops the slot.
            let view = CallableNodeView::new(dispatch, member.value);
            // Each carrier below owns the nodes this slot's bindings and
            // return display are materialized from.
            let params_carrier = view.owning().validated_snippet_positional_params(context);
            let params = params_carrier.value().clone()?;
            // An UNRESOLVED snippet root records its typed reason; the
            // return display then stays absent honestly (the validated
            // snippet member itself already resolved above).
            let realized = view
                .owning()
                .realized_callable_root(context)
                .map(verter_type_engine::semantic_query::surface_resolution::SurfaceResolution::recorded);
            let arms = realized.value().map(|realized_root| {
                    let combine = match dispatch.graph().read_in_scope(realized_root)
                    .as_deref()
                    {
                        Some(SemanticNodeData::Union(_)) => {
                            verter_type_engine::project_semantic_dispatch::callable_view::ArmCombineNode::Union
                        }
                        _ => verter_type_engine::project_semantic_dispatch::callable_view::ArmCombineNode::Intersection,
                    };
                    view.owning().slot_param_and_return_by_arm(combine, context)
                });
            let return_node = arms
                .as_ref()
                .and_then(|arms| arms.value().as_ref())
                .and_then(|parts| parts.return_type);
            // The slot member's scope (the shared member-value-scope rule) —
            // each published binding display value is paired with it.
            let member_scope = crate::typeinfo::framework_surface::scope::member_value_expr_scope(
                dispatch,
                member,
                macro_surface.owner_canonical.as_ref(),
            );
            // Materialize each binding node ONCE at the terminal DTO sink; this
            // normalizer makes NO decision on any materialized value.
            let bindings = materialize_snippet_slot_bindings(dispatch,  &member_scope, &params);
            let return_type = return_node
                .map(|return_node| materialize_snippet_slot_return(dispatch,  return_node))
                .as_ref()
                .and_then(
                    crate::resolver_core::surface_projector::render_type_expr_display,
                );
            let return_position = return_node.zip(return_base).map_or_else(
                || {
                    verter_type_expr::facts::SourcePosition::Failed(
                        verter_type_expr::facts::SemanticSourceFailure::UnrepresentableRequiredPayload,
                    )
                },
                |(_, base)| {
                    verter_type_expr::facts::SourcePosition::Present(
                        verter_type_expr::facts::SemanticTypeSource::Projected(
                            verter_type_expr::facts::ProjectedTypeFact::CallableOccurrence {
                                base: base.clone(),
                                occurrence:
                                    verter_type_expr::facts::CallableOccurrenceHandle::member(
                                        member.value.0,
                                        From::from([name.clone()]),
                                    ),
                                projection:
                                    verter_type_expr::facts::CallableOccurrenceProjection::Return,
                            },
                        ),
                    )
                },
            );
            let return_publication = TypePublication::from_source_position(
                &return_position,
                ResolutionExactness::ExactConcrete,
                ResolutionProvenance::FrameworkSurface,
                Arc::from([]),
                None,
                &PublicationPolicy::exact_only(),
            );
            Some((AnalyzedSlotField {
                name,
                is_required: !member.optional,
                span: verter_span::Span::default(),
                bindings,
                // A resolved-surface snippet slot has no authored props-object
                // member list at an addressable position in this file — the
                // honest typed miss, never a guessed offset.
                props_anchor: verter_session_query::analysis::types::MacroAnchor::Unsupported(
                    verter_session_query::analysis::types::MacroAnchorUnsupported::NoMemberList,
                ),
                return_type,
                payload: None,
                return_expr_scope: return_node.map(|_| member_scope),
                description: None,
                tags: Vec::new(),
            }, Some(return_publication)))
        })
        .collect()
}

#[cfg(test)]
fn svelte_snippet_slot_fields_from_typeinfo_surface<M: verter_audit::observe::ObserveExec>(
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    resolved: &impl ResolvedSurfaceAccess,
) -> Vec<AnalyzedSlotField> {
    svelte_snippet_slots_from_typeinfo_surface(dispatch, resolved, None)
        .into_iter()
        .map(|(field, _)| field)
        .collect()
}

fn materialize_snippet_slot_return<M: verter_audit::observe::ObserveExec>(
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    return_node: SemanticNodeId,
) -> TypeExpr {
    let cap = TypeinfoSvelteSurfaceOutputCap::new(dispatch);
    cap.materialize_output_type_expr(return_node)
        .map(|raised| raised.into_type_expr(cap.authority()))
        .unwrap_or(TypeExpr::Unknown(
            verter_type_expr::UnknownValue::missing_output(),
        ))
}

/// Materialize the validated Svelte snippet-slot bindings from NODE-DOMAIN
/// positional params — a GENUINE decide-free terminal one-shot sink (the
/// snippet-slot twin of [`materialize_payload_tuple`]). Each
/// [`PositionalParamNode::ty`] is minted ONCE through the sealed Svelte output
/// capability; the binding NAME is the element/param label (fallback
/// `arg{index}`), the display `type_annotation` is rendered from the minted
/// value via the by-name `.and_then(render_type_expr_display)` form and
/// paired with the caller-derived slot MEMBER scope (`member_scope` — the
/// shared member-value-scope rule), so a binding's named refs resolve in the
/// member's file. Value⇔scope pairing: an unrendered value carries no scope.
///
/// The published binding is locator-less (`payload: None`): the flat
/// field-position vocabulary cannot address a nested (slot, binding) position
/// honestly, so typed binding demand is host-raised.
/// It makes NO decision on any materialized value (no branch / match /
/// shape-extract) and takes NO `&TypeExpr` param (node ids + the active
/// `ctx`). The mint cap is constructed INTERNALLY from `ctx` (the
/// `raise_member_value` pattern) — a cap is a mint AUTHORITY and must not cross
/// the boundary from the non-terminal caller.
pub(in crate::typeinfo::framework_surface::svelte_exec) fn materialize_snippet_slot_bindings<
    M: verter_audit::observe::ObserveExec,
>(
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    member_scope: &verter_type_expr::TypeExprScope,
    params: &[PositionalParamNode],
) -> Vec<AnalyzedSlotFieldBinding> {
    let cap = TypeinfoSvelteSurfaceOutputCap::new(dispatch);
    params
        .iter()
        .enumerate()
        .map(|(index, param)| {
            // Mint the binding's type node ONCE. Display renders through the
            // by-name `.and_then` form (never a direct read-of-mint decide).
            let raised = cap
                .materialize_output_type_expr(param.ty)
                .map(|raised| raised.into_type_expr(cap.authority()));
            let type_annotation = raised
                .as_ref()
                .and_then(crate::resolver_core::surface_projector::render_type_expr_display);
            // Value⇔scope pairing: the rendered display rides with the slot
            // member's scope; an unrendered value carries no scope.
            let binding_expr_scope = type_annotation.as_ref().map(|_| member_scope.clone());
            let name = param
                .label
                .as_ref()
                .map(|label| label.to_string())
                .unwrap_or_else(|| format!("arg{index}"));
            AnalyzedSlotFieldBinding {
                name,
                type_annotation,
                payload: None,
                binding_expr_scope,
                span: verter_span::Span::default(),
            }
        })
        .collect()
}

/// A [`TypeInfoSurface`] keeping only members with a typed Svelte snippet role.
fn retain_svelte_snippet_members(
    surface: &TypeInfoSurface,
    mut role_for: impl FnMut(
        &crate::typeinfo::surface::TypeInfoSurfaceMember,
    ) -> verter_type_expr::PropCallableRole,
) -> TypeInfoSurface {
    let keep = surface
        .members
        .iter()
        .filter(|member| {
            matches!(
                role_for(member),
                verter_type_expr::PropCallableRole::SvelteSnippet { .. }
            )
        })
        .filter_map(|member| member.published_name().map(|name| name.to_string()))
        .collect::<std::collections::HashSet<_>>();
    let members: Vec<_> = surface
        .members
        .iter()
        .filter(|member| {
            member
                .published_name()
                .is_some_and(|name| keep.contains(name.as_ref()))
        })
        .cloned()
        .collect();
    TypeInfoSurface {
        domain_guarantee: surface.domain_guarantee.clone(),
        entries: surface
            .entries
            .iter()
            .filter(|entry| match entry {
                crate::typeinfo::surface::TypeInfoSurfaceEntry::Member(member) => member
                    .published_name()
                    .is_some_and(|name| keep.contains(name.as_ref())),
                _ => true,
            })
            .cloned()
            .collect(),
        members: Arc::from(members.into_boxed_slice()),
        call_signatures: Arc::clone(&surface.call_signatures),
        construct_signatures: Arc::clone(&surface.construct_signatures),
        index_signatures: Arc::clone(&surface.index_signatures),
        keyspace: surface.keyspace,
        has_index_signature: surface.has_index_signature,
    }
}

/// SLOTS from the legacy `<slot>` template inventory — a structural walk over
/// the typed [`ParsedSvelte`] template tree. Each `<slot>` element contributes a
/// slot named by its `name` attribute (default `"default"`); the forwarded prop
/// attributes (every plain attribute other than `name`) become its bindings.
fn resolve_legacy_slot_inventory<M: verter_audit::observe::ObserveExec>(
    ctx: &dyn crate::resolver_core::HostRequestContext<M>,
    owner: &str,
) -> ResolvedMacroPayload {
    // Resolve the owner's `IndexedReady` through the request view `ctx` ONCE and
    // read EVERYTHING (carrier + raw source + whole-hash) from THIS snapshot, so
    // the cache key, the observed fact, the parsed template, and the slot-name
    // slice all see the SAME owner version (no host-current version mix under
    // churn).
    let Some(indexed) = ctx
        .ensure_indexed_ready_serve(owner)
        .map(|serve| serve.indexed)
    else {
        return ResolvedOutcome::Missing;
    };
    // Root the cached slot bundle to the owner's CONTENT so a content edit to the
    // `.svelte` misses the warm SLOTS entry.
    verter_type_engine::resolver_core::resolver_context::observe_fan_out(
        verter_session_query::facts::fact_cache::FactVersionRef::FileWholeHash {
            canonical_id: owner.into(),
            hash: indexed.whole_hash,
        },
    );
    // Read the typed carrier FROM THE SNAPSHOT — never a source-text scan, never
    // a separate host-current carrier read.
    let Some(artifact) = ctx.framework_parse_artifact(&indexed) else {
        return ResolvedOutcome::Missing;
    };
    let Some(parsed) = crate::typeinfo::adapters::svelte::svelte_parse(&artifact) else {
        return ResolvedOutcome::Missing;
    };

    let mut slots: Vec<AnalyzedSlotField> = Vec::new();
    collect_slot_elements(
        &parsed.template,
        indexed.raw_source.as_ref(),
        owner,
        &mut slots,
    );

    if slots.is_empty() {
        return ResolvedOutcome::Missing;
    }
    let dtos = MacroSurfaceDtos {
        slot_return_publications: vec![None; slots.len()],
        slots: Some(slots),
        ..Default::default()
    };
    ResolvedOutcome::Resolved(Arc::new(dtos))
}

/// Recursively collect `<slot>` elements from the template tree into slot
/// fields. Deduplicated by slot name (first-writer-wins). `raw_source` is the
/// owner's snapshot raw source (the slot-name slice indexes it directly);
/// `owner` is the owning component's canonical id — the resolution scope every
/// published binding display value is paired with.
fn collect_slot_elements(
    nodes: &[SvelteNode],
    raw_source: &str,
    owner: &str,
    out: &mut Vec<AnalyzedSlotField>,
) {
    for node in nodes {
        match node {
            SvelteNode::Element(element) => {
                if element.kind == SvelteElementKind::Intrinsic && element.name == "slot" {
                    let name =
                        slot_name(element, raw_source).unwrap_or_else(|| "default".to_string());
                    if !out.iter().any(|s| s.name == name) {
                        let bindings = slot_bindings(element, owner);
                        out.push(AnalyzedSlotField {
                            name,
                            is_required: false,
                            span: verter_span::Span::default(),
                            bindings,
                            // A markup `<slot>` element declares no authored
                            // props-object member list: honest typed miss.
                            props_anchor: verter_session_query::analysis::types::MacroAnchor::Unsupported(
                                verter_session_query::analysis::types::MacroAnchorUnsupported::NoMemberList,
                            ),
                            return_type: None,
                            payload: None,
                            return_expr_scope: None,
                            description: None,
                            tags: Vec::new(),
                        });
                    }
                }
                // A `<slot>` may nest fallback content; recurse into children.
                collect_slot_elements(&element.children, raw_source, owner, out);
            }
            SvelteNode::Block(block) => {
                collect_slot_block(block, raw_source, owner, out);
            }
            _ => {}
        }
    }
}

/// Recurse into a template block's child node runs (the primary body plus every
/// branch clause) collecting `<slot>` elements.
fn collect_slot_block(
    block: &verter_compiler::svelte::parser::template_ast::SvelteBlock,
    raw_source: &str,
    owner: &str,
    out: &mut Vec<AnalyzedSlotField>,
) {
    collect_slot_elements(&block.children, raw_source, owner, out);
    for clause in &block.clauses {
        collect_slot_elements(&clause.children, raw_source, owner, out);
    }
}

/// The slot name from a `<slot name="x">` element's `name` attribute, sliced
/// from the typed value span out of the owner's SNAPSHOT raw source. `None` when
/// the element has no `name` attribute (the default slot).
fn slot_name(
    element: &verter_compiler::svelte::parser::template_ast::SvelteElement,
    raw_source: &str,
) -> Option<String> {
    for attr in &element.attributes {
        if let SvelteAttributeKind::Plain { name, value, .. } = &attr.kind {
            if name == "name" {
                return value.as_ref().and_then(|v| slice_attr_value(raw_source, v));
            }
        }
    }
    None
}

/// The forwarded slot bindings: every plain attribute other than `name` becomes
/// a slot binding.
///
/// The binding VALUE displays as `any` — a DOCUMENTED, owner-decided
/// deprecated-path carve-out scoped to legacy-`<slot>` bindings ONLY (the slot
/// NAMES are precise; only the let:-binding values are loose). Precise
/// parse-domain forwarded-expression capture (typing each binding from its
/// `attr={expr}` forwarded expression through the shared engine) is a NAMED
/// FOLLOW-UP, ledgered by the discriminating `#[ignore]` test
/// `legacy_slot_let_binding_value_precision_is_a_followup` below — it asserts the
/// binding is PRECISE (not `any`) and is RED until the follow-up lands. Every
/// other Svelte surface stays precisely typed; this carve-out applies to nothing
/// else (mirroring the F12 `$$props` legacy-magic `any` exception).
///
/// The binding is locator-less (`payload: None`): a template `<slot>`
/// attribute has no authored TYPE position to address — never a fabricated
/// position. Value⇔scope pairing: the published display VALUE rides with its
/// resolution SCOPE — the owning component's canonical id (`owner`) — so even
/// the carve-out display satisfies the documented
/// [`AnalyzedSlotFieldBinding`] pairing invariant
/// (`type_annotation.is_some() <=> binding_expr_scope.is_some()`).
fn slot_bindings(
    element: &verter_compiler::svelte::parser::template_ast::SvelteElement,
    owner: &str,
) -> Vec<AnalyzedSlotFieldBinding> {
    element
        .attributes
        .iter()
        .filter_map(|attr| {
            let SvelteAttributeKind::Plain { name, .. } = &attr.kind else {
                return None;
            };
            if name == "name" {
                return None;
            }
            let type_annotation = Some("any".to_string());
            // Value⇔scope pairing: a published display value carries the
            // owning component's resolution scope; an unpublished value
            // carries no scope.
            let binding_expr_scope = type_annotation
                .as_ref()
                .map(|_| verter_type_expr::TypeExprScope::new(owner));
            Some(AnalyzedSlotFieldBinding {
                name: name.clone(),
                type_annotation,
                payload: None,
                binding_expr_scope,
                span: verter_span::Span::default(),
            })
        })
        .collect()
}

/// Slice a typed attribute value span out of the owner's SNAPSHOT raw source
/// (the value spans are SFC-absolute over the position-preserving source — the
/// SAME owner version the cache key + observed fact see).
fn slice_attr_value(
    raw_source: &str,
    value: &verter_compiler::svelte::parser::template_ast::SvelteAttributeValue,
) -> Option<String> {
    use verter_compiler::svelte::parser::template_ast::SvelteAttributeValue;
    let span = match value {
        SvelteAttributeValue::Text(span) => *span,
        // An expression / mixed `name={…}` slot name is not a static slot name.
        SvelteAttributeValue::Expression(_) | SvelteAttributeValue::Mixed(_) => return None,
    };
    raw_source
        .get(span.start as usize..span.end as usize)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// EMITS from the legacy `createEventDispatcher<E>` event map: navigate the
/// captured event-map type to its one-level object surface and normalize as
/// emits (the event-map property keys are the events; the property value is the
/// payload). Present only when provenance-validated (`dispatcher_events` is
/// `Some` only for a `svelte`-resolved dispatcher).
fn resolve_dispatcher<M: verter_audit::observe::ObserveExec>(
    ctx: &dyn ResolverContext<crate::resolver_core::HostCapabilities<M>>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner: &str,
    facts: Option<&SvelteFactObservations<'_>>,
) -> ResolvedMacroPayload {
    let Some(event_map) = facts.and_then(|facts| facts.dispatcher_events) else {
        return ResolvedOutcome::Missing;
    };
    // An UNRESOLVABLE event map records its typed reason (the enclosing
    // cold-compute scope publishes PARTIAL); a genuinely surface-less event
    // map stays the present-but-empty emits surface.
    let (surface, guarantee) = adopt_surface_claim(navigate_param_to_object_surface(
        ctx, dispatch, owner, event_map,
    ));
    let fields = surface
        .map(|surface| {
            emits_from_typeinfo_surface(
                ctx,
                dispatch,
                &macro_surface_shell(surface, AnalyzedMacroKind::DefineEmits, owner),
            )
        })
        .unwrap_or_default();
    let dtos = MacroSurfaceDtos {
        domain_guarantee: Some(guarantee),
        emits: Some(EmitsSurface {
            fields,
            index_signatures: Vec::new(),
        }),
        ..Default::default()
    };
    ResolvedOutcome::Resolved(Arc::new(dtos))
}

/// EMITS from the modern callback-prop event convention (a DERIVED,
/// NON-AUTHORITATIVE compatibility index — `$props` stays authoritative).
///
/// Svelte 5 replaced `createEventDispatcher` with callback props: a component
/// declares `onEvent` props the parent passes handlers to. There is no Events
/// generic on Svelte 5's `Component` type, so this index is derived
/// STRUCTURALLY from the `$props` object surface (resolved through the SHARED
/// engine in `Navigate`): a static prop key matching the `on${E}` convention
/// (a NON-EMPTY suffix `E` after the `on` prefix) whose value realises to a
/// FUNCTION-LIKE type contributes ONE event named `E` whose payload is the
/// callback's PARAMETERS directly (NO leading-event-name strip — that strip is
/// dispatcher-only). An arbitrary non-`on` function prop is NEVER mined. A
/// component with no `$props` type, or no `on*` function members, yields a
/// present-but-empty EMITS surface (the runes-event compatibility surface is
/// supported, even when no callback events exist).
fn resolve_callback_prop_events<M: verter_audit::observe::ObserveExec>(
    ctx: &dyn ResolverContext<crate::resolver_core::HostCapabilities<M>>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner: &str,
    facts: Option<&SvelteFactObservations<'_>>,
) -> ResolvedMacroPayload {
    let Some(props_type) = facts.and_then(|facts| facts.props_type) else {
        return ResolvedOutcome::Missing;
    };
    // An UNRESOLVABLE `$props()` source records its typed reason (the
    // enclosing cold-compute scope publishes PARTIAL); a resolvable props
    // type with no `on*` members stays the present-but-empty emits surface.
    let (surface, guarantee) = adopt_surface_claim(navigate_param_to_object_surface(
        ctx, dispatch, owner, props_type,
    ));
    let fields = surface
        .map(|surface| {
            callback_events_from_props_surface(dispatch, &surface, &props_type.locator, owner)
        })
        .unwrap_or_default();
    let dtos = MacroSurfaceDtos {
        domain_guarantee: Some(guarantee),
        emits: Some(EmitsSurface {
            fields,
            index_signatures: Vec::new(),
        }),
        ..Default::default()
    };
    ResolvedOutcome::Resolved(Arc::new(dtos))
}

/// Extract the callback-prop events from a resolved `$props` object surface: each
/// public member named `on${E}` (NON-EMPTY `E`) whose value realises to a
/// function-like type becomes a [`ResolvedEmitOccurrence`] named `E` whose payload is
/// the callback's parameters as a labelled tuple (every parameter — NO strip).
///
/// The value is function-like in two shapes:
///
/// - a BARE callable — a required prop `onselect: (r: Row) => void`, and a
///   member-OPTIONAL prop `onselect?: (r: Row) => void` (the `?` is carried by
///   the surface member `optional` flag, so the VALUE raises to a bare
///   `Function`, not a union);
/// - a callable arm of an EXPLICIT nullish UNION VALUE —
///   `onselect: ((r: Row) => void) | undefined` raises to
///   `Union([Function, Undefined])`, and the node-domain
///   `CallableNodeView::signature` (via `single_callable_arm`) strips the nullish
///   arm and pulls out the single callable. A nullish INTERSECTION
///   (`Fn & undefined` = `never`) is deliberately REFUSED, matching the shared
///   `realize_callable_member`.
fn callback_events_from_props_surface<M: verter_audit::observe::ObserveExec>(
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    surface: &TypeInfoSurface,
    return_base: &verter_type_expr::locators::AuthoredBodyLocator,
    owner: &str,
) -> Vec<ResolvedEmitOccurrence> {
    // Publication sink (DTO event payload tuples): the callable-arm decide and the
    // payload param selection are made ENTIRELY in the node domain through the
    // shared `CallableNodeView`; materialization happens ONCE at the terminal
    // `materialize_payload_tuple` sink (which constructs its own mint cap from
    // `ctx`). This normalizer calls NO mint verb and holds NO cap.
    let context = verter_type_engine::semantic_query::ProjectionReductionContext::published(
        verter_type_engine::semantic_query::ProjectionMode::Navigate,
    );
    let mut events: Vec<ResolvedEmitOccurrence> = Vec::new();
    for entry in surface.entries.iter() {
        let TypeInfoSurfaceEntry::Member(member) = entry else {
            continue;
        };
        if !member.visibility.is_public() {
            continue;
        }
        // Structural `on${E}` callback convention: `on` prefix + a NON-EMPTY
        // suffix. The suffix is the event name (NO strip applied to the payload).
        let Some(member_name) = member.published_name() else {
            continue;
        };
        let Some(event_name) = member_name.strip_prefix("on") else {
            continue;
        };
        if event_name.is_empty() {
            continue;
        }
        // The value MUST realize to a single FUNCTION-LIKE type. The node-domain
        // `single_callable_arm` (via `signature`) resolves the member's carrier(s)
        // through the shared structural-fact demand primitive, strips an EXPLICIT
        // nullish (`undefined` / `null`) arm an `onselect: ((r) => void) | undefined`
        // value carries, and REFUSES two distinct callable arms. (A
        // member-`?`-optional callback keeps its `?` on the surface `optional`
        // flag, so the value is a bare `Function` here.) `None` — a non-callable
        // prop (`onclick: string` / `label?: string`), or a union with no single
        // callable arm — is NOT an event.
        let view = CallableNodeView::new(dispatch, member.value);
        let Some(signature) = view.owning().signature(context) else {
            continue;
        };
        // Payload = the callback's PARAMETERS as a labelled tuple (ALL of them — a
        // callback prop's parameters ARE the event payload; there is no leading
        // event-name parameter to strip), materialized ONCE at the terminal sink
        // for DISPLAY ONLY (the by-name `render_type_expr_display` form — this
        // normalizer NEVER decides on the materialized value). The tuple is a
        // per-event SYNTHESIS over the callback's params — it has no flat
        // authored macro-payload position, so `payload` stays the honest `None`
        // (paired with a `None` scope); typed payload demand is host-raised
        // through the graph surface.
        let raw_params_carrier = signature.raw_params();
        let raw_params = raw_params_carrier.value();
        let payload_tuple = materialize_payload_tuple(dispatch, raw_params);
        let payload_type =
            crate::resolver_core::surface_projector::render_type_expr_display(&payload_tuple);
        // The payload SOURCE: the closed tuple over the SAME callback params,
        // projected in the node domain through the shared dispatch (leaf /
        // leaf-union element facts, order preserved; NO strip). `None` when
        // any param is richer than the closed element vocabulary.
        // The realized event's payload-tuple position is REQUIRED: params
        // richer than the closed element vocabulary have no faithful source,
        // so the position is the typed source-construction FAILURE — never a
        // fabricated `unknown` success.
        let payload_source = dispatch
            .closed_params_tuple_source(raw_params)
            .map(verter_type_expr::facts::SourcePosition::Present)
            .or_else(|| {
                Some(verter_type_expr::facts::SourcePosition::Present(
                    verter_type_expr::facts::SemanticTypeSource::Projected(
                        verter_type_expr::facts::ProjectedTypeFact::CallableOccurrence {
                            base: return_base.clone(),
                            occurrence: verter_type_expr::facts::CallableOccurrenceHandle::member(
                                member.value.0,
                                From::from([member_name.to_string()]),
                            ),
                            projection:
                                verter_type_expr::facts::CallableOccurrenceProjection::Parameters {
                                    first_param: 0,
                                },
                        },
                    ),
                ))
            })
            .unwrap_or(verter_type_expr::facts::SourcePosition::Failed(
                verter_type_expr::facts::SemanticSourceFailure::UnrepresentableRequiredPayload,
            ));
        let payload_publication = resolved_emit_payload_publication(&payload_source, None);
        let payload_value =
            crate::typeinfo::framework_surface::results::NamedTypeMemberOutput::emit_payload(
                dispatch,
                owner,
                &payload_source,
            );
        let return_position = verter_type_expr::facts::SourcePosition::Present(
            verter_type_expr::facts::SemanticTypeSource::Projected(
                verter_type_expr::facts::ProjectedTypeFact::CallableOccurrence {
                    base: return_base.clone(),
                    occurrence: verter_type_expr::facts::CallableOccurrenceHandle::member(
                        member.value.0,
                        From::from([member_name.to_string()]),
                    ),
                    projection: verter_type_expr::facts::CallableOccurrenceProjection::Return,
                },
            ),
        );
        let return_publication = TypePublication::from_source_position(
            &return_position,
            ResolutionExactness::ExactConcrete,
            ResolutionProvenance::FrameworkSurface,
            Arc::from([]),
            None,
            &PublicationPolicy::exact_only(),
        );
        let member_scope = crate::typeinfo::framework_surface::scope::member_value_expr_scope(
            dispatch, member, owner,
        );
        events.push(ResolvedEmitOccurrence {
            id: verter_type_expr::facts::ResolvedEmitOccurrenceId::new(
                verter_type_expr::facts::CallableOccurrenceHandle::member(
                    member.value.0,
                    From::from([member_name.to_string()]),
                ),
                0,
            ),
            name: event_name.to_string(),
            span: member
                .name_span
                .as_ref()
                .map(|origin| origin.span)
                .unwrap_or_default(),
            declaration: member.name_span.clone(),
            payload_type,
            payload: None,
            payload_expr_scope: None,
            description: None,
            tags: Vec::new(),
            payload_source,
            payload_value,
            payload_publication,
            return_publication: Some(return_publication),
            return_publication_scope: Some(member_scope),
        });
    }
    events
}

/// Materialize a Svelte callback-event payload tuple from NODE-DOMAIN params — a
/// GENUINE decide-free terminal one-shot sink (the Svelte-cap twin of the Vue
/// `vue_exec::normalize::materialize_payload_tuple`). Each `param.ty` node is
/// minted ONCE through the sealed Svelte output capability into a labelled
/// `TupleElement` that preserves the param's name / optional / rest; the result
/// is the payload `TypeExpr::Tuple`. It makes NO decision on any materialized
/// value (no branch / match / shape-extract), takes NO `&TypeExpr` param (node
/// ids + the active `ctx`), and lives inside the Svelte cap's
/// `pub(in …::svelte_exec)` mint scope. The mint cap is constructed INTERNALLY
/// from `ctx` (the `raise_member_value` pattern) — a cap is a mint AUTHORITY and
/// must not cross the boundary from the non-terminal caller. A callback prop has
/// NO leading event-name param, so ALL params enter the tuple (no `[1..]` skip).
///
/// Materialization is POSITION-PRESERVING: the params are `.map`ped (never
/// `filter_map`ped), so a param whose node does not materialize keeps its tuple
/// SLOT with the opaque `Unknown` raise-miss value instead of shifting the
/// subsequent payload elements. This does not arise in practice — the realized
/// signature's param nodes ARE the callback's own declared parameter types, which
/// all materialize — so the fallback is position-safety robustness only.
pub(in crate::typeinfo::framework_surface::svelte_exec) fn materialize_payload_tuple<
    M: verter_audit::observe::ObserveExec,
>(
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    params: &[verter_type_engine::semantic_query::FunctionParam],
) -> TypeExpr {
    use verter_type_expr::TupleElement;
    // Construct the mint cap INTERNALLY from the active `ctx` (the
    // `raise_member_value` pattern): a cap is a genuine mint AUTHORITY that must
    // not cross into a `TypeExpr`-producing sink from the non-terminal caller.

    let cap = TypeinfoSvelteSurfaceOutputCap::new(dispatch);
    let elements = params
        .iter()
        .map(|param| {
            // Position-preserving: mint the param's `ty` node ONCE; a node that
            // does not materialize keeps its tuple SLOT with an exact empty
            // `Unknown` (DISPLAY robustness only — the seam notes a
            // present-but-unraisable failure as an `OutputMaterializationLoss`
            // non-cacheable read, so the payload is never admitted complete). A
            // declared param's `ty` always mints, so the fallback is robustness
            // only.
            let ty = cap
                .materialize_output_type_expr(param.ty)
                .map(|raised| raised.into_type_expr(cap.authority()))
                .unwrap_or_else(|| TypeExpr::Unknown(UnknownValue::missing_output()));
            TupleElement {
                // Node-domain `FunctionParam.name` (`Option<Arc<str>>`) → the
                // display-facing tuple `label` (`Option<String>`).
                label: param.name.as_ref().map(|n| n.to_string()),
                ty,
                optional: param.optional,
                rest: param.rest,
            }
        })
        .collect();
    TypeExpr::Tuple {
        elements,
        readonly: false,
    }
}

/// Follow the transparent `Alias` chain (bounded) to the node that actually
/// renders. A non-`Alias` node (or an unresolved id) is returned as-is.
fn follow_alias_chain(store: &SemanticGraphStore, mut id: SemanticNodeId) -> SemanticNodeId {
    for _ in 0..16 {
        match store.read_in_scope(id).as_deref() {
            Some(SemanticNodeData::Alias(target)) => id = *target,
            _ => return id,
        }
    }
    id
}

/// The display node used for an instance-export member's `type_annotation`
/// sidecar. A FUNCTION-valued export reduces to a call-signature-ONLY object
/// node, which the shared graph display renders in its guarded object COLON
/// form (`{ (): void }`). An exported function member reads idiomatically as an
/// arrow (`focus: () => void`) — exactly how a property whose value is a
/// `Function` node renders (`u2_display_projection_guards`). Unwrap a pure
/// call-signature-only object (no properties, no construct / index signatures,
/// exactly one call signature resolving to a `Function`) to that lone
/// `Function` node so the display sidecar renders the arrow form; every other
/// shape is returned unchanged. This is a DISPLAY-ONLY choice — the shallow
/// member vocabulary (`Self::value`) continues to classify the reduced node.
fn instance_export_display_node(
    store: &SemanticGraphStore,
    node: SemanticNodeId,
) -> SemanticNodeId {
    let resolved = follow_alias_chain(store, node);
    if let Some(SemanticNodeData::Object(surface)) = store.read_in_scope(resolved).as_deref() {
        if surface.positive_members().is_empty()
            && surface.construct_signatures().is_empty()
            && surface.index_signatures().is_empty()
            && !surface.has_known_index_signature()
            && surface.keyspace().is_none()
            && surface.call_signatures().len() == 1
        {
            let sig = surface.call_signatures()[0];
            if matches!(
                store
                    .read_in_scope(follow_alias_chain(store, sig))
                    .as_deref(),
                Some(SemanticNodeData::Signature { .. })
            ) {
                return sig;
            }
        }
    }
    node
}

/// Resolve one exact owner-qualified Svelte value export into the shared named
/// member DTO. Instance-surface and module-declaration projectors use this
/// single resolver so aliases preserve their public name while `typeof`
/// targets the captured local [`verter_type_expr::DeclBindingKey`].
pub(crate) fn resolve_svelte_value_export_member<M: verter_audit::observe::ObserveExec>(
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner: &str,
    exported_name: &str,
    binding_key: &verter_type_expr::DeclBindingKey,
    source_span: Option<verter_span::Span>,
) -> crate::typeinfo::framework_surface::results::NamedTypeMember {
    use crate::typeinfo::framework_surface::results::{NamedTypeMember, NamedTypeMemberOutput};

    let read = dispatch.execute_read(dispatch.typeof_key_for(
        ValueRootKey {
            scope: ScopeId::file(Arc::from(owner), binding_key.owner),
            name: verter_type_expr::OwnedStr::from(binding_key.name.clone()),
        },
        ProjectionReductionContext::published(ProjectionMode::Expanded),
    ));
    verter_type_engine::request_context::observe_component_meta_read_suppress(&read);

    let node = match *read.value() {
        QueryResult::Value(node) | QueryResult::Recursive(node) => Some(node),
        QueryResult::Error(_) => None,
    };
    let (value, type_annotation, type_references) = node.map_or((None, None, Vec::new()), |node| {
        let context = ProjectionReductionContext::published(ProjectionMode::Expanded);
        let reduced = dispatch.reduce_output_node_with_context(node, context);
        if reduced.result_is_partial() {
            verter_type_engine::request_context::mark_request_result_partial();
        }
        // The projected surface DECLARES this binding, so it cannot name the
        // binding's own nominal identity: a `unique symbol` export rendered
        // as `export declare const TOKEN: typeof TOKEN` would be a
        // self-referential annotation the checker rejects outright. The
        // declaration-context projection for a nominal export is the
        // AUTHORED spelling — `unique symbol` — which preserves the public
        // API's nominal distinction (`typeof TOKEN` stays assignable to
        // `typeof TOKEN` and to nothing else); widening to `symbol` here
        // would make every exported token interchangeable.
        //
        // That projection belongs to the DECLARING export alone. A carrier
        // whose declaring identity names a DIFFERENT declaration (`export
        // const A: typeof EXT_TOKEN = EXT_TOKEN`, `export const k =
        // Tokens.A`) must keep the precise reference spelling AND its
        // reference retention — `export declare const A: unique symbol`
        // would mint a FRESH nominal type the source never declared, strand
        // the consumer's `A`-to-`EXT_TOKEN` assignability, and drop the
        // import the rendered `typeof` names. So the `unique symbol` arm
        // fires only when the carrier's declaring identity IS this binding
        // (same file, same owner, same symbol, no member path); everything
        // else falls through to the display + reference-retention path
        // below, where the carrier's AUTHORED head renders and its lexical
        // root is retained. Structural questions (the shallow member
        // output) still take the widened inhabitant through the one shared
        // widen helper, and the declaring identity stays on the graph for
        // the relation authority.
        let graph = dispatch.graph();
        let is_declaring_export = reduced
            .node()
            .and_then(|node| graph.read(node))
            .ok()
            .as_deref()
            .and_then(|data| data.typeof_nominal_identity())
            .is_some_and(|identity| {
                identity.member_path.is_empty()
                    && identity.canonical_id.as_ref() == owner
                    && identity.owner == binding_key.owner
                    && identity.symbol == binding_key.name
            });
        if is_declaring_export {
            // `unique symbol` names a builtin — no references to retain.
            // Collecting off the carrier's AUTHORED head would instead retain
            // the export's OWN name as an import of the surface that declares
            // it.
            let widened = dispatch.owning().widened_nominal_typeof(reduced.node_id());
            let shallow =
                verter_type_engine::project_semantic_dispatch::raise::node_shallow_member_output_with_dispatch(
                    dispatch,
                    widened.value().unwrap_or_else(|| reduced.node_id()),
                )
                .map(NamedTypeMemberOutput::from_raised_shallow)
                .unwrap_or(NamedTypeMemberOutput::Opaque);
            return (Some(shallow), Some("unique symbol".to_string()), Vec::new());
        }
        // The widened carrier owns the member node for the rest of this read.
        let widened = dispatch.owning().widened_nominal_typeof(reduced.node_id());
        let member_node = widened.value().unwrap_or_else(|| reduced.node_id());
        let shallow =
            verter_type_engine::project_semantic_dispatch::raise::node_shallow_member_output_with_dispatch(
                dispatch,
                member_node,
            )
            .map(NamedTypeMemberOutput::from_raised_shallow)
            .unwrap_or(NamedTypeMemberOutput::Opaque);
        // A NON-declaring nominal carrier renders its AUTHORED head (`typeof
        // EXT_TOKEN` / `typeof Tokens.A`) — the precise type — so the display
        // and the retained references read the carrier, not the widened
        // primitive that backed the shallow output.
        let display_node = if reduced
            .node()
            .and_then(|node| graph.read(node))
            .is_ok_and(|data| data.typeof_nominal_identity().is_some())
        {
            reduced.node_id()
        } else {
            instance_export_display_node(graph.store(), member_node)
        };
        // The dispatcher holds this graph's construction lane.
        let type_annotation: Option<String> =
            verter_type_engine::semantic_query::display::display_in_scope(
                graph.store(),
                &SemanticQueryValue::TypeNode(display_node),
                DisplayNeeds::empty(),
            )
            .map(Into::into);
        let mut reference_names = rustc_hash::FxHashSet::default();
        crate::resolver_core::component_meta_registry::collect_node_ref_names(
            dispatch,
            display_node,
            &mut reference_names,
        );
        let mut type_references: Vec<_> = reference_names.into_iter().collect();
        type_references.sort();
        (Some(shallow), type_annotation, type_references)
    });

    NamedTypeMember {
        name: exported_name.to_string(),
        is_optional: false,
        value,
        type_annotation,
        type_references,
        source_span,
    }
}

/// EXPOSE from the exported instance-script members. Each export is a named
/// member of the public instance; the member type stays a shallow `Ref` to the
/// exported binding (shallow-by-default — the consumer re-resolves on demand).
fn resolve_instance_exports<M: verter_audit::observe::ObserveExec>(
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner: &str,
    facts: Option<&SvelteFactObservations<'_>>,
) -> ResolvedMacroPayload {
    use crate::typeinfo::framework_surface::results::ExposeSurface;
    let Some(facts) = facts else {
        return ResolvedOutcome::Missing;
    };
    if facts.instance_exports.is_empty() {
        return ResolvedOutcome::Missing;
    }
    let members = facts
        .instance_exports
        .iter()
        .map(|export| {
            resolve_svelte_value_export_member(
                dispatch,
                owner,
                &export.exported_name,
                &export.binding_key,
                Some(export.source_span),
            )
        })
        .collect();
    let dtos = MacroSurfaceDtos {
        expose: Some(ExposeSurface { members }),
        ..Default::default()
    };
    ResolvedOutcome::Resolved(Arc::new(dtos))
}

/// The object types the script of a Svelte component declares its members in,
/// each resolved one level deep.
///
/// This tells where a member is written and what type it is written with.
/// Which members the component has is the component metadata's answer: it also
/// covers props with no written type, snippets, slots and exports.
#[derive(Debug, Clone, Default)]
pub struct SvelteDeclaredSurfaces {
    /// The type of the `$props()` declaration. `None` when none is written or
    /// it is no object type.
    pub props: Option<TypeInfoSurface>,
    /// The event map of `createEventDispatcher<E>()`. `None` when none is
    /// written or it is no object type.
    pub events: Option<TypeInfoSurface>,
}

impl crate::VerterHost {
    /// Resolve the types the script of the Svelte component `canonical`
    /// declares its props and dispatched events with.
    ///
    /// Empty for a file that is no loaded Svelte component, and on a host that
    /// does not admit the Svelte adapter.
    ///
    /// # Errors
    ///
    /// [`UnsettledInput`](crate::typeinfo::UnsettledInput) when no current
    /// store view settles.
    pub fn svelte_declared_surfaces(
        &self,
        canonical: &str,
    ) -> Result<SvelteDeclaredSurfaces, crate::typeinfo::UnsettledInput> {
        let current_view = crate::typeinfo::current_store_view_for_query(self)?;
        let overlay = Arc::new(crate::resolver_core::CanonicalCompletionOverlay::new());
        Ok(
            verter_audit::specialise!(crate::capture::installed_mode() => M, {
                let ctx = crate::resolver_core::HostResolverContext::<'_, M>::from_current_in(
                    self,
                    &current_view,
                    overlay,
                );
                declared_surfaces_with_ctx(&ctx, canonical)
            }),
        )
    }
}

fn declared_surfaces_with_ctx<M: verter_audit::observe::ObserveExec>(
    ctx: &dyn crate::resolver_core::HostRequestContext<M>,
    owner: &str,
) -> SvelteDeclaredSurfaces {
    let evidence = ctx.svelte_script_facts(owner);
    let observations = match &evidence {
        ScriptFactEvidence::Exact(exact) => SvelteFactObservations::exact(exact.facts()),
        ScriptFactEvidence::Partial(partial) => {
            SvelteFactObservations::conservative(partial.conservative_svelte_observations())
        }
        ScriptFactEvidence::Unavailable(_) | ScriptFactEvidence::NotApplicable(_) => {
            return SvelteDeclaredSurfaces::default();
        }
    };
    let dispatch = verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch::new(ctx);
    let resolve = |payload: Option<&AuthoredTypePayloadRef>| {
        adopt_surface(navigate_param_to_object_surface(
            ctx, &dispatch, owner, payload?,
        ))
    };
    SvelteDeclaredSurfaces {
        props: resolve(observations.props_type),
        events: resolve(observations.dispatcher_events),
    }
}

#[cfg(test)]
#[path = "svelte_exec_tests.rs"]
mod tests;
