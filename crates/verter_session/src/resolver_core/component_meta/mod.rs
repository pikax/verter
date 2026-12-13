use std::collections::BTreeSet;

use rustc_hash::FxHashSet;
use verter_session_query::analysis::component_meta::ResolvedTypeAnalysis;
use verter_session_query::analysis::types::{
    AnalyzedImport, AnalyzedMacro, AnalyzedMacroKind, MacroTypeDep,
};

use crate::resolver_core::{resolve_type_declaration, DeclarationMetadataResolver};
use verter_session_query::declarations::metadata::ResolvedTypeDeclaration;
use verter_session_query::facts::fact_cache::FactVersionRef;

mod cold_resolver;
mod direct_macro;
mod native_props;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod native_props_rehome_contract_tests;

pub(crate) use native_props::named_native_props_outcome;
pub use native_props::{NativePropProjectionCache, ResolvedNativeProp, ResolvedNativePropsOutcome};

pub use cold_resolver::resolve_component_meta_parts;
pub(crate) use direct_macro::imported_registry_seed_can_skip_refresh;

/// Collect owner-qualified lexical demands for bindings exposed by macros.
/// Each demand is the analyzer-resolved `DeclBindingKey` stored on the
/// field — the exact `(owner, name)` `RootBindingIndex` proved at
/// `OwnerNaturalScope`, not the `defineExpose` use-scope. An instance
/// exposure that names a module parent therefore demands that parent, not
/// a fabricated instance-owned key that admission would have to remap.
///
/// Demands the field's REFERENCED LOCAL BINDING
/// (`AnalyzedExposeField::resolved_binding_key`), never the exposed
/// property key: `defineExpose({ public: local })` must demand `local` (the
/// value expression's identifier), which is the only one of the two that
/// can actually resolve to a visible declaration — `public` is not itself a
/// local binding. A field with NO referenced binding (a method, a
/// non-identifier value, or a `Global`/`Indeterminate` identifier) demands
/// nothing at all — never a demand keyed on the property key, which could
/// accidentally collide with an unrelated same-named binding elsewhere in
/// scope.
pub fn collect_requested_binding_demands(
    macros: &[AnalyzedMacro],
) -> BTreeSet<verter_type_expr::DeclBindingKey> {
    macros
        .iter()
        .flat_map(|mac| {
            mac.expose_fields
                .iter()
                .filter_map(|field| field.resolved_binding_key().cloned())
        })
        .collect()
}

/// Collect the local-value-declaration keys a runtime-constructor position
/// resolved to (`ConstructorBindingOutcome::Local`) across every macro's
/// `prop_fields` and, when present, the Options-API `props:` object.
///
/// Unlike [`collect_requested_binding_demands`], these keys are ALREADY
/// PROVEN local by the owner-aware `RootBindingIndex`
/// (`verter_semantic::analysis::root_binding_index`) — no second
/// name-visibility re-derivation applies to them (see
/// the binding-index design,
/// "Consumer wiring"). The caller feeds the result directly into
/// `expand_macro_types_impl_with_expander`'s `binding_entries` — the same
/// shared local-value-type-expansion primitive `defineExpose` bindings
/// resolve through — never through `component_meta_binding_type_entries`,
/// which re-derives Local-vs-Import visibility for a DIFFERENT field kind
/// and would be a second, potentially-diverging binding-resolution engine
/// for a question this index already answered authoritatively.
pub fn collect_local_constructor_binding_keys(
    macros: &[AnalyzedMacro],
    options_api: Option<&verter_session_query::analysis::types::AnalyzedOptionsApi>,
) -> BTreeSet<verter_type_expr::DeclBindingKey> {
    fn local_key(
        entry: &verter_type_expr::ConstructorBindingEntry,
    ) -> Option<verter_type_expr::DeclBindingKey> {
        match &entry.resolution {
            verter_type_expr::ConstructorBindingOutcome::Local(key) => Some(key.clone()),
            _ => None,
        }
    }

    let from_macros = macros.iter().flat_map(|mac| {
        mac.prop_fields
            .iter()
            .flat_map(|field| field.constructor_bindings.iter().filter_map(local_key))
    });
    let from_options = options_api.into_iter().flat_map(|opts| {
        opts.props
            .iter()
            .flat_map(|prop| prop.constructor_bindings.iter().filter_map(local_key))
    });
    from_macros.chain(from_options).collect()
}

#[cfg(test)]
mod collect_local_constructor_binding_keys_tests {
    use super::collect_local_constructor_binding_keys;
    use std::collections::BTreeSet;
    use verter_session_query::analysis::types::{
        AnalyzedMacro, AnalyzedMacroKind, AnalyzedOptionsApi, AnalyzedOptionsProp,
        AnalyzedPropField, TypeResolutionSource,
    };
    use verter_type_expr::{ConstructorBindingEntry, ConstructorBindingOutcome, DeclBindingKey};

    fn constructor_prop_field(
        name: &str,
        constructor_bindings: Vec<ConstructorBindingEntry>,
    ) -> AnalyzedPropField {
        AnalyzedPropField {
            name: name.to_string(),
            is_optional: true,
            span: verter_span::Span::new(0, 0),
            type_annotation: None,
            payload: None,
            type_expr_scope: None,
            description: None,
            tags: Vec::new(),
            resolution_source: TypeResolutionSource::Rust,
            resolution_error: None,
            declared_in_macro_type_arg: true,
            constructor_bindings,
        }
    }

    fn define_props_macro(prop_fields: Vec<AnalyzedPropField>) -> AnalyzedMacro {
        AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: verter_type_expr::TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: false,
            type_references: Vec::new(),
            binding_name: None,
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields,
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: Vec::new(),
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: verter_span::Span::new(0, 0),
        }
    }

    /// The "bridge" this test exercises: `RootBindingIndex`-proven `Local`
    /// constructor keys collected from a macro's `prop_fields`, threaded
    /// (by the caller, `compute_evaluated_types_from_owner_context_with_ctx`)
    /// directly into `expand_macro_types_impl_with_expander`'s
    /// `BindingExpansionEntry` demand list. The full session/host-backed
    /// integration is out of scope for a pure-function unit test; this
    /// pins the collection half of that bridge.
    #[test]
    fn collects_local_keys_from_macro_prop_fields_only() {
        let owner = verter_type_expr::TopLevelOwnerId::module(0);
        let key = DeclBindingKey::new(owner, "String");
        let macros = vec![define_props_macro(vec![constructor_prop_field(
            "label",
            vec![ConstructorBindingEntry {
                identity: verter_type_expr::RuntimeConstructorIdentity::String,
                resolution: ConstructorBindingOutcome::Local(key.clone()),
            }],
        )])];
        let collected = collect_local_constructor_binding_keys(&macros, None);
        assert_eq!(collected, BTreeSet::from([key]));
    }

    #[test]
    fn global_and_indeterminate_entries_are_excluded() {
        let macros = vec![define_props_macro(vec![constructor_prop_field(
            "label",
            vec![
                ConstructorBindingEntry {
                    identity: verter_type_expr::RuntimeConstructorIdentity::String,
                    resolution: ConstructorBindingOutcome::Global,
                },
                ConstructorBindingEntry {
                    identity: verter_type_expr::RuntimeConstructorIdentity::Number,
                    resolution: ConstructorBindingOutcome::Indeterminate,
                },
            ],
        )])];
        assert!(collect_local_constructor_binding_keys(&macros, None).is_empty());
    }

    #[test]
    fn collects_local_keys_from_options_api_props_too() {
        let owner = verter_type_expr::TopLevelOwnerId::module(0);
        let key = DeclBindingKey::new(owner, "Array");
        let options_api = AnalyzedOptionsApi {
            props: vec![AnalyzedOptionsProp {
                name: "items".to_string(),
                span: verter_span::Span::new(0, 0),
                type_constructor: None,
                is_required: false,
                has_default: false,
                default_value: None,
                type_annotation: None,
                payload: None,
                type_expr_scope: None,
                description: None,
                tags: Vec::new(),
                constructor_bindings: vec![ConstructorBindingEntry {
                    identity: verter_type_expr::RuntimeConstructorIdentity::Array,
                    resolution: ConstructorBindingOutcome::Local(key.clone()),
                }],
            }],
            ..Default::default()
        };
        let collected = collect_local_constructor_binding_keys(&[], Some(&options_api));
        assert_eq!(collected, BTreeSet::from([key]));
    }

    #[test]
    fn no_macros_no_options_api_is_empty() {
        assert!(collect_local_constructor_binding_keys(&[], None).is_empty());
    }
}

#[derive(Debug, Clone, Default)]
pub struct ComponentMetaEvalOutputs {
    pub evaluated_types:
        Option<verter_session_query::analysis::type_expand::ExpandedComponentTypes>,
    pub tracked_dependencies: BTreeSet<String>,
    /// Step 9.1 / D32: surface-id sidecar captured during the
    /// `expand_macro_types_impl_with_expander` closure run. None when
    /// audit is off; populated in lock-step with `evaluated_types`'s
    /// per-FieldKind output vectors when audit is on. Consumed by
    /// `compute_component_meta_state_inner` and stored on
    /// `ResolvedComponentMetaState.surface_identities`.
    pub surface_identities: Option<crate::meta_resolve::SurfaceNodeIdentities>,
}

#[derive(Debug, Clone)]
pub struct ResolvedTypeRegistryMeta {
    pub name: String,
    pub declaration: ResolvedTypeDeclaration,
}

/// Resolved per-macro metadata: declaration identity, authority/provenance
/// gating, and the native-only `native_props` carrier.
///
/// The published props/emits/slots/exposed surface is NOT carried here. Those
/// derive solely from the typeinfo macro-surface path
/// ([`crate::VerterHost::vue_macro_dtos`]); [`component_meta_resolved_macros`]
/// sources `ResolvedMacroInput.{props,emits,slots,exposed}` from that path
/// keyed on the admitted macro index. `ResolvedMacroMeta` exists to (1) gate
/// which macro indices contribute (the `surface_is_authoritative` /
/// `type_references` filter consumed by the materialiser and the
/// `component_meta_resolved_macros` adapter), (2) carry declaration identity +
/// JSDoc for the registry seed, and (3) carry `native_props` (the
/// private/protected class-member visibility surface with a real FFI/proto/JS
/// consumer that the typeinfo surface does not cover).
#[derive(Debug, Clone)]
pub struct ResolvedMacroMeta {
    pub macro_index: usize,
    pub macro_kind: AnalyzedMacroKind,
    pub type_name: String,
    pub import_source: String,
    pub surface_is_authoritative: bool,
    pub declaration: ResolvedTypeDeclaration,
    pub native_props: Vec<ResolvedNativeProp>,
    pub jsdoc: Option<ResolvedJsdocBlock>,
}

/// The combined imported-macro resolution: declaration identity plus the
/// component-meta-owned native visibility rows.
#[derive(Debug, Clone)]
pub struct ResolvedImportedMacroSurface {
    pub declaration: ResolvedTypeDeclaration,
    pub native_props: Vec<ResolvedNativeProp>,
}

#[derive(Debug, Clone, verter_no_typeexpr::NoTypeExpr)]
pub struct ResolvedJsdocBlock {
    pub description: Option<String>,
    pub tags: Vec<ResolvedJsdocTag>,
}

#[derive(Debug, Clone, verter_no_typeexpr::NoTypeExpr)]
pub struct ResolvedJsdocTag {
    pub name: String,
    pub text: Option<String>,
    pub raw_type: Option<String>,
    pub subject_name: Option<String>,
    /// The SEALED resolved-type output snapshot (display + captured wire-node
    /// graph), materialised at the producer boundary
    /// (`host_manage::jsdoc_resolve`) — never a raw `TypeExpr`. Persisted on
    /// the `ComponentMetaResultDb` value and re-interned into the proto graph
    /// at conversion time.
    pub resolved_type: Option<verter_protocol::graph::snapshot::ResolvedJsdocTypeOutput>,
}

#[derive(Debug, Clone)]
pub struct ResolvedComponentMetaParts {
    pub resolved_macros: Vec<ResolvedMacroMeta>,
    pub resolved_type_registry: Vec<ResolvedTypeAnalysis>,
    pub resolved_type_registry_meta: Vec<ResolvedTypeRegistryMeta>,
    pub evaluated_types:
        Option<verter_session_query::analysis::type_expand::ExpandedComponentTypes>,
    pub tracked_dependencies: BTreeSet<String>,
    pub fact_versions: Vec<FactVersionRef>,
    /// Step 9.1 / D32: surface-id sidecar. Populated when audit is on
    /// (vector-aligned with `evaluated_types`'s per-FieldKind output
    /// vectors); `None` when audit is off. Threaded down from
    /// `ComponentMetaEvalOutputs.surface_identities` so
    /// `compute_component_meta_state_inner` can store it on
    /// `ResolvedComponentMetaState.surface_identities` (Step 9.2's
    /// scoped origin export consumer).
    pub surface_identities: Option<crate::meta_resolve::SurfaceNodeIdentities>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentMetaResolutionPurpose {
    Full,
    Fallthrough,
}

/// Build the [`verter_semantic::analysis::component_meta::ResolvedMacroInput`]
/// set the `verter_semantic` component-meta extractor consumes, from the
/// component's framework-surface resolution
/// ([`crate::typeinfo::framework_surface::executor::resolve_requested_surfaces`]):
/// the same plan and producer reads the framework-surface wire operation
/// answers from, under the caller's request view.
///
/// The snapshot macro inventory is the sole index/order/cardinality authority.
/// An object-literal-only `defineExpose` with fields stays analyzer-owned and is
/// excluded by `raw_macro_surface_is_authoritative`; every other snapshot macro
/// contributes exactly one input in source order, built from the bundle its
/// producer answered. A macro with no requested surface reads contributes an
/// empty input; typed `defineOptions` retains its producer diagnostics. A component whose adapter
/// plans source families (Svelte) contributes one more input, after the
/// macros, built from those families' bundles.
///
/// `ResolvedMacroMeta` is intentionally absent from this API. Those rows carry
/// optional declaration identity/JSDoc enrichment for registry publication;
/// exact lexical ownership can legitimately produce no row for a module-script
/// declaration consumed by a setup-script macro. Optional metadata must never
/// gate the normalized DTO field authority.
///
/// Host state is reached through `&dyn ResolverContext` (the resolver-tier
/// seal): every producer read resolves through the ACTIVE context, so an
/// overlay session reads its overlay content (an overlay-added prop surfaces
/// here; it never leaks into a base-view read, which keys a distinct
/// `whole_hash`). The producers validate their own cached entries against the
/// same view and bubble their fact signatures into any active outer fact
/// tracer, keeping the outer component-meta cache entry correctly keyed — all
/// inside the single resolution engine. A partial producer answer reaches the
/// request-result completeness, so the enclosing component-meta result is
/// refused warm promotion (the no-poison invariant): a Vue macro's cold DTO
/// compute marks the request and bubbles its own completeness scope into the
/// caller's as it returns (a warm DTO hit is always complete), and a partial
/// Svelte source family is marked here.
pub(crate) fn component_meta_resolved_macros<M: verter_audit::observe::ObserveExec>(
    host: &crate::VerterHost,
    ctx: &dyn crate::resolver_core::HostRequestContext<M>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner_canonical: &str,
    snapshot_macros: &[AnalyzedMacro],
) -> Vec<verter_semantic::analysis::component_meta::ResolvedMacroInput> {
    let reads = declared_surface_reads(host, ctx, dispatch, owner_canonical, snapshot_macros);
    resolved_macro_inputs(&reads, snapshot_macros)
}

/// [`component_meta_resolved_macros`] for the component-meta compute that
/// publishes the macro surfaces: the one place that compute consumes its macro
/// bundles. Each published row of a type-argument macro is admitted through
/// the shared admission function, with the macro's type-argument node as its
/// parent. The bundle may come from the producer's cold compute or from its
/// cache, possibly warmed by another request; the rows and the parent are the
/// same either way, so the request's `PublishedField` edges do not depend on
/// cache state. The producer itself records none, so a cold bundle is never
/// recorded twice.
pub(crate) fn component_meta_published_macros<M: verter_audit::observe::ObserveExec>(
    host: &crate::VerterHost,
    ctx: &dyn crate::resolver_core::HostRequestContext<M>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner_canonical: &str,
    snapshot_macros: &[AnalyzedMacro],
) -> Vec<verter_semantic::analysis::component_meta::ResolvedMacroInput> {
    let reads = declared_surface_reads(host, ctx, dispatch, owner_canonical, snapshot_macros);
    admit_published_macro_rows(ctx, dispatch, owner_canonical, snapshot_macros, &reads);
    resolved_macro_inputs(&reads, snapshot_macros)
}

/// The producer read answering snapshot macro `macro_index` of `kind`.
fn vue_macro_read(
    reads: &[crate::typeinfo::framework_surface::executor::ProducerRead],
    macro_kind: AnalyzedMacroKind,
    macro_index: usize,
) -> Option<&crate::typeinfo::framework_surface::executor::ProducerRead> {
    use crate::typeinfo::node_refs::MemberProducer;
    reads.iter().find(|read| {
        matches!(
            read.producer,
            MemberProducer::VueMacro { kind, index }
                if kind == macro_kind && usize::try_from(index) == Ok(macro_index)
        )
    })
}

/// Admit the published rows of every macro bundle the owner's reads answered.
fn admit_published_macro_rows<M: verter_audit::observe::ObserveExec>(
    ctx: &dyn crate::resolver_core::HostRequestContext<M>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner_canonical: &str,
    snapshot_macros: &[AnalyzedMacro],
    reads: &[crate::typeinfo::framework_surface::executor::ProducerRead],
) {
    let Some(serve) = ctx.ensure_indexed_ready_serve(owner_canonical) else {
        return;
    };
    for (macro_index, mac) in snapshot_macros.iter().enumerate() {
        if raw_macro_surface_is_authoritative(mac) {
            continue;
        }
        if let Some(dtos) =
            vue_macro_read(reads, mac.kind, macro_index).and_then(|read| read.dtos())
        {
            crate::typeinfo::framework_surface::vue_exec::admit_published_macro_rows(
                dispatch,
                owner_canonical,
                serve.indexed.whole_hash,
                macro_index,
                mac,
                dtos,
            );
        }
    }
}

/// The extractor inputs built from the owner's producer reads.
fn resolved_macro_inputs(
    reads: &[crate::typeinfo::framework_surface::executor::ProducerRead],
    snapshot_macros: &[AnalyzedMacro],
) -> Vec<verter_semantic::analysis::component_meta::ResolvedMacroInput> {
    use crate::typeinfo::framework_surface::SvelteSurfaceSource;
    use crate::typeinfo::node_refs::MemberProducer;

    let mut inputs = Vec::new();
    for (macro_index, mac) in snapshot_macros.iter().enumerate() {
        if raw_macro_surface_is_authoritative(mac) {
            continue;
        }
        let mut input = empty_macro_input(macro_index);
        let read = vue_macro_read(reads, mac.kind, macro_index);
        if let Some(dtos) = read.and_then(|read| read.dtos()) {
            input.diagnostics = dtos.diagnostics.clone();
            // The lower-crate input rows carry the session-resolved SOURCE
            // POSITIONS alongside the analysis fields. Each normalized row's
            // authority supplies both the published source and its metadata.
            match mac.kind {
                AnalyzedMacroKind::DefineProps => {
                    input.props_guarantee = dtos.domain_guarantee.clone()
                }
                AnalyzedMacroKind::DefineEmits => {
                    input.events_guarantee = dtos.domain_guarantee.clone()
                }
                AnalyzedMacroKind::DefineSlots => {
                    input.slots_guarantee = dtos.domain_guarantee.clone()
                }
                AnalyzedMacroKind::DefineModel => {
                    input.models_guarantee = dtos.domain_guarantee.clone()
                }
                AnalyzedMacroKind::DefineExpose => {
                    input.exposed_guarantee = dtos.domain_guarantee.clone()
                }
                _ => {}
            }
            input.props = prop_inputs(dtos);
            input.emits = emit_inputs(dtos);
            input.slots = dtos.slot_fields().to_vec();
            input.slot_return_publications = dtos.slot_return_publications().to_vec();
            input.exposed = dtos
                .expose_fields()
                .iter()
                .map(
                    |row| verter_semantic::analysis::component_meta::ResolvedExposeInput {
                        field: row.analysis.clone(),
                        authority: row.authority.clone(),
                        authored_evidence: row.authored_evidence.clone(),
                    },
                )
                .collect();
        }
        inputs.push(input);
    }

    let mut sources: Vec<_> = reads
        .iter()
        .filter_map(|read| match read.producer {
            MemberProducer::Svelte(source) => Some((source, read)),
            MemberProducer::VueMacro { .. } => None,
        })
        .collect();
    if sources.is_empty() {
        return inputs;
    }
    // Callback-prop events precede dispatcher events: the public contract
    // groups a callback prop and a dispatcher event of one name as overloads
    // in this order. Every other family keeps its read order; each family
    // feeds its own lane, so only the events lane order moves.
    sources.sort_by_key(|(source, _)| *source != SvelteSurfaceSource::CallbackPropEvents);
    let mut native = empty_macro_input(snapshot_macros.len());
    for (source, read) in sources {
        if matches!(
            read.outcome,
            crate::typeinfo::framework_surface::executor::ProducerOutcome::Source(
                crate::typeinfo::framework_surface::ResolvedOutcome::Partial { .. }
            )
        ) {
            verter_type_engine::request_context::mark_request_result_partial();
        }
        let Some(dtos) = read.dtos() else {
            continue;
        };
        native.props.extend(prop_inputs(dtos));
        native.default_keys.extend(
            dtos.prop_defaults()
                .iter()
                .map(|default| default.key.clone()),
        );
        native.emits.extend(emit_inputs(dtos));
        native.slots.extend_from_slice(dtos.slot_fields());
        native
            .slot_return_publications
            .extend_from_slice(dtos.slot_return_publications());
        let lane = match source {
            SvelteSurfaceSource::RunesProps | SvelteSurfaceSource::LegacyExportLet => {
                &mut native.props_guarantee
            }
            SvelteSurfaceSource::CallbackPropEvents | SvelteSurfaceSource::LegacyDispatcher => {
                &mut native.events_guarantee
            }
            SvelteSurfaceSource::SnippetProps | SvelteSurfaceSource::LegacySlotInventory => {
                &mut native.slots_guarantee
            }
            SvelteSurfaceSource::Bindable | SvelteSurfaceSource::InstanceExports => continue,
        };
        verter_session_query::analysis::component_meta::MetadataFactGuarantee::absorb_option(
            lane,
            dtos.domain_guarantee.clone(),
        );
    }
    inputs.push(native);
    inputs
}

/// The producer reads of the owner's declared surface: props, emits and
/// slots, plus expose when a snapshot `defineExpose` is not analyzer-owned.
/// Empty when the owner is not a registered adapter's component carrier
/// (a plain script, a template, an adapter module) or the adapter resolves
/// no surfaces.
fn declared_surface_reads<M: verter_audit::observe::ObserveExec>(
    host: &crate::VerterHost,
    ctx: &dyn crate::resolver_core::HostRequestContext<M>,
    dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<
        '_,
        crate::resolver_core::HostCapabilities<M>,
    >,
    owner_canonical: &str,
    snapshot_macros: &[AnalyzedMacro],
) -> Vec<crate::typeinfo::framework_surface::executor::ProducerRead> {
    use verter_protocol::typeinfo::graph::FrameworkSurfaceKind;

    let Some(serve) = ctx.ensure_indexed_ready_serve(owner_canonical) else {
        return Vec::new();
    };
    let Some(admitted) = host
        .framework_registry()
        .component_carrier_profile(&serve.indexed.file_language)
    else {
        return Vec::new();
    };
    let registration = admitted.registration.as_ref();
    let crate::framework::registry::SurfaceRegistration::Adapter(adapter) = &registration.surface
    else {
        return Vec::new();
    };
    let mut requested = vec![
        FrameworkSurfaceKind::Props,
        FrameworkSurfaceKind::Emits,
        FrameworkSurfaceKind::Slots,
    ];
    if snapshot_macros.iter().any(|mac| {
        mac.kind == AnalyzedMacroKind::DefineExpose && !raw_macro_surface_is_authoritative(mac)
    }) {
        requested.push(FrameworkSurfaceKind::Expose);
    }
    if snapshot_macros
        .iter()
        .any(|mac| mac.kind == AnalyzedMacroKind::DefineOptions && mac.is_type_based)
    {
        requested.push(FrameworkSurfaceKind::Options);
    }
    let selector = crate::typeinfo::framework_surface::ResolvedComponentSelector {
        canonical: std::sync::Arc::from(owner_canonical),
        export: crate::typeinfo::framework_surface::ComponentExport::Default,
        framework_profile: admitted.profile.clone(),
    };
    crate::typeinfo::framework_surface::executor::resolve_requested_surfaces(
        adapter.as_ref(),
        &crate::framework::ctx::FrameworkAdapterCtx::new(registration, host),
        &selector,
        &requested,
        ctx,
        dispatch,
    )
    .reads
}

fn empty_macro_input(
    macro_index: usize,
) -> verter_semantic::analysis::component_meta::ResolvedMacroInput {
    verter_semantic::analysis::component_meta::ResolvedMacroInput {
        macro_index,
        diagnostics: Vec::new(),
        props: Vec::new(),
        emits: Vec::new(),
        slots: Vec::new(),
        slot_return_publications: Vec::new(),
        exposed: Vec::new(),
        default_keys: Vec::new(),
        props_guarantee: None,
        events_guarantee: None,
        slots_guarantee: None,
        models_guarantee: None,
        exposed_guarantee: None,
    }
}

fn prop_inputs(
    dtos: &crate::typeinfo::framework_surface::MacroSurfaceDtos,
) -> Vec<verter_semantic::analysis::component_meta::ResolvedPropInput> {
    dtos.prop_fields()
        .iter()
        .map(
            |row| verter_semantic::analysis::component_meta::ResolvedPropInput {
                field: row.analysis.clone(),
                authority: row.authority.clone(),
                authored_evidence: row.authored_evidence.clone(),
                callable_role: row.callable_role.clone(),
            },
        )
        .collect()
}

fn emit_inputs(
    dtos: &crate::typeinfo::framework_surface::MacroSurfaceDtos,
) -> Vec<verter_semantic::analysis::component_meta::ResolvedEmitInput> {
    dtos.emit_fields()
        .iter()
        .map(
            |row| verter_semantic::analysis::component_meta::ResolvedEmitInput {
                id: row.id.clone(),
                name: row.name.clone(),
                span: row.span,
                payload_type: row.payload_type.clone(),
                payload: row.payload.clone(),
                payload_expr_scope: row.payload_expr_scope.clone(),
                description: row.description.clone(),
                tags: row.tags.clone(),
                payload_source: row.payload_source.clone(),
                payload_publication: row.payload_publication.clone(),
                return_publication: row.return_publication.clone(),
                return_publication_scope: row.return_publication_scope.clone(),
            },
        )
        .collect()
}

pub fn component_meta_type_registry(
    resolved_type_registry: &[verter_session_query::analysis::component_meta::ResolvedTypeAnalysis],
) -> Vec<verter_session_query::analysis::component_meta::ResolvedTypeAnalysis> {
    let mut seen = FxHashSet::default();
    let mut registry = Vec::new();

    for entry in resolved_type_registry {
        if seen.insert(entry.name.clone()) {
            registry.push(entry.clone());
        }
    }

    registry
}

pub trait ComponentMetaResolverHost: DeclarationMetadataResolver {
    type Snapshot;
    type EvalContext;

    fn resolve_type_declaration(
        &self,
        dep_canonical: &str,
        owner: verter_type_expr::TopLevelOwnerId,
        requested_name: &str,
    ) -> ResolvedTypeDeclaration
    where
        Self: Sized,
    {
        resolve_type_declaration(self, dep_canonical, owner, requested_name)
    }

    fn snapshot_imports<'a>(&self, snapshot: &'a Self::Snapshot) -> &'a [AnalyzedImport];
    fn snapshot_macros<'a>(&self, snapshot: &'a Self::Snapshot) -> &'a [AnalyzedMacro];
    fn snapshot_macro_type_deps<'a>(&self, snapshot: &'a Self::Snapshot) -> &'a [MacroTypeDep];

    fn build_eval_outputs(
        &self,
        owner_canonical: &str,
        snapshot: &Self::Snapshot,
        eval_context: Option<&Self::EvalContext>,
        purpose: ComponentMetaResolutionPurpose,
    ) -> ComponentMetaEvalOutputs;

    fn projectable_owner_local_macro_roots(
        &self,
        _owner_canonical: &str,
        _mac: &AnalyzedMacro,
    ) -> Vec<String> {
        Vec::new()
    }

    /// Whether the macro's parsed type-argument payload carries a top-level
    /// (non-object-member) reference to `type_name` — the "direct" macro-dep
    /// classification, decided NODE-DOMAIN off the authored payload locator
    /// by graph-backed hosts. `None` = no parsed payload or no live graph
    /// representation; the caller falls back to the macro's
    /// `type_references` membership fact. The default is `None` because a
    /// host without a semantic graph cannot classify payload shape.
    fn macro_type_arg_has_direct_reference(
        &self,
        _owner_canonical: &str,
        _mac: &AnalyzedMacro,
        _type_name: &str,
    ) -> Option<bool> {
        None
    }

    /// Whether the resolved declaration at `canonical_source` lives in a
    /// component carrier of the OWNER's own framework adapter, under the
    /// host's single language-classification authority — the
    /// `defineProps<ImportedComponentProps>()` case whose imported component
    /// surface is authoritative. Never a path-suffix check. The default is
    /// `false`: a host without a classifier admits no carrier.
    fn declaration_source_is_owner_carrier(
        &self,
        _owner_canonical: &str,
        _canonical_source: &str,
    ) -> bool {
        false
    }

    fn has_projectable_owner_local_macro_surface(
        &self,
        owner_canonical: &str,
        mac: &AnalyzedMacro,
    ) -> bool {
        !self
            .projectable_owner_local_macro_roots(owner_canonical, mac)
            .is_empty()
    }

    /// Whether the owner-local root `(owner, root_name)` projects to a
    /// NON-EMPTY prepared macro surface for `macro_kind`.
    ///
    /// This is the authority gate for the cold resolver's owner-local arm: it
    /// pushes an authoritative [`ResolvedMacroMeta`] entry for the root iff
    /// this returns `true`. The published props/emits/slots/exposed surface
    /// itself is NOT projected here — it is owned by the typeinfo macro-surface
    /// path (`vue_macro_dtos`); this method only signals "does this owner-local
    /// root have a real surface to gate on", folding the prior emptiness check
    /// that inspected the projected props/emits/slots/exposed.
    fn owner_local_macro_root_has_surface(
        &self,
        _owner_canonical: &str,
        _owner: verter_type_expr::TopLevelOwnerId,
        _root_name: &str,
        _macro_kind: AnalyzedMacroKind,
    ) -> bool {
        false
    }

    fn resolve_native_props(
        &self,
        owner_canonical: &str,
        import_source: &str,
        exported_name: &str,
        tracked_deps: &mut BTreeSet<String>,
        resolution_deps: &mut BTreeSet<String>,
        cache: &mut NativePropProjectionCache,
    ) -> Option<Vec<ResolvedNativeProp>>;

    fn resolve_imported_macro_surface(
        &self,
        owner_canonical: &str,
        import_source: &str,
        exported_name: &str,
        tracked_deps: &mut BTreeSet<String>,
        resolution_deps: &mut BTreeSet<String>,
        cache: &mut NativePropProjectionCache,
    ) -> Option<ResolvedImportedMacroSurface>
    where
        Self: Sized,
    {
        let dep_canonical =
            self.resolve_type_dependency_canonical(owner_canonical, import_source)?;
        let declaration = self.resolve_type_declaration(
            dep_canonical.as_str(),
            verter_type_expr::TopLevelOwnerId::ordinary_file(),
            exported_name,
        );
        let native_props = self.resolve_native_props(
            owner_canonical,
            import_source,
            exported_name,
            tracked_deps,
            resolution_deps,
            cache,
        )?;
        Some(ResolvedImportedMacroSurface {
            declaration,
            native_props,
        })
    }

    fn resolve_jsdoc_block(
        &self,
        canonical_source: &str,
        span: verter_span::Span,
        expanded: bool,
        tracked_deps: &mut BTreeSet<String>,
    ) -> Option<ResolvedJsdocBlock>;

    /// Whether `canonical_id` is package-backed per the workspace's
    /// resolver classification (NOT a path-substring check on
    /// `node_modules`). Mirrors `ResolverContext::workspace_is_package_backed`
    /// at the component-meta-host trait layer so cold-resolver consumers
    /// can use the structural classifier without coupling to the
    /// `VerterHost`/`ResolverContext` surface.
    fn workspace_is_package_backed(&self, canonical_id: &str) -> bool;

    fn sync_transitive_macro_type_dependencies(
        &self,
        canonical_id: &str,
        tracked_deps: &BTreeSet<String>,
    );

    fn current_dependency_fact_versions(
        &self,
        canonical: &str,
        tracked_deps: &BTreeSet<String>,
    ) -> Vec<FactVersionRef>;
}

fn raw_macro_surface_is_authoritative(mac: &AnalyzedMacro) -> bool {
    match mac.kind {
        AnalyzedMacroKind::DefineProps
        | AnalyzedMacroKind::WithDefaults
        | AnalyzedMacroKind::DefineModel => false,
        AnalyzedMacroKind::DefineEmits => false,
        AnalyzedMacroKind::DefineSlots => false,
        // A type-based `defineExpose<T>({ ... })` carries doc supply on the
        // type-argument surface (span-sliced JSDoc), so the raw object-literal
        // field list alone is not authoritative; without a type argument the
        // analyzer's field list is the whole truth.
        AnalyzedMacroKind::DefineExpose => !mac.is_type_based && !mac.expose_fields.is_empty(),
        AnalyzedMacroKind::DefineOptions => false,
    }
}

fn skip_macro_declaration_metadata_for_purpose(purpose: ComponentMetaResolutionPurpose) -> bool {
    purpose == ComponentMetaResolutionPurpose::Fallthrough
}

fn placeholder_type_declaration(
    requested_name: &str,
    owner: verter_type_expr::TopLevelOwnerId,
    resolved_name: &str,
) -> ResolvedTypeDeclaration {
    ResolvedTypeDeclaration {
        requested_name: requested_name.to_string(),
        declaration_id: None,
        resolved_name: resolved_name.to_string(),
        canonical_source: String::new(),
        owner,
        span: verter_span::Span::default(),
        kind: verter_session_query::declarations::metadata::ResolvedDeclarationKind::Unknown,
        text: None,
    }
}

fn macro_kind_needed_for_fallthrough(kind: AnalyzedMacroKind) -> bool {
    matches!(
        kind,
        AnalyzedMacroKind::DefineProps
            | AnalyzedMacroKind::WithDefaults
            | AnalyzedMacroKind::DefineModel
            | AnalyzedMacroKind::DefineEmits
    )
}
