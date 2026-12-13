use super::*;
use std::sync::Arc;
use verter_session_query::analysis::types::AnalyzedExposeField;
use verter_type_expr::facts::{ClosedTypeFact, LeafTypeFact};
use verter_type_expr::locators::{AuthoredAnchor, LocatorSymbolSpace, MacroPayloadPosition};
use verter_type_expr::{
    AuthoredTypeEvidence, PrimitiveName, PublicationPolicy, ResolutionExactness,
    ResolutionProvenance, ResolvedTypeAuthority, TypePublication, TypedResolutionFailure,
};

/// A closed primitive-leaf source (the evaluated-source fixture analogue of a
/// lowered primitive annotation).
pub(crate) fn closed_leaf(primitive: PrimitiveName) -> SemanticTypeSource {
    SemanticTypeSource::Closed(ClosedTypeFact::Leaf(LeafTypeFact::Primitive(primitive)))
}

/// A closed named-reference leaf source.
pub(crate) fn closed_ref(name: &str) -> SemanticTypeSource {
    SemanticTypeSource::Closed(ClosedTypeFact::Leaf(LeafTypeFact::Ref(name.to_string())))
}

/// A closed string-literal leaf source.
pub(crate) fn closed_string(value: &str) -> SemanticTypeSource {
    SemanticTypeSource::Closed(ClosedTypeFact::Leaf(LeafTypeFact::StringLiteral(
        value.to_string(),
    )))
}

/// A deterministic test payload locator at `field_index` (the analyzer's
/// local-file anchor convention).
pub(crate) fn test_payload(field_index: u32) -> MacroPayloadLocator {
    MacroPayloadLocator {
        anchor: AuthoredAnchor {
            canonical_id: verter_type_expr::OwnedStr::from(""),
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            symbol: verter_type_expr::OwnedStr::from("default"),
            space: LocatorSymbolSpace::Value,
        },
        macro_index: 0,
        payload: MacroPayloadPosition::Field { field_index },
    }
}

/// The authored source a payload locator resolves to at this layer.
pub(crate) fn authored_source(field_index: u32) -> SemanticTypeSource {
    SemanticTypeSource::Authored(AuthoredBodyLocator::MacroPayload(test_payload(field_index)))
}

/// A synthesized tuple source: labeled leaf elements (the evaluated-source
/// fixture analogue of a materialized event-payload tuple).
pub(crate) fn synthesized_tuple(elements: &[(Option<&str>, LeafTypeFact)]) -> SemanticTypeSource {
    use verter_type_expr::facts::{
        FactOrLocator, ResolvedLocalShape, TupleElementFact, TuplePayloadFact,
    };
    SemanticTypeSource::Synthesized(ResolvedLocalShape::Tuple(TuplePayloadFact {
        readonly: false,
        elements: elements
            .iter()
            .map(|(label, leaf)| TupleElementFact {
                label: label.map(|l| l.to_string()),
                optional: false,
                rest: false,
                ty: FactOrLocator::Leaf(leaf.clone()),
            })
            .collect(),
    }))
}

fn empty_input(macros: &[AnalyzedMacro]) -> ComponentMetaInput<'_> {
    ComponentMetaInput {
        macros,
        resolved_macros: &[],
        resolved_binding_reactivity: &[],
        resolved_type_registry: &[],
        bindings: &[],
        imports: &[],
        template: None,
        options_api: None,
        analysis_flags: verter_session_query::analysis::types::AnalysisFlags::default(),
        styles: &[],
        vue_api_calls: &[],
        store_usages: &[],
        evaluated_types: None,
        file_path: "/App.vue",
    }
}

fn model_input<'a>(
    macros: &'a [AnalyzedMacro],
    resolved_macros: &'a [ResolvedMacroInput],
) -> ComponentMetaInput<'a> {
    ComponentMetaInput {
        resolved_macros,
        ..empty_input(macros)
    }
}

/// The host-resolved input of every `defineModel` macro, one row per model
/// prop field, as the framework surface answers it: the model's resolved
/// surface rows are the only source of its prop and model type.
fn resolved_model_inputs(macros: &[AnalyzedMacro]) -> Vec<ResolvedMacroInput> {
    macros
        .iter()
        .enumerate()
        .filter(|(_, mac)| mac.kind == AnalyzedMacroKind::DefineModel)
        .map(|(macro_index, mac)| ResolvedMacroInput {
            macro_index,
            diagnostics: Vec::new(),
            props: mac
                .prop_fields
                .iter()
                .cloned()
                .map(resolved_prop_input)
                .collect(),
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
        })
        .collect()
}

fn make_define_props(fields: Vec<AnalyzedPropField>) -> AnalyzedMacro {
    AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineProps,
        owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
        is_type_based: true,
        type_references: Vec::new(),
        binding_name: None,
        model_name: None,
        has_inherit_attrs_false: false,
        component_name: None,
        prop_fields: fields,
        emit_fields: Vec::new(),
        slot_fields: Vec::new(),
        default_keys: Vec::new(),
        default_values: Vec::new(),
        runtime_members_fully_enumerated: false,
        expose_fields: Vec::new(),
        resolved_local_types: Vec::new(),
        parsed_type_argument: None,
        parsed_type_argument_scope: None,
        span: verter_span::Span::default(),
    }
}

/// Test helper: simulate the analyzer producer's authored-payload emission for
/// a TS type annotation. Production records authored-annotation presence and
/// the stamp pass mints the payload position; this fixture mirrors the
/// producer-populated `(payload, *_scope)` pairing invariant directly.
pub(crate) fn lower_for_test(
    type_ann: Option<&str>,
) -> (
    Option<MacroPayloadLocator>,
    Option<verter_type_expr::TypeExprScope>,
) {
    let Some(_text) = type_ann else {
        return (None, None);
    };
    (
        Some(test_payload(0)),
        Some(verter_type_expr::TypeExprScope::new("test:fixture")),
    )
}

/// Wrap an analysis prop field as a host-resolved row: the source mirrors
/// the production analyzer wrapping (the authored payload position, or the
/// PROVEN unannotated absence for a payload-less field).
fn resolved_prop_input(
    field: AnalyzedPropField,
) -> crate::analysis::component_meta::ResolvedPropInput {
    let type_source = field
        .payload
        .clone()
        .map(|payload| {
            verter_type_expr::facts::SourcePosition::Present(
                verter_type_expr::facts::SemanticTypeSource::Authored(
                    verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(payload),
                ),
            )
        })
        .unwrap_or_else(verter_type_expr::facts::SourcePosition::unannotated);
    let authored_evidence =
        authored_type_evidence(field.payload.as_ref(), field.type_annotation.as_deref());
    let authority = ResolvedTypeAuthority::from_source_position(
        &type_source,
        exactness_from_expansion(None, &type_source),
        ResolutionProvenance::SemanticEvaluator,
        Arc::from([]),
    );
    crate::analysis::component_meta::ResolvedPropInput {
        field,
        authority,
        authored_evidence,
        callable_role: verter_type_expr::PropCallableRole::default(),
    }
}

fn test_authority(
    position: SourcePosition,
    exactness: verter_session_query::analysis::type_expand::ExpansionExactness,
) -> ResolvedTypeAuthority {
    let exactness = match exactness {
        verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete => {
            ResolutionExactness::ExactConcrete
        }
        verter_session_query::analysis::type_expand::ExpansionExactness::ExactSymbolic => {
            ResolutionExactness::ExactSymbolic
        }
        verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete => {
            ResolutionExactness::Incomplete
        }
    };
    ResolvedTypeAuthority::from_source_position(
        &position,
        exactness,
        ResolutionProvenance::SemanticEvaluator,
        Arc::from([]),
    )
}

fn test_authored_evidence(
    raw_type: Option<String>,
    shallow_source: Option<AuthoredBodyLocator>,
) -> Option<AuthoredTypeEvidence> {
    // SAFETY: the fixture supplies one atomic authored locator/text row.
    let mint = unsafe { verter_type_expr::AuthoredSourceMint::new_unchecked() };
    Some(AuthoredTypeEvidence::from_authored_body(
        &mint,
        &shallow_source?,
        Arc::from(raw_type?),
    ))
}

/// Wrap an analysis emit field as a host-resolved row (see
/// [`resolved_prop_input`]).
fn resolved_emit_input(
    field: verter_session_query::analysis::types::AnalyzedEmitField,
) -> crate::analysis::component_meta::ResolvedEmitInput {
    let payload_source = field
        .payload
        .clone()
        .map(|payload| {
            verter_type_expr::facts::SourcePosition::Present(
                verter_type_expr::facts::SemanticTypeSource::Authored(
                    verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(payload),
                ),
            )
        })
        .unwrap_or_else(verter_type_expr::facts::SourcePosition::unannotated);
    let payload_publication = publication_from_position(
        &payload_source,
        None,
        authored_type_evidence(field.payload.as_ref(), field.payload_type.as_deref()),
        ResolutionProvenance::FrameworkSurface,
    );
    crate::analysis::component_meta::ResolvedEmitInput {
        id: verter_type_expr::facts::ResolvedEmitOccurrenceId::new(
            verter_type_expr::facts::CallableOccurrenceHandle::member(
                0,
                From::from([field.name.clone()]),
            ),
            0,
        ),
        name: field.name,
        span: field.span,
        payload_type: field.payload_type,
        payload: field.payload,
        payload_expr_scope: field.payload_expr_scope,
        description: field.description,
        tags: field.tags,
        payload_source,
        payload_publication,
        return_publication: None,
        return_publication_scope: None,
    }
}

fn resolved_emit_macro_input(
    macro_index: usize,
    fields: &[verter_session_query::analysis::types::AnalyzedEmitField],
) -> crate::analysis::component_meta::ResolvedMacroInput {
    crate::analysis::component_meta::ResolvedMacroInput {
        macro_index,
        diagnostics: Vec::new(),
        props: Vec::new(),
        emits: fields.iter().cloned().map(resolved_emit_input).collect(),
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

fn make_prop(name: &str, type_ann: Option<&str>, optional: bool) -> AnalyzedPropField {
    let (payload, type_expr_scope) = lower_for_test(type_ann);
    AnalyzedPropField {
        name: name.to_string(),
        is_optional: optional,
        span: verter_span::Span::default(),
        type_annotation: type_ann.map(|s| s.to_string()),
        description: None,
        tags: Vec::new(),
        resolution_source: verter_session_query::analysis::types::TypeResolutionSource::Rust,
        resolution_error: None,
        payload,
        type_expr_scope,
        declared_in_macro_type_arg: false,
        constructor_bindings: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Basic prop extraction
// ---------------------------------------------------------------------------

#[test]
fn extracts_props_from_define_props_macro() {
    let macros = vec![make_define_props(vec![
        make_prop("label", Some("string"), false),
        make_prop("count", Some("number"), true),
    ])];

    let result = extract_component_meta(empty_input(&macros));

    assert_eq!(result.props.len(), 2, "should extract 2 props");
    assert_eq!(result.props[0].name, "label");
    assert!(
        result.props[0].required,
        "non-optional prop without default should be required"
    );
    assert_eq!(result.props[1].name, "count");
    assert!(
        !result.props[1].required,
        "optional prop should not be required"
    );

    // Negative: no events/slots/models/exposed
    assert!(
        result.events.is_empty(),
        "no events should be extracted from defineProps"
    );
    assert!(
        result.slots.is_empty(),
        "no slots should be extracted from defineProps"
    );
    assert!(
        result.models.is_empty(),
        "no models should be extracted from defineProps"
    );
}

#[test]
fn flat_evaluated_props_never_override_member_metadata() {
    let macros = vec![make_define_props(vec![make_prop(
        "label",
        Some("string"),
        false,
    )])];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "label".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            ),
            authored_evidence: test_authored_evidence(None, None),
            optional: false,
            exactness:
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);

    assert_eq!(result.props.len(), 1);
    // SOLE-AUTHORITY: the row's own source (the authored payload position)
    // is published; the flat evaluated lane's Closed(Leaf) value must NOT
    // shadow it (the legacy preference published the flat value here).
    match result.props[0].publication.source_position().present() {
        Some(SemanticTypeSource::Authored(
            verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(_),
        )) => {}
        other => panic!(
            "the row's authored source is authoritative — the flat evaluated \
             lane supplies neither source nor metadata; got {other:?}"
        ),
    }
    // Metadata describes the authored member, even when the flat lane is concrete.
    assert_eq!(
        result.props[0]
            .type_expansion
            .as_ref()
            .map(|meta| meta.exactness),
        Some(verter_session_query::analysis::type_expand::ExpansionExactness::ExactSymbolic)
    );
}

#[test]
fn props_preserve_expansion_metadata_when_available() {
    let macros = vec![make_define_props(vec![make_prop(
        "label",
        Some("Missing"),
        false,
    )])];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "label".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("Missing")),
                verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
            ),
            authored_evidence: test_authored_evidence(None, None),
            optional: false,
            exactness: verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
            execution_status: verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: vec![verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                reason: verter_session_query::analysis::type_expand::ExpansionStopReason::UnresolvedReference,
                context: "unresolved type reference 'Missing'".to_string(),
                property_name: None,
            }],
            declared_in_macro_type_arg: false,
        }],
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut row = resolved_prop_input(macros[0].prop_fields[0].clone());
    let mut metadata = field_expansion_metadata(&evaluated.props[0]);
    metadata.diagnostics[0].context = "member resolution retained Missing".to_string();
    row.authority = ResolvedTypeAuthority::from_source_position(
        &row.authority.source_position(),
        metadata.exactness.into(),
        ResolutionProvenance::FrameworkSurface,
        diagnostics_from_expansion(Some(&metadata)),
    );
    let resolved = [ResolvedMacroInput {
        props: vec![row],
        ..Default::default()
    }];

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);
    input.resolved_macros = &resolved;

    let result = extract_component_meta(input);
    let expansion = result.props[0]
        .type_expansion
        .as_ref()
        .expect("expansion metadata should be preserved");

    assert_eq!(
        expansion.exactness,
        verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete
    );
    assert_eq!(
        expansion.diagnostics[0].context,
        "member resolution retained Missing"
    );
    assert!(expansion.diagnostics.iter().any(|diagnostic| {
        diagnostic.reason
            == verter_session_query::analysis::type_expand::ExpansionStopReason::UnresolvedReference
    }));
}

#[test]
fn flat_evaluated_types_never_shadow_the_row_source() {
    let macros = vec![make_define_props(vec![make_prop(
        "label",
        Some("MyType"),
        false,
    )])];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "label".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            ),
            authored_evidence: test_authored_evidence(None, None),
            optional: false,
            exactness:
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);

    // SOLE-AUTHORITY: the row's authored `MyType` annotation position is
    // published; the flat evaluated lane's Closed(Leaf(String)) value must
    // NOT shadow it (the legacy preference published the flat value here).
    match result.props[0].publication.source_position().present() {
        Some(SemanticTypeSource::Authored(
            verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(_),
        )) => {}
        other => panic!(
            "the row's authored source is authoritative — the flat evaluated \
             lane contributes metadata only; got {other:?}"
        ),
    }
}

#[test]
fn props_fall_back_to_parsed_annotation_when_no_evaluated_type() {
    let macros = vec![make_define_props(vec![make_prop(
        "label",
        Some("MyType"),
        false,
    )])];

    let result = extract_component_meta(empty_input(&macros));

    assert_eq!(result.props.len(), 1);
    assert_eq!(
        result.props[0].publication.source_position(),
        SourcePosition::Present(authored_source(0))
    );
    assert_eq!(
        result.props[0]
            .publication
            .evidence()
            .map(AuthoredTypeEvidence::text),
        Some("MyType"),
        "raw_type should preserve the annotation text"
    );
}

#[test]
fn define_props_eval_supplements_missing_prop_fields() {
    let macros = vec![make_define_props(Vec::new())];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroProps {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "x".to_string(),
                                ty: SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
                                optional: false,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "y".to_string(),
                                ty: SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                                optional: true,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);

    assert_eq!(result.props.len(), 2);
    assert_eq!(result.props[0].name, "x");
    assert!(result.props[0].required);
    assert_eq!(result.props[1].name, "y");
    assert!(!result.props[1].required);
    assert!(result
        .props
        .iter()
        .all(|prop| prop.publication.evidence().is_none()));
}

#[test]
fn resolved_macro_projection_merges_all_entries_for_one_macro_index() {
    let macros = vec![make_define_props(Vec::new())];
    let resolved = vec![
        crate::analysis::component_meta::ResolvedMacroInput {
            macro_index: 0,
            diagnostics: Vec::new(),
            props: vec![resolved_prop_input(make_prop("x", Some("string"), false))],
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
        },
        crate::analysis::component_meta::ResolvedMacroInput {
            macro_index: 0,
            diagnostics: Vec::new(),
            props: vec![resolved_prop_input(make_prop("y", Some("number"), true))],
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
        },
    ];

    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved;

    let result = extract_component_meta(input);

    assert_eq!(result.props.len(), 2);
    assert_eq!(
        result
            .props
            .iter()
            .map(|prop| prop.name.as_str())
            .collect::<Vec<_>>(),
        vec!["x", "y"]
    );
}

#[test]
fn svelte_producer_guarantees_classify_the_membership_lanes() {
    let unavailable = verter_session_query::analysis::component_meta::MetadataFactGuarantee {
        kind: 3,
        causes: vec![14],
        open: true,
    };
    let open =
        verter_session_query::analysis::component_meta::MetadataFactGuarantee::complete(true);
    let resolved = vec![ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        props: Vec::new(),
        emits: Vec::new(),
        slots: Vec::new(),
        slot_return_publications: Vec::new(),
        exposed: Vec::new(),
        default_keys: Vec::new(),
        props_guarantee: Some(unavailable),
        events_guarantee: Some(open),
        slots_guarantee: None,
        models_guarantee: None,
        exposed_guarantee: None,
    }];
    let mut input = empty_input(&[]);
    input.resolved_macros = &resolved;
    let result = extract_component_meta(input);
    assert_eq!(result.domain_guarantees.props.kind, 3);
    assert_eq!(result.domain_guarantees.props.causes, vec![14]);
    assert!(result.domain_guarantees.props.open);
    assert_eq!(result.domain_guarantees.events.kind, 1);
    assert!(result.domain_guarantees.events.open);
    assert!(result.domain_guarantees.events.causes.is_empty());
    assert_eq!(result.domain_guarantees.slots.kind, 1);
    assert!(!result.domain_guarantees.slots.open);
}

#[test]
fn resolved_macro_projection_merges_metadata_without_splicing_evidence() {
    let macros = vec![make_define_props(Vec::new())];
    let mut sparse = make_prop("as", Some("ton"), true);
    sparse.resolution_error = Some("broken expanded display".to_string());

    let mut rich = make_prop("as", Some("any"), true);
    rich.description = Some(
        "The element or component this component should render as when not a link.".to_string(),
    );
    rich.tags = vec![verter_session_query::analysis::types::JsdocTag {
        name: "defaultValue".to_string(),
        text: Some("'button'".to_string()),
    }];

    let resolved = vec![
        crate::analysis::component_meta::ResolvedMacroInput {
            macro_index: 0,
            diagnostics: Vec::new(),
            props: vec![resolved_prop_input(sparse)],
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
        },
        crate::analysis::component_meta::ResolvedMacroInput {
            macro_index: 0,
            diagnostics: Vec::new(),
            props: vec![resolved_prop_input(rich)],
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
        },
    ];

    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved;

    let result = extract_component_meta(input);
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "as")
        .expect("merged prop should be present");

    assert_eq!(
        prop.publication.evidence().map(AuthoredTypeEvidence::text),
        Some("ton"),
        "the winning evidence row remains whole while descriptive metadata merges"
    );
    assert_eq!(
        prop.description.as_deref(),
        Some("The element or component this component should render as when not a link.")
    );
    assert_eq!(prop.tags.len(), 1);
    assert_eq!(prop.tags[0].name, "defaultValue");
    assert_eq!(prop.tags[0].text.as_deref(), Some("'button'"));
}

// ---------------------------------------------------------------------------
// WithDefaults handling
// ---------------------------------------------------------------------------

#[test]
fn with_defaults_marks_props_as_having_defaults() {
    let define_props = make_define_props(vec![
        make_prop("label", Some("string"), true),
        make_prop("count", Some("number"), true),
    ]);
    let with_defaults = AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::WithDefaults,
        default_keys: vec!["label".to_string()],
        default_values: vec![
            verter_session_query::analysis::types::AnalyzedDefaultValue {
                key: "label".to_string(),
                value: "\"hello\"".to_string(),
                span: verter_span::Span::default(),
            },
        ],
        ..make_define_props(vec![])
    };
    let macros = vec![define_props, with_defaults];

    let result = extract_component_meta(empty_input(&macros));

    assert_eq!(result.props.len(), 2);
    let label = result.props.iter().find(|p| p.name == "label").unwrap();
    assert!(label.has_default, "label should have a default");
    assert!(!label.required, "prop with default should not be required");
    assert_eq!(label.default_value.as_deref(), Some("\"hello\""));

    let count = result.props.iter().find(|p| p.name == "count").unwrap();
    assert!(!count.has_default, "count should NOT have a default");
}

#[test]
fn runtime_define_props_defaults_are_preserved() {
    let define_props = AnalyzedMacro {
        edit_anchors: Default::default(),
        default_keys: vec!["hello".to_string()],
        default_values: vec![
            verter_session_query::analysis::types::AnalyzedDefaultValue {
                key: "hello".to_string(),
                value: "\"Hello\"".to_string(),
                span: verter_span::Span::default(),
            },
        ],
        prop_fields: vec![make_prop("hello", Some("string"), false)],
        ..make_define_props(vec![])
    };
    let macros = vec![define_props];

    let result = extract_component_meta(empty_input(&macros));

    assert_eq!(result.props.len(), 1);
    let hello = result.props.iter().find(|p| p.name == "hello").unwrap();
    assert!(
        hello.has_default,
        "runtime defineProps default should be preserved"
    );
    assert!(
        !hello.required,
        "runtime defineProps default should make the prop optional in compat metadata"
    );
    assert_eq!(hello.default_value.as_deref(), Some("\"Hello\""));
}

// ---------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------

#[test]
fn extracts_events_from_define_emits() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineEmits,
        emit_fields: vec![
            verter_session_query::analysis::types::AnalyzedEmitField {
                name: "change".to_string(),
                span: verter_span::Span::default(),
                call_signature_span: None,
                payload_type: Some("[value: string]".to_string()),
                description: None,
                tags: Vec::new(),
                payload: lower_for_test(Some("[value: string]")).0,
                payload_expr_scope: lower_for_test(Some("[value: string]")).1,
            },
            verter_session_query::analysis::types::AnalyzedEmitField {
                name: "close".to_string(),
                span: verter_span::Span::default(),
                call_signature_span: None,
                payload_type: None,
                description: None,
                tags: Vec::new(),
                payload: None,
                payload_expr_scope: None,
            },
        ],
        ..make_define_props(vec![])
    }];

    let resolved_macros = vec![resolved_emit_macro_input(0, &macros[0].emit_fields)];
    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;
    let result = extract_component_meta(input);

    assert_eq!(result.events.len(), 2, "should extract 2 events");
    assert_eq!(result.events[0].name, "change");
    assert_eq!(
        result.events[0].raw_signature.as_deref(),
        Some("[value: string]")
    );
    assert_eq!(result.events[1].name, "close");
    assert!(result.events[1].raw_signature.is_none());

    // Negative: no props from defineEmits
    assert!(result.props.is_empty(), "no props from defineEmits");
}

#[test]
fn define_emits_eval_cannot_supplement_resolver_owned_occurrences() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineEmits,
        emit_fields: vec![verter_session_query::analysis::types::AnalyzedEmitField {
            name: "update:searchTerm".to_string(),
            span: verter_span::Span::default(),
            call_signature_span: None,
            payload_type: Some("[value: string]".to_string()),
            description: Some("Local update event".to_string()),
            tags: Vec::new(),
            payload: lower_for_test(Some("[value: string]")).0,
            payload_expr_scope: lower_for_test(Some("[value: string]")).1,
        }],
        ..make_define_props(vec![])
    }];
    let resolved_macros = vec![crate::analysis::component_meta::ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        exposed: Vec::new(),
        props: Vec::new(),
        emits: vec![
            resolved_emit_input(verter_session_query::analysis::types::AnalyzedEmitField {
                name: "escapeKeyDown".to_string(),
                span: verter_span::Span::default(),
                call_signature_span: None,
                payload_type: Some("[event: KeyboardEvent]".to_string()),
                description: None,
                tags: Vec::new(),
                payload: lower_for_test(Some("[event: KeyboardEvent]")).0,
                payload_expr_scope: lower_for_test(Some("[event: KeyboardEvent]")).1,
            }),
            resolved_emit_input(verter_session_query::analysis::types::AnalyzedEmitField {
                name: "closeAutoFocus".to_string(),
                span: verter_span::Span::default(),
                call_signature_span: None,
                payload_type: Some("[event: Event]".to_string()),
                description: None,
                tags: Vec::new(),
                payload: lower_for_test(Some("[event: Event]")).0,
                payload_expr_scope: lower_for_test(Some("[event: Event]")).1,
            }),
        ],
        slots: Vec::new(),
        slot_return_publications: Vec::new(),
        default_keys: Vec::new(),
        props_guarantee: None,
        events_guarantee: None,
        slots_guarantee: None,
        models_guarantee: None,
        exposed_guarantee: None,
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "escapeKeyDown".to_string(),
                                ty: SourcePosition::Present(synthesized_tuple(&[(
                                    Some("event"),
                                    LeafTypeFact::Ref("KeyboardEvent".to_string()),
                                )])),
                                optional: false,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "closeAutoFocus".to_string(),
                                ty: SourcePosition::Present(synthesized_tuple(&[(
                                    Some("event"),
                                    LeafTypeFact::Ref("Event".to_string()),
                                )])),
                                optional: false,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "update:searchTerm".to_string(),
                                ty: SourcePosition::Present(synthesized_tuple(&[(
                                    Some("value"),
                                    LeafTypeFact::Primitive(PrimitiveName::String),
                                )])),
                                optional: false,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let event_names: Vec<&str> = result
        .events
        .iter()
        .map(|event| event.name.as_str())
        .collect();

    assert_eq!(
        event_names,
        ["escapeKeyDown", "closeAutoFocus"],
        "only canonical resolver occurrences define typed event membership"
    );
}

#[test]
fn define_emits_eval_does_not_resurrect_omitted_imported_events() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineEmits,
        ..make_define_props(vec![])
    }];
    let resolved_macros = vec![crate::analysis::component_meta::ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        exposed: Vec::new(),
        props: Vec::new(),
        emits: vec![
            resolved_emit_input(verter_session_query::analysis::types::AnalyzedEmitField {
                name: "escapeKeyDown".to_string(),
                span: verter_span::Span::default(),
                call_signature_span: None,
                payload_type: Some("[event: KeyboardEvent]".to_string()),
                description: None,
                tags: Vec::new(),
                payload: lower_for_test(Some("[event: KeyboardEvent]")).0,
                payload_expr_scope: lower_for_test(Some("[event: KeyboardEvent]")).1,
            }),
            resolved_emit_input(verter_session_query::analysis::types::AnalyzedEmitField {
                name: "closeAutoFocus".to_string(),
                span: verter_span::Span::default(),
                call_signature_span: None,
                payload_type: Some("[]".to_string()),
                description: None,
                tags: Vec::new(),
                payload: lower_for_test(Some("[]")).0,
                payload_expr_scope: lower_for_test(Some("[]")).1,
            }),
        ],
        slots: Vec::new(),
        slot_return_publications: Vec::new(),
        default_keys: Vec::new(),
        props_guarantee: None,
        events_guarantee: None,
        slots_guarantee: None,
        models_guarantee: None,
        exposed_guarantee: None,
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "escapeKeyDown".to_string(),
                                ty: SourcePosition::Present(synthesized_tuple(&[(
                                    Some("event"),
                                    LeafTypeFact::Ref("KeyboardEvent".to_string()),
                                )])),
                                optional: false,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "closeAutoFocus".to_string(),
                                ty: SourcePosition::Present(synthesized_tuple(&[])),
                                optional: false,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "openAutoFocus".to_string(),
                                ty: SourcePosition::Present(synthesized_tuple(&[])),
                                optional: false,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "entryFocus".to_string(),
                                ty: SourcePosition::Present(synthesized_tuple(&[])),
                                optional: false,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let event_names: Vec<&str> = result
        .events
        .iter()
        .map(|event| event.name.as_str())
        .collect();

    assert_eq!(
        event_names,
        vec!["escapeKeyDown", "closeAutoFocus"],
        "resolved emit membership should remain authoritative when evaluated defineEmits contains omitted imported events"
    );
}

// ---------------------------------------------------------------------------
// Slots
// ---------------------------------------------------------------------------

#[test]
fn extracts_slots_from_define_slots() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![verter_session_query::analysis::types::AnalyzedSlotField {
            props_anchor: Default::default(),
            name: "default".to_string(),
            is_required: true,
            span: verter_span::Span::default(),
            bindings: vec![
                verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                    name: "item".to_string(),
                    type_annotation: Some("string".to_string()),
                    span: verter_span::Span::default(),
                    payload: lower_for_test(Some("string")).0,
                    binding_expr_scope: lower_for_test(Some("string")).1,
                },
            ],
            return_type: None,
            description: None,
            tags: Vec::new(),
            payload: None,
            return_expr_scope: None,
        }],
        ..make_define_props(vec![])
    }];

    let result = extract_component_meta(empty_input(&macros));

    assert_eq!(result.slots.len(), 1);
    assert_eq!(result.slots[0].name, "default");
    assert!(result.slots[0].is_required);
    assert!(
        result.slots[0].is_scoped,
        "slot with bindings should be scoped"
    );
    assert_eq!(result.slots[0].bindings.len(), 1);
    assert_eq!(result.slots[0].bindings[0].name, "item");
}

#[test]
fn evaluated_slots_take_bindings_from_the_per_binding_channel_only() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        ..make_define_props(vec![])
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "leading".to_string(),
                                // The slot's materialized function shape lives on
                                // the host's hot mirror — the lower layer carries
                                // only the resolved SOURCE.
                                ty: SourcePosition::Present(closed_ref("LeadingSlotFn")),
                                optional: true,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "trailing".to_string(),
                                ty: SourcePosition::Present(closed_ref("TrailingSlotFn")),
                                optional: false,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        slot_bindings: vec![
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
                name: "leading.item".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                ),
                authored_evidence: test_authored_evidence(None, None),
                optional: false,
                exactness:
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                execution_status:
                    verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
                name: "leading.open".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::Boolean)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                ),
                authored_evidence: test_authored_evidence(None, None),
                optional: false,
                exactness:
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                execution_status:
                    verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
        ],
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let leading = result
        .slots
        .iter()
        .find(|slot| slot.name == "leading")
        .expect("leading slot should be extracted from defineSlots eval");
    let binding_names: Vec<_> = leading
        .bindings
        .iter()
        .map(|binding| binding.name.as_str())
        .collect();
    assert_eq!(
        binding_names,
        vec!["item", "open"],
        "per-binding evaluation entries populate the slot's bindings"
    );
    assert_eq!(
        leading.bindings[0].publication.source_position(),
        SourcePosition::Present(closed_leaf(PrimitiveName::String))
    );
    assert!(!leading.is_required, "optional slot stays optional");

    // NEGATIVE (the layer boundary): a slot WITHOUT per-binding entries
    // publishes ZERO derived bindings — walking the slot's materialized
    // function shape for binding members is a host concern, never done here.
    let trailing = result
        .slots
        .iter()
        .find(|slot| slot.name == "trailing")
        .expect("trailing slot should be extracted");
    assert!(
        trailing.bindings.is_empty(),
        "no shape-derived bindings at this layer — the typed binding surface is host-raised"
    );
}

fn test_slot(name: &str) -> verter_session_query::analysis::types::AnalyzedSlotField {
    verter_session_query::analysis::types::AnalyzedSlotField {
        props_anchor: Default::default(),
        name: name.to_string(),
        is_required: false,
        span: verter_span::Span::default(),
        bindings: Vec::new(),
        return_type: None,
        description: None,
        tags: Vec::new(),
        payload: None,
        return_expr_scope: None,
    }
}

fn test_slot_binding(
    slot: &str,
    binding: &str,
    primitive: PrimitiveName,
) -> verter_session_query::analysis::type_expand::ExpandedField {
    verter_session_query::analysis::type_expand::ExpandedField {
        owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
        name: format!("{slot}.{binding}"),
        authority: test_authority(
            SourcePosition::Present(closed_leaf(primitive)),
            verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
        ),
        authored_evidence: test_authored_evidence(None, None),
        optional: false,
        exactness: verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
        execution_status:
            verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
        diagnostics: Vec::new(),
        declared_in_macro_type_arg: false,
    }
}

fn test_expanded_slot(
    name: &str,
    optional: bool,
) -> verter_session_query::analysis::type_expand::ExpandedProperty {
    verter_session_query::analysis::type_expand::ExpandedProperty {
        name: name.to_string(),
        ty: SourcePosition::Present(closed_ref("SlotFn")),
        optional,
        readonly: false,
        visibility: verter_type_expr::MemberVisibility::Public,
        declared_in_macro_type_arg: false,
    }
}

#[test]
fn graph_binding_rows_join_authored_slots_when_the_expanded_shape_is_empty() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![test_slot("leading"), test_slot("content")],
        ..make_define_props(vec![])
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        define_slots: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
                macro_index: 0,
                result:
                    verter_session_query::analysis::type_expand::ExpansionResult::exact_symbolic(
                        verter_session_query::analysis::type_expand::ExpandedObjectShape::empty(),
                    ),
            },
        ],
        slot_bindings: vec![
            test_slot_binding("leading", "item", PrimitiveName::String),
            test_slot_binding("leading", "index", PrimitiveName::Number),
            test_slot_binding("content", "item", PrimitiveName::String),
            test_slot_binding("content", "index", PrimitiveName::Number),
        ],
        ..Default::default()
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);
    let result = extract_component_meta(input);

    let slot_names: Vec<_> = result.slots.iter().map(|slot| slot.name.as_str()).collect();
    assert_eq!(slot_names, vec!["leading", "content"]);
    for slot in &result.slots {
        let binding_names: Vec<_> = slot
            .bindings
            .iter()
            .map(|binding| binding.name.as_str())
            .collect();
        assert_eq!(binding_names, vec!["item", "index"], "slot={}", slot.name);
        assert!(slot.is_scoped, "graph bindings make {} scoped", slot.name);
    }
}

#[test]
fn partial_slot_shape_merges_authored_expanded_and_binding_lanes_deterministically() {
    let mut default = test_slot("default");
    default.bindings.push(
        verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
            name: "item".to_string(),
            type_annotation: Some("AuthoredItem".to_string()),
            span: verter_span::Span::default(),
            payload: lower_for_test(Some("AuthoredItem")).0,
            binding_expr_scope: lower_for_test(Some("AuthoredItem")).1,
        },
    );
    let mut content = test_slot("content");
    content.is_required = true;
    content.description = Some("Authored content slot".to_string());
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![test_slot("leading"), default, content],
        ..make_define_props(vec![])
    }];
    let unresolved = verter_session_query::analysis::type_expand::ExpansionDiagnostic {
        reason:
            verter_session_query::analysis::type_expand::ExpansionStopReason::UnresolvedReference,
        context: "open DynamicSlots arm".to_string(),
        property_name: None,
    };
    let content_binding_diagnostic = verter_session_query::analysis::type_expand::ExpansionDiagnostic {
        reason: verter_session_query::analysis::type_expand::ExpansionStopReason::UnresolvedReference,
        context: "symbolic content binding".to_string(),
        property_name: Some("content.item".to_string()),
    };
    let mut partial_content = test_slot_binding("content", "item", PrimitiveName::String);
    partial_content.exactness =
        verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete;
    partial_content.diagnostics = vec![content_binding_diagnostic.clone()];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        define_slots: vec![verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
            macro_index: 0,
            result: verter_session_query::analysis::type_expand::ExpansionResult::incomplete(
                verter_session_query::analysis::type_expand::ExpandedObjectShape {
                    domain_guarantee: None,
                    properties: vec![
                        test_expanded_slot("default", false),
                        test_expanded_slot("footer", true),
                    ],
                    index_signatures: Vec::new(),
                    call_signatures: Vec::new(),
                },
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Interrupted,
                vec![unresolved.clone()],
            ),
        }],
        slot_bindings: vec![
            test_slot_binding("leading", "item", PrimitiveName::String),
            test_slot_binding("default", "item", PrimitiveName::Number),
            partial_content,
            // Duplicate exact identity: the first graph row is authoritative.
            test_slot_binding("content", "item", PrimitiveName::Boolean),
            test_slot_binding("footer", "action", PrimitiveName::Boolean),
        ],
        ..Default::default()
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);
    let result = extract_component_meta(input);

    let slot_names: Vec<_> = result.slots.iter().map(|slot| slot.name.as_str()).collect();
    assert_eq!(slot_names, vec!["leading", "default", "content", "footer"]);
    for slot in &result.slots {
        assert_eq!(
            slot.bindings.len(),
            1,
            "slot={} must dedupe binding identity",
            slot.name
        );
    }

    let default = result
        .slots
        .iter()
        .find(|slot| slot.name == "default")
        .unwrap();
    assert!(
        default.is_required,
        "expanded optionality remains authoritative"
    );
    assert_eq!(
        default.bindings[0].publication.source_position(),
        SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
        "exact evaluated binding source wins over the authored source"
    );

    let content = result
        .slots
        .iter()
        .find(|slot| slot.name == "content")
        .unwrap();
    assert!(
        content.is_required,
        "authored optionality survives when shape membership is absent"
    );
    assert_eq!(
        content.description.as_deref(),
        Some("Authored content slot")
    );
    assert_eq!(
        content.bindings[0].publication.source_position(),
        SourcePosition::Present(closed_leaf(PrimitiveName::String)),
        "first exact slot/binding identity wins"
    );
    let binding_expansion = content.bindings[0]
        .type_expansion
        .as_ref()
        .expect("graph binding keeps expansion metadata");
    assert_eq!(
        binding_expansion.exactness,
        verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete
    );
    assert_eq!(
        binding_expansion.diagnostics,
        vec![content_binding_diagnostic]
    );

    assert_eq!(result.macro_expansion_diagnostics.len(), 1);
    let macro_diagnostic = &result.macro_expansion_diagnostics[0];
    assert_eq!(
        macro_diagnostic.exactness,
        verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete
    );
    assert_eq!(
        macro_diagnostic.execution_status,
        verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Interrupted
    );
    assert_eq!(macro_diagnostic.diagnostics, vec![unresolved]);
}

#[test]
fn partial_slot_expansion_without_binding_channel_keeps_authored_binding_source() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![verter_session_query::analysis::types::AnalyzedSlotField {
            props_anchor: Default::default(),
            name: "day".to_string(),
            is_required: false,
            span: verter_span::Span::default(),
            bindings: vec![
                verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                    name: "day".to_string(),
                    type_annotation: Some("CalendarCellTriggerProps['day']".to_string()),
                    span: verter_span::Span::default(),
                    payload: lower_for_test(Some("CalendarCellTriggerProps['day']")).0,
                    binding_expr_scope: lower_for_test(Some("CalendarCellTriggerProps['day']")).1,
                },
            ],
            return_type: Some("VNode[]".to_string()),
            description: None,
            tags: Vec::new(),
            payload: lower_for_test(Some("VNode[]")).0,
            return_expr_scope: lower_for_test(Some("VNode[]")).1,
        }],
        ..make_define_props(vec![])
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: vec![verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
            macro_index: 0,
            result: verter_session_query::analysis::type_expand::ExpansionResult::partial(
                verter_session_query::analysis::type_expand::ExpandedObjectShape {
                    domain_guarantee: None,
                    properties: vec![verter_session_query::analysis::type_expand::ExpandedProperty {
                        name: "day".to_string(),
                        ty: SourcePosition::Present(closed_ref("DaySlotFn")),
                        optional: true,
                        readonly: false,
                        visibility: verter_type_expr::MemberVisibility::Public,
                        declared_in_macro_type_arg: false,
                    }],
                    index_signatures: Vec::new(),
                    call_signatures: Vec::new(),
                },
                vec![verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                    reason: verter_session_query::analysis::type_expand::ExpansionStopReason::BudgetExceeded,
                    context: "symbolic work limit reached".to_string(),
                    property_name: Some("day".to_string()),
                }],
            ),
        }],
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let slot = result
        .slots
        .iter()
        .find(|slot| slot.name == "day")
        .expect("day slot should be extracted");
    let binding = slot
        .bindings
        .iter()
        .find(|binding| binding.name == "day")
        .expect("day binding should be extracted");

    // No per-binding evaluation entries exist, so the binding publishes the
    // author's own annotation position — never a torn partial.
    assert_eq!(
        binding.publication.source_position(),
        SourcePosition::Present(authored_source(0)),
        "partial slot expansions keep the authored binding source"
    );
    assert_eq!(
        binding
            .publication
            .evidence()
            .map(AuthoredTypeEvidence::text),
        Some("CalendarCellTriggerProps['day']")
    );
}

#[test]
fn incomplete_per_binding_evaluation_keeps_authority_and_evidence_separate() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![verter_session_query::analysis::types::AnalyzedSlotField {
            props_anchor: Default::default(),
            name: "default".to_string(),
            is_required: false,
            span: verter_span::Span::default(),
            bindings: vec![
                verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                    name: "ui".to_string(),
                    type_annotation: Some("Button['ui']".to_string()),
                    span: verter_span::Span::default(),
                    payload: lower_for_test(Some("Button['ui']")).0,
                    binding_expr_scope: lower_for_test(Some("Button['ui']")).1,
                },
            ],
            return_type: Some("any".to_string()),
            description: None,
            tags: Vec::new(),
            payload: lower_for_test(Some("any")).0,
            return_expr_scope: lower_for_test(Some("any")).1,
        }],
        ..make_define_props(vec![])
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "default.ui".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("ComponentUI")),
                verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
            ),
            authored_evidence: test_authored_evidence(Some("Button['ui']".to_string()), None),
            optional: false,
            exactness: verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
            execution_status: verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: vec![verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                reason: verter_session_query::analysis::type_expand::ExpansionStopReason::UnresolvedReference,
                context: "unresolved type reference 'ComponentUI'".to_string(),
                property_name: Some("default.ui".to_string()),
            }],
            declared_in_macro_type_arg: false,
        }],
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let slot = result
        .slots
        .iter()
        .find(|slot| slot.name == "default")
        .expect("default slot should be extracted");
    let binding = slot
        .bindings
        .iter()
        .find(|binding| binding.name == "ui")
        .expect("ui binding should be extracted");

    // The per-binding evaluation is INCOMPLETE and the author supplied an
    // annotation — the authored position wins over the torn partial.
    assert_eq!(
        binding.publication.authority().source_position(),
        SourcePosition::Present(closed_ref("ComponentUI")),
        "semantic extraction keeps the evaluator authority immutable"
    );
    assert!(matches!(
        binding.publication.result(),
        verter_type_expr::PublicationResult::Published {
            semantic_authority: verter_type_expr::SemanticAuthority::Resolved,
            exactness: ResolutionExactness::Incomplete,
            ..
        }
    ));
    assert_eq!(
        binding
            .publication
            .evidence()
            .map(AuthoredTypeEvidence::text),
        Some("Button['ui']")
    );
}

#[test]
fn define_slots_prefer_exact_evaluated_slot_bindings_over_authored_sources() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![verter_session_query::analysis::types::AnalyzedSlotField {
            props_anchor: Default::default(),
            name: "default".to_string(),
            is_required: false,
            span: verter_span::Span::default(),
            bindings: vec![
                verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                    name: "ui".to_string(),
                    type_annotation: Some("Button['ui']".to_string()),
                    span: verter_span::Span::default(),
                    payload: lower_for_test(Some("Button['ui']")).0,
                    binding_expr_scope: lower_for_test(Some("Button['ui']")).1,
                },
            ],
            return_type: Some("any".to_string()),
            description: None,
            tags: Vec::new(),
            payload: lower_for_test(Some("any")).0,
            return_expr_scope: lower_for_test(Some("any")).1,
        }],
        ..make_define_props(vec![])
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "default.ui".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("ButtonUi")),
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            ),
            authored_evidence: test_authored_evidence(Some("Button['ui']".to_string()), None),
            optional: false,
            exactness:
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let slot = result
        .slots
        .iter()
        .find(|slot| slot.name == "default")
        .expect("default slot should be extracted");
    let binding = slot
        .bindings
        .iter()
        .find(|binding| binding.name == "ui")
        .expect("ui binding should be extracted");

    // The per-binding evaluation is EXACT, so the evaluated source wins over
    // the author's annotation position (the authored fallback is reserved for
    // incomplete evaluations).
    assert_eq!(
        binding.publication.source_position(),
        SourcePosition::Present(closed_ref("ButtonUi")),
        "exact evaluated slot bindings win over the authored source"
    );
    assert_eq!(
        binding
            .publication
            .evidence()
            .map(AuthoredTypeEvidence::text),
        Some("Button['ui']")
    );
}

#[test]
fn define_slots_keep_source_bindings_when_expanded_slot_bindings_are_empty() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![verter_session_query::analysis::types::AnalyzedSlotField {
            props_anchor: Default::default(),
            name: "day".to_string(),
            is_required: false,
            span: verter_span::Span::default(),
            bindings: vec![
                verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                    name: "day".to_string(),
                    type_annotation: Some("CalendarCellTriggerProps['day']".to_string()),
                    span: verter_span::Span::default(),
                    payload: lower_for_test(Some("CalendarCellTriggerProps['day']")).0,
                    binding_expr_scope: lower_for_test(Some("CalendarCellTriggerProps['day']")).1,
                },
            ],
            return_type: Some("any".to_string()),
            description: None,
            tags: Vec::new(),
            payload: lower_for_test(Some("any")).0,
            return_expr_scope: lower_for_test(Some("any")).1,
        }],
        ..make_define_props(vec![])
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "day".to_string(),
                                ty: SourcePosition::Present(closed_ref("DaySlotFn")),
                                optional: true,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let slot = result
        .slots
        .iter()
        .find(|slot| slot.name == "day")
        .expect("day slot should be extracted");
    let binding = slot
        .bindings
        .iter()
        .find(|binding| binding.name == "day")
        .expect("day binding should fall back to the source slot binding");

    assert_eq!(
        binding.publication.source_position(),
        SourcePosition::Present(authored_source(0)),
        "source bindings survive when the evaluator produced no per-binding entries"
    );
    assert_eq!(
        binding
            .publication
            .evidence()
            .map(AuthoredTypeEvidence::text),
        Some("CalendarCellTriggerProps['day']")
    );
}

#[test]
fn source_prop_raw_type_beats_expanded_backend_display_when_it_preserves_macro_contract() {
    let macros = vec![make_define_props(vec![make_prop(
        "ui",
        Some("Accordion['slots']"),
        true,
    )])];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "ui".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("EvaluatedShape")),
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            ),
            authored_evidence: test_authored_evidence(
                Some("{ root?: string } | undefined".to_string()),
                None,
            ),
            optional: true,
            exactness:
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        define_props: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroProps {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "ui".to_string(),
                                ty: SourcePosition::Present(closed_ref("EvaluatedShape")),
                                optional: true,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "ui")
        .expect("ui prop should be extracted");

    assert_eq!(
        prop.publication.evidence().map(AuthoredTypeEvidence::text),
        Some("Accordion['slots']")
    );
}

#[test]
fn optional_prop_raw_type_prefers_source_annotation_without_adding_undefined() {
    let macros = vec![make_define_props(vec![make_prop(
        "modelValue",
        Some("string | string[]"),
        true,
    )])];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "modelValue".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("EvaluatedShape")),
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            ),
            authored_evidence: test_authored_evidence(
                Some("string | string[] | undefined".to_string()),
                None,
            ),
            optional: true,
            exactness:
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        define_props: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroProps {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "modelValue".to_string(),
                                ty: SourcePosition::Present(closed_ref("EvaluatedShape")),
                                optional: true,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "modelValue")
        .expect("modelValue prop should be extracted");

    assert_eq!(
        prop.publication.evidence().map(AuthoredTypeEvidence::text),
        Some("string | string[]")
    );
}

#[test]
fn placeholder_evaluated_prop_raw_type_falls_back_to_meaningful_source_annotation() {
    let macros = vec![make_define_props(vec![
        make_prop("labelKey", Some("GetItemKeys<T>"), true),
        make_prop("trailingIcon", Some("IconProps['name']"), true),
    ])];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
                name: "labelKey".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::Any)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                ),
                authored_evidence: test_authored_evidence(Some("any".to_string()), None),
                optional: true,
                exactness:
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                execution_status:
                    verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
                name: "trailingIcon".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::Any)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                ),
                authored_evidence: test_authored_evidence(Some("any".to_string()), None),
                optional: true,
                exactness:
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                execution_status:
                    verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
        ],
        define_props: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroProps {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "labelKey".to_string(),
                                ty: SourcePosition::Present(closed_leaf(PrimitiveName::Any)),
                                optional: true,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "trailingIcon".to_string(),
                                ty: SourcePosition::Present(closed_leaf(PrimitiveName::Any)),
                                optional: true,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let label_key = result
        .props
        .iter()
        .find(|prop| prop.name == "labelKey")
        .expect("labelKey prop should be extracted");
    let trailing_icon = result
        .props
        .iter()
        .find(|prop| prop.name == "trailingIcon")
        .expect("trailingIcon prop should be extracted");

    assert_eq!(
        label_key
            .publication
            .evidence()
            .map(AuthoredTypeEvidence::text),
        Some("GetItemKeys<T>")
    );
    assert_eq!(
        trailing_icon
            .publication
            .evidence()
            .map(AuthoredTypeEvidence::text),
        Some("IconProps['name']")
    );
}

#[test]
fn small_partial_props_keep_resolved_authority_and_authored_evidence() {
    let macros = vec![make_define_props(vec![
        make_prop("to", Some("RouteLocationRaw"), true),
        make_prop("href", Some("NuxtLinkProps['to']"), true),
    ])];
    let diagnostics = vec![verter_session_query::analysis::type_expand::ExpansionDiagnostic {
        reason: verter_session_query::analysis::type_expand::ExpansionStopReason::IndeterminateConditional,
        context: "conditional type could not be resolved".to_string(),
        property_name: Some("to".to_string()),
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
                name: "to".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_ref("EvaluatedShape")),
                    verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                ),
                authored_evidence: test_authored_evidence(
                    Some("RouteLocationRaw".to_string()),
                    None,
                ),
                optional: true,
                exactness: verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                execution_status: verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: diagnostics.clone(),
                declared_in_macro_type_arg: false,
            },
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
                name: "href".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_ref("EvaluatedShape")),
                    verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                ),
                authored_evidence: test_authored_evidence(
                    Some("NuxtLinkProps['to']".to_string()),
                    None,
                ),
                optional: true,
                exactness: verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                execution_status: verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: vec![verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                    reason:
                        verter_session_query::analysis::type_expand::ExpansionStopReason::IndeterminateConditional,
                    context: "conditional type could not be resolved".to_string(),
                    property_name: Some("href".to_string()),
                }],
                declared_in_macro_type_arg: false,
            },
        ],
        define_props: vec![verter_session_query::analysis::type_expand::ExpandedMacroProps {
            macro_index: 0,
            result: verter_session_query::analysis::type_expand::ExpansionResult::partial(
                verter_session_query::analysis::type_expand::ExpandedObjectShape {
                    domain_guarantee: None,
                    properties: vec![
                        verter_session_query::analysis::type_expand::ExpandedProperty {
                            name: "to".to_string(),
                            ty: SourcePosition::Present(closed_ref("EvaluatedShape")),
                            optional: true,
                            readonly: false,
                            visibility: verter_type_expr::MemberVisibility::Public,
                            declared_in_macro_type_arg: false,
                        },
                        verter_session_query::analysis::type_expand::ExpandedProperty {
                            name: "href".to_string(),
                            ty: SourcePosition::Present(closed_ref("EvaluatedShape")),
                            optional: true,
                            readonly: false,
                            visibility: verter_type_expr::MemberVisibility::Public,
                            declared_in_macro_type_arg: false,
                        },
                    ],
                    index_signatures: Vec::new(),
                    call_signatures: Vec::new(),
                },
                diagnostics,
            ),
        }],
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let to = result
        .props
        .iter()
        .find(|prop| prop.name == "to")
        .expect("to prop should be extracted");
    let href = result
        .props
        .iter()
        .find(|prop| prop.name == "href")
        .expect("href prop should be extracted");

    assert_eq!(
        to.publication.authority().source_position(),
        SourcePosition::Present(closed_ref("EvaluatedShape")),
        "the evaluator remains semantic authority before session policy",
    );
    assert_eq!(
        href.publication.authority().source_position(),
        SourcePosition::Present(closed_ref("EvaluatedShape")),
        "authored indexed-access spelling is evidence, not authority",
    );
    assert_eq!(
        to.publication.evidence().map(AuthoredTypeEvidence::text),
        Some("RouteLocationRaw")
    );
    assert_eq!(
        href.publication.evidence().map(AuthoredTypeEvidence::text),
        Some("NuxtLinkProps['to']")
    );
}

#[test]
fn partial_identifier_props_keep_resolved_authority_and_authored_evidence() {
    let macros = vec![make_define_props(Vec::new())];
    let mut imported = make_prop("as", Some("any"), true);
    imported.description = Some(
        "The element or component this component should render as when not a link.".to_string(),
    );
    imported.tags = vec![verter_session_query::analysis::types::JsdocTag {
        name: "defaultValue".to_string(),
        text: Some("'button'".to_string()),
    }];
    let resolved_macros = vec![ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        props: vec![resolved_prop_input(imported)],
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
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "as".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("ton")),
                verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
            ),
            authored_evidence: test_authored_evidence(Some("ton".to_string()), None),
            optional: true,
            exactness: verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        define_props: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroProps {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::partial(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "as".to_string(),
                                ty: SourcePosition::Present(closed_ref("ton")),
                                optional: true,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                    Vec::new(),
                ),
            },
        ],
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "as")
        .expect("as prop should be extracted");

    assert_eq!(
        prop.publication.authority().source_position(),
        SourcePosition::Present(closed_ref("ton")),
        "display quality cannot replace evaluator authority",
    );
    assert_eq!(
        prop.publication.evidence().map(AuthoredTypeEvidence::text),
        Some("any")
    );
    assert_eq!(prop.tags.len(), 1);
}

#[test]
fn partial_object_props_keep_resolved_authority_and_authored_evidence() {
    let macros = vec![make_define_props(vec![make_prop(
        "ui",
        Some("Button['slots']"),
        true,
    )])];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "ui".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("EvaluatedShape")),
                verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
            ),
            authored_evidence: test_authored_evidence(Some("Button['slots']".to_string()), None),
            optional: true,
            exactness: verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
            execution_status: verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: vec![verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                reason: verter_session_query::analysis::type_expand::ExpansionStopReason::UnsupportedOperator,
                context: "indexed access was preserved symbolically".to_string(),
                property_name: Some("ui".to_string()),
            }],
            declared_in_macro_type_arg: false,
        }],
        define_props: vec![verter_session_query::analysis::type_expand::ExpandedMacroProps {
            macro_index: 0,
            result: verter_session_query::analysis::type_expand::ExpansionResult::partial(
                verter_session_query::analysis::type_expand::ExpandedObjectShape {
                    domain_guarantee: None,
                    properties: vec![verter_session_query::analysis::type_expand::ExpandedProperty {
                        name: "ui".to_string(),
                        ty: SourcePosition::Present(closed_ref("EvaluatedShape")),
                        optional: true,
                        readonly: false,
                        visibility: verter_type_expr::MemberVisibility::Public,
                        declared_in_macro_type_arg: false,
                    }],
                    index_signatures: Vec::new(),
                    call_signatures: Vec::new(),
                },
                vec![verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                    reason: verter_session_query::analysis::type_expand::ExpansionStopReason::UnsupportedOperator,
                    context: "indexed access was preserved symbolically".to_string(),
                    property_name: Some("ui".to_string()),
                }],
            ),
        }],
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "ui")
        .expect("ui prop should be extracted");

    assert_eq!(
        prop.publication.authority().source_position(),
        SourcePosition::Present(closed_ref("EvaluatedShape")),
        "symbolic spelling remains evidence until structural session policy selects it",
    );
    assert_eq!(
        prop.publication.evidence().map(AuthoredTypeEvidence::text),
        Some("Button['slots']")
    );
}

#[test]
fn large_partial_props_keep_resolved_authority_and_authored_evidence() {
    let macros = vec![make_define_props(vec![make_prop(
        "mention",
        Some("boolean | Partial<Omit<MentionOptions, 'suggestion' | 'suggestions'>>"),
        true,
    )])];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "mention".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("EvaluatedShape")),
                verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
            ),
            authored_evidence: test_authored_evidence(
                Some(
                    "boolean | Partial<Omit<MentionOptions, 'suggestion' | 'suggestions'>>"
                        .to_string(),
                ),
                None,
            ),
            optional: true,
            exactness: verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
            execution_status: verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: vec![
                verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                    reason: verter_session_query::analysis::type_expand::ExpansionStopReason::BudgetExceeded,
                    context: "symbolic work limit reached".to_string(),
                    property_name: Some("mention".to_string()),
                },
                verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                    reason: verter_session_query::analysis::type_expand::ExpansionStopReason::UnresolvedReference,
                    context: "unresolved type reference 'MentionOptions'".to_string(),
                    property_name: Some("mention".to_string()),
                },
            ],
            declared_in_macro_type_arg: false,
        }],
        define_props: vec![verter_session_query::analysis::type_expand::ExpandedMacroProps {
            macro_index: 0,
            result: verter_session_query::analysis::type_expand::ExpansionResult::partial(
                verter_session_query::analysis::type_expand::ExpandedObjectShape {
                    domain_guarantee: None,
                    properties: vec![verter_session_query::analysis::type_expand::ExpandedProperty {
                        name: "mention".to_string(),
                        ty: SourcePosition::Present(closed_ref("EvaluatedShape")),
                        optional: true,
                        readonly: false,
                        visibility: verter_type_expr::MemberVisibility::Public,
                        declared_in_macro_type_arg: false,
                    }],
                    index_signatures: Vec::new(),
                    call_signatures: Vec::new(),
                },
                vec![verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                    reason: verter_session_query::analysis::type_expand::ExpansionStopReason::BudgetExceeded,
                    context: "symbolic work limit reached".to_string(),
                    property_name: Some("mention".to_string()),
                }],
            ),
        }],
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "mention")
        .expect("mention prop should be extracted");

    assert_eq!(
        prop.publication.authority().source_position(),
        SourcePosition::Present(closed_ref("EvaluatedShape")),
        "expansion size cannot overwrite evaluator authority"
    );
    assert_eq!(
        prop.publication.evidence().map(AuthoredTypeEvidence::text),
        Some("boolean | Partial<Omit<MentionOptions, 'suggestion' | 'suggestions'>>")
    );
}

#[test]
fn source_event_raw_signature_beats_backend_when_backend_widens_macro_payload() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineEmits,
        emit_fields: vec![verter_session_query::analysis::types::AnalyzedEmitField {
            name: "update:modelValue".to_string(),
            span: verter_span::Span::default(),
            call_signature_span: None,
            payload_type: Some(
                "[value: (T extends 'single' ? string : string[]) | undefined]".to_string(),
            ),
            description: None,
            tags: Vec::new(),
            payload: None,
            payload_expr_scope: None,
        }],
        ..make_define_props(vec![])
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "update:modelValue".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("EvaluatedShape")),
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            ),
            authored_evidence: test_authored_evidence(Some("string | undefined".to_string()), None),
            optional: false,
            exactness:
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let resolved_macros = vec![resolved_emit_macro_input(0, &macros[0].emit_fields)];
    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let event = result
        .events
        .iter()
        .find(|event| event.name == "update:modelValue")
        .expect("update:modelValue should be extracted");

    assert_eq!(
        event.raw_signature.as_deref(),
        Some("[value: (T extends 'single' ? string : string[]) | undefined]")
    );
}

#[test]
fn source_backed_update_events_keep_their_raw_emit_payloads() {
    let macros = vec![
        make_define_props(vec![make_prop(
            "modelValue",
            Some("string | string[]"),
            true,
        )]),
        AnalyzedMacro {
            edit_anchors: Default::default(),
            kind: AnalyzedMacroKind::DefineEmits,
            emit_fields: vec![verter_session_query::analysis::types::AnalyzedEmitField {
                name: "update:modelValue".to_string(),
                span: verter_span::Span::default(),
                call_signature_span: None,
                payload_type: Some(
                    "[value: (T extends 'single' ? string : string[]) | undefined]".to_string(),
                ),
                description: None,
                tags: Vec::new(),
                payload: None,
                payload_expr_scope: None,
            }],
            ..make_define_props(vec![])
        },
    ];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "modelValue".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("EvaluatedShape")),
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            ),
            authored_evidence: test_authored_evidence(
                Some("string | string[] | undefined".to_string()),
                None,
            ),
            optional: true,
            exactness:
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        define_props: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroProps {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "modelValue".to_string(),
                                ty: SourcePosition::Present(closed_ref("EvaluatedShape")),
                                optional: true,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        define_emits: Vec::new(),
        emits: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "update:modelValue".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("EvaluatedShape")),
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            ),
            authored_evidence: test_authored_evidence(
                Some("(T extends 'single' ? string : string[]) | undefined".to_string()),
                None,
            ),
            optional: false,
            exactness:
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let resolved_macros = vec![resolved_emit_macro_input(1, &macros[1].emit_fields)];
    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let event = result
        .events
        .iter()
        .find(|event| event.name == "update:modelValue")
        .expect("update:modelValue should be extracted");

    assert_eq!(
        event.raw_signature.as_deref(),
        Some("[value: (T extends 'single' ? string : string[]) | undefined]")
    );
}

#[test]
fn evaluated_tuple_event_raw_type_is_not_double_wrapped() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineEmits,
        emit_fields: vec![verter_session_query::analysis::types::AnalyzedEmitField {
            name: "update:modelValue".to_string(),
            span: verter_span::Span::default(),
            call_signature_span: None,
            payload_type: Some("[date: CalendarModelValue<R, M>]".to_string()),
            description: None,
            tags: Vec::new(),
            payload: lower_for_test(Some("[date: CalendarModelValue<R, M>]")).0,
            payload_expr_scope: lower_for_test(Some("[date: CalendarModelValue<R, M>]")).1,
        }],
        ..make_define_props(vec![])
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "update:modelValue".to_string(),
            authority: test_authority(
                SourcePosition::Present(closed_ref("EvaluatedShape")),
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            ),
            authored_evidence: test_authored_evidence(
                Some("[date: CalendarModelValue<R, M>]".to_string()),
                None,
            ),
            optional: false,
            exactness:
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let resolved_macros = vec![resolved_emit_macro_input(0, &macros[0].emit_fields)];
    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let event = result
        .events
        .iter()
        .find(|event| event.name == "update:modelValue")
        .expect("update:modelValue should be extracted");

    assert_eq!(
        event.raw_signature.as_deref(),
        Some("[date: CalendarModelValue<R, M>]"),
        "evaluated tuple payload displays should be preserved as-is"
    );
}

#[test]
fn expanded_slot_bindings_preserve_source_binding_order() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![verter_session_query::analysis::types::AnalyzedSlotField {
            props_anchor: Default::default(),
            name: "default".to_string(),
            is_required: false,
            span: verter_span::Span::default(),
            bindings: vec![
                verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                    name: "item".to_string(),
                    type_annotation: Some("T".to_string()),
                    span: verter_span::Span::default(),
                    payload: lower_for_test(Some("T")).0,
                    binding_expr_scope: lower_for_test(Some("T")).1,
                },
                verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                    name: "index".to_string(),
                    type_annotation: Some("number".to_string()),
                    span: verter_span::Span::default(),
                    payload: lower_for_test(Some("number")).0,
                    binding_expr_scope: lower_for_test(Some("number")).1,
                },
                verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                    name: "open".to_string(),
                    type_annotation: Some("boolean".to_string()),
                    span: verter_span::Span::default(),
                    payload: lower_for_test(Some("boolean")).0,
                    binding_expr_scope: lower_for_test(Some("boolean")).1,
                },
            ],
            return_type: None,
            description: None,
            tags: Vec::new(),
            payload: None,
            return_expr_scope: None,
        }],
        ..make_define_props(vec![])
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "default".to_string(),
                                ty: SourcePosition::Present(closed_ref("EvaluatedShape")),
                                optional: true,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let slot = result
        .slots
        .iter()
        .find(|slot| slot.name == "default")
        .expect("default slot should be extracted");
    let binding_names: Vec<_> = slot
        .bindings
        .iter()
        .map(|binding| binding.name.as_str())
        .collect();

    assert_eq!(binding_names, vec!["item", "index", "open"]);
}

#[test]
fn resolved_slots_merge_local_details_and_append_new_slots() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![verter_session_query::analysis::types::AnalyzedSlotField {
            props_anchor: Default::default(),
            name: "default".to_string(),
            is_required: false,
            span: verter_span::Span::default(),
            bindings: vec![
                verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                    name: "item".to_string(),
                    type_annotation: Some("string".to_string()),
                    span: verter_span::Span::default(),
                    payload: lower_for_test(Some("string")).0,
                    binding_expr_scope: lower_for_test(Some("string")).1,
                },
            ],
            return_type: None,
            description: None,
            tags: Vec::new(),
            payload: None,
            return_expr_scope: None,
        }],
        ..make_define_props(vec![])
    }];
    let resolved_macros = vec![ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        exposed: Vec::new(),
        props: Vec::new(),
        emits: Vec::new(),
        default_keys: Vec::new(),
        slot_return_publications: Vec::new(),
        slots: vec![
            verter_session_query::analysis::types::AnalyzedSlotField {
                props_anchor: Default::default(),
                name: "default".to_string(),
                is_required: true,
                span: verter_span::Span::default(),
                bindings: vec![
                    verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                        name: "row".to_string(),
                        type_annotation: Some("number".to_string()),
                        span: verter_span::Span::default(),
                        payload: lower_for_test(Some("number")).0,
                        binding_expr_scope: lower_for_test(Some("number")).1,
                    },
                ],
                return_type: Some("VNode[]".to_string()),
                description: Some("resolved default slot".to_string()),
                tags: Vec::new(),
                payload: lower_for_test(Some("VNode[]")).0,
                return_expr_scope: lower_for_test(Some("VNode[]")).1,
            },
            verter_session_query::analysis::types::AnalyzedSlotField {
                props_anchor: Default::default(),
                name: "header".to_string(),
                is_required: false,
                span: verter_span::Span::default(),
                bindings: Vec::new(),
                return_type: Some("any".to_string()),
                description: Some("resolved header slot".to_string()),
                tags: Vec::new(),
                payload: lower_for_test(Some("any")).0,
                return_expr_scope: lower_for_test(Some("any")).1,
            },
        ],
        props_guarantee: None,
        events_guarantee: None,
        slots_guarantee: None,
        models_guarantee: None,
        exposed_guarantee: None,
    }];

    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;

    let result = extract_component_meta(input);
    let slot_names: Vec<&str> = result.slots.iter().map(|slot| slot.name.as_str()).collect();
    let default_slot = result
        .slots
        .iter()
        .find(|slot| slot.name == "default")
        .expect("default slot should exist");

    assert!(
        slot_names.contains(&"default") && slot_names.contains(&"header"),
        "resolved-only slots should be appended, got: {slot_names:?}"
    );
    assert!(
        default_slot.is_required,
        "resolved metadata should upgrade required status"
    );
    assert_eq!(
        default_slot.description.as_deref(),
        Some("resolved default slot"),
        "resolved descriptions should fill missing local docs"
    );
    assert_eq!(
        default_slot.return_type.as_deref(),
        Some("VNode[]"),
        "resolved return types should survive slot merging"
    );
    let binding_names: Vec<&str> = default_slot
        .bindings
        .iter()
        .map(|binding| binding.name.as_str())
        .collect();
    assert_eq!(
        binding_names,
        vec!["item", "row"],
        "resolved bindings should merge without dropping local bindings"
    );
    let header_slot = result
        .slots
        .iter()
        .find(|slot| slot.name == "header")
        .expect("header slot should exist");
    assert_eq!(
        header_slot.return_type.as_deref(),
        Some("any"),
        "resolved-only slots should preserve return types"
    );
}

// ---------------------------------------------------------------------------
// Models
// ---------------------------------------------------------------------------

#[test]
fn extracts_model_from_define_model() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineModel,
        model_name: None, // default model → "modelValue"
        prop_fields: vec![
            make_prop("modelValue", Some("string"), true),
            make_prop(
                "modelModifiers",
                Some("Partial<Record<'trim', true>>"),
                true,
            ),
        ],
        ..make_define_props(vec![])
    }];

    let result = extract_component_meta(model_input(&macros, &resolved_model_inputs(&macros)));

    assert_eq!(result.models.len(), 1);
    assert_eq!(result.models[0].name, "modelValue");
    assert_eq!(
        result.props.len(),
        2,
        "defineModel should publish the model value and modifiers props"
    );
    assert_eq!(result.props[0].name, "modelValue");
    assert_eq!(result.props[1].name, "modelModifiers");
    assert!(!result.props[1].required);
    assert!(!result.props[1].has_default);
    assert_eq!(
        result.events.len(),
        1,
        "defineModel should synthesize an update event"
    );
    assert_eq!(result.events[0].name, "update:modelValue");
}

#[test]
fn define_model_without_default_stays_optional_in_component_meta() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineModel,
        model_name: None, // default model → "modelValue"
        prop_fields: vec![make_prop("modelValue", Some("string"), true)],
        ..make_define_props(vec![])
    }];

    let result = extract_component_meta(model_input(&macros, &resolved_model_inputs(&macros)));
    let model_prop = result
        .props
        .iter()
        .find(|prop| prop.name == "modelValue")
        .expect("defineModel should synthesize a model prop");
    let model_event = result
        .events
        .iter()
        .find(|event| event.name == "update:modelValue")
        .expect("defineModel should synthesize an update event");

    assert!(
        !model_prop.required,
        "defineModel without required/default should keep modelValue optional"
    );
    assert_eq!(
        model_prop
            .publication
            .evidence()
            .map(AuthoredTypeEvidence::text),
        Some("string"),
        "defineModel should preserve the declared prop raw type"
    );
    assert_eq!(
        model_event.raw_signature.as_deref(),
        Some("[value: string | undefined]"),
        "defineModel should keep the update event raw signature aligned with the declared model payload"
    );
}

/// A DEFAULTED model's `update:<name>` event displays a BARE payload
/// (`[value: T]`) — the model ref always holds a value once a default
/// exists, so the event never emits `undefined`. Only an UNDEFAULTED
/// optional model surfaces `[value: T | undefined]` (pinned by
/// `define_model_without_default_stays_optional_in_component_meta`
/// and re-asserted by the control below).
#[test]
fn define_model_with_default_emits_bare_update_event_payload() {
    // `defineModel<string>('title', { default: 'untitled' })` — the
    // analyzer always pairs a default key with its authored value entry.
    let defaulted = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineModel,
        model_name: Some("title".to_string()),
        prop_fields: vec![make_prop("title", Some("string"), true)],
        default_keys: vec!["title".to_string()],
        default_values: vec![
            verter_session_query::analysis::types::AnalyzedDefaultValue {
                key: "title".to_string(),
                value: "'untitled'".to_string(),
                span: verter_span::Span::default(),
            },
        ],
        ..make_define_props(vec![])
    }];

    let result =
        extract_component_meta(model_input(&defaulted, &resolved_model_inputs(&defaulted)));
    let model_prop = result
        .props
        .iter()
        .find(|prop| prop.name == "title")
        .expect("defaulted defineModel should synthesize a model prop");
    let model_event = result
        .events
        .iter()
        .find(|event| event.name == "update:title")
        .expect("defaulted defineModel should synthesize an update event");

    assert!(
        !model_prop.required,
        "a defaulted model prop stays not-required"
    );
    assert!(
        model_prop.has_default,
        "the default key must surface as has_default on the model prop"
    );
    assert_eq!(
        model_event.raw_signature.as_deref(),
        Some("[value: string]"),
        "a DEFAULTED model's update event payload displays BARE `[value: T]`, \
         never `[value: T | undefined]`"
    );

    // Control: an UNDEFAULTED optional model keeps the optionalized
    // event display.
    let undefaulted = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineModel,
        model_name: Some("draft".to_string()),
        prop_fields: vec![make_prop("draft", Some("string"), true)],
        ..make_define_props(vec![])
    }];

    let control = extract_component_meta(model_input(
        &undefaulted,
        &resolved_model_inputs(&undefaulted),
    ));
    let control_event = control
        .events
        .iter()
        .find(|event| event.name == "update:draft")
        .expect("undefaulted defineModel should synthesize an update event");
    assert_eq!(
        control_event.raw_signature.as_deref(),
        Some("[value: string | undefined]"),
        "an UNDEFAULTED optional model's update event display stays `[value: T | undefined]`"
    );
}

/// The authored `defineModel` default VALUE threads onto the synthesized
/// model prop: `default_value` carries the verbatim source text and the
/// `@defaultValue` tag derives from it, so `has_default` and
/// `default_value` never diverge.
#[test]
fn define_model_threads_default_value_into_synthesized_prop() {
    // `defineModel<boolean>('defaulted', { default: false })`
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineModel,
        model_name: Some("defaulted".to_string()),
        prop_fields: vec![make_prop("defaulted", Some("boolean"), true)],
        default_keys: vec!["defaulted".to_string()],
        default_values: vec![
            verter_session_query::analysis::types::AnalyzedDefaultValue {
                key: "defaulted".to_string(),
                value: "false".to_string(),
                span: verter_span::Span::default(),
            },
        ],
        ..make_define_props(vec![])
    }];

    let result = extract_component_meta(model_input(&macros, &resolved_model_inputs(&macros)));
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "defaulted")
        .expect("defaulted defineModel should synthesize a model prop");

    assert!(prop.has_default, "the default must surface as has_default");
    assert_eq!(
        prop.default_value.as_deref(),
        Some("false"),
        "the authored default VALUE must thread onto the synthesized model prop"
    );
    let tag = prop
        .tags
        .iter()
        .find(|tag| tag.name == "defaultValue")
        .expect("a threaded default value must synthesize the @defaultValue tag");
    assert_eq!(tag.text.as_deref(), Some("false"));
}

/// The untyped `defineModel('flag', { default: false })` form (no type
/// argument, so no analyzer prop field) threads the default value the same
/// way as the typed form.
#[test]
fn untyped_define_model_threads_default_value_into_synthesized_prop() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineModel,
        model_name: Some("flag".to_string()),
        default_keys: vec!["flag".to_string()],
        default_values: vec![
            verter_session_query::analysis::types::AnalyzedDefaultValue {
                key: "flag".to_string(),
                value: "false".to_string(),
                span: verter_span::Span::default(),
            },
        ],
        ..make_define_props(vec![])
    }];

    let result = extract_component_meta(model_input(&macros, &resolved_model_inputs(&macros)));
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "flag")
        .expect("untyped defaulted defineModel should synthesize a model prop");

    assert!(prop.has_default);
    assert_eq!(prop.default_value.as_deref(), Some("false"));
    let tag = prop
        .tags
        .iter()
        .find(|tag| tag.name == "defaultValue")
        .expect("a threaded default value must synthesize the @defaultValue tag");
    assert_eq!(tag.text.as_deref(), Some("false"));
}

/// A model prop already declared by `defineProps` receives the model's
/// default value on the reconciliation path too.
#[test]
fn define_model_default_value_updates_existing_prop() {
    let macros = vec![
        AnalyzedMacro {
            edit_anchors: Default::default(),
            kind: AnalyzedMacroKind::DefineProps,
            ..make_define_props(vec![make_prop("modelValue", Some("string"), true)])
        },
        AnalyzedMacro {
            edit_anchors: Default::default(),
            kind: AnalyzedMacroKind::DefineModel,
            model_name: None,
            prop_fields: vec![make_prop("modelValue", Some("string"), true)],
            default_keys: vec!["modelValue".to_string()],
            default_values: vec![
                verter_session_query::analysis::types::AnalyzedDefaultValue {
                    key: "modelValue".to_string(),
                    value: "'fallback'".to_string(),
                    span: verter_span::Span::default(),
                },
            ],
            ..make_define_props(vec![])
        },
    ];

    let result = extract_component_meta(model_input(&macros, &resolved_model_inputs(&macros)));
    assert_eq!(
        result
            .props
            .iter()
            .filter(|prop| prop.name == "modelValue")
            .count(),
        1,
        "the declared prop and the model prop must reconcile into one"
    );
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "modelValue")
        .expect("the reconciled model prop should exist");
    assert!(prop.has_default);
    assert_eq!(
        prop.default_value.as_deref(),
        Some("'fallback'"),
        "the model default VALUE must land on the pre-existing declared prop"
    );
}

/// Negative control: a model without an authored `default` keeps
/// `default_value` unset and synthesizes no `@defaultValue` tag.
#[test]
fn define_model_without_default_keeps_default_value_none() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineModel,
        model_name: Some("plain".to_string()),
        prop_fields: vec![make_prop("plain", Some("string"), true)],
        ..make_define_props(vec![])
    }];

    let result = extract_component_meta(model_input(&macros, &resolved_model_inputs(&macros)));
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "plain")
        .expect("defineModel should synthesize a model prop");

    assert!(!prop.has_default, "no authored default → has_default false");
    assert!(
        prop.default_value.is_none(),
        "no authored default → no default value text"
    );
    assert!(
        !prop.tags.iter().any(|tag| tag.name == "defaultValue"),
        "no authored default → no synthesized @defaultValue tag"
    );
}

#[test]
fn define_model_reconciles_existing_model_value_prop_from_define_props() {
    let macros = vec![
        AnalyzedMacro {
            edit_anchors: Default::default(),
            kind: AnalyzedMacroKind::DefineProps,
            ..make_define_props(vec![])
        },
        AnalyzedMacro {
            edit_anchors: Default::default(),
            kind: AnalyzedMacroKind::DefineModel,
            model_name: None,
            prop_fields: vec![make_prop("modelValue", Some("string"), true)],
            ..make_define_props(vec![])
        },
    ];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
                name: "modelValue".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                ),
                authored_evidence: test_authored_evidence(Some("string".to_string()), None),
                optional: false,
                exactness:
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                execution_status:
                    verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
                name: "label".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                ),
                authored_evidence: test_authored_evidence(Some("string".to_string()), None),
                optional: false,
                exactness:
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                execution_status:
                    verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
        ],
        define_props: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroProps {
                macro_index: 0,
                result:
                    verter_session_query::analysis::type_expand::ExpansionResult::exact_symbolic(
                        verter_session_query::analysis::type_expand::ExpandedObjectShape {
                            domain_guarantee: None,
                            properties: vec![
                                verter_session_query::analysis::type_expand::ExpandedProperty {
                                    name: "label".to_string(),
                                    ty: SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                                    optional: false,
                                    readonly: false,
                                    visibility: verter_type_expr::MemberVisibility::Public,
                                    declared_in_macro_type_arg: false,
                                },
                                verter_session_query::analysis::type_expand::ExpandedProperty {
                                    name: "modelValue".to_string(),
                                    ty: SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                                    optional: false,
                                    readonly: false,
                                    visibility: verter_type_expr::MemberVisibility::Public,
                                    declared_in_macro_type_arg: false,
                                },
                            ],
                            index_signatures: Vec::new(),
                            call_signatures: Vec::new(),
                        },
                    ),
            },
        ],
        define_emits: Vec::new(),
        emits: vec![verter_session_query::analysis::type_expand::ExpandedField {
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            name: "update:modelValue".to_string(),
            authority: test_authority(
                SourcePosition::Present(synthesized_tuple(&[(
                    Some("value"),
                    LeafTypeFact::Primitive(PrimitiveName::String),
                )])),
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            ),
            authored_evidence: test_authored_evidence(Some("[value: string]".to_string()), None),
            optional: false,
            exactness:
                verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
            execution_status:
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
            diagnostics: Vec::new(),
            declared_in_macro_type_arg: false,
        }],
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let resolved = resolved_model_inputs(&macros);
    let mut input = model_input(&macros, &resolved);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    let model_prop = result
        .props
        .iter()
        .find(|prop| prop.name == "modelValue")
        .expect("modelValue prop should be present");
    let model_event = result
        .events
        .iter()
        .find(|event| event.name == "update:modelValue")
        .expect("update:modelValue event should be present");

    assert!(
        !model_prop.required,
        "defineModel should reconcile an existing modelValue prop back to optional"
    );
    assert_eq!(
        model_prop
            .publication
            .evidence()
            .map(AuthoredTypeEvidence::text),
        Some("string"),
        "defineModel should keep the symbolic model raw type on the reconciled prop"
    );
    assert_eq!(
        model_event.raw_signature.as_deref(),
        Some("[value: string | undefined]"),
        "defineModel should keep the reconciled update event signature"
    );
}

/// A `defineModel` macro's prop, model and update event publish the
/// host-resolved surface row, never the analyzer's own model prop field.
/// The fixture's analyzer field (`string`, optional) disagrees with the
/// resolved row (`Choice`, required): the resolved row wins whole, and a
/// macro the resolved surface answered no row for publishes no model type
/// rather than the analyzer field's.
#[test]
fn define_model_publishes_only_the_resolved_surface_row() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineModel,
        model_name: Some("choice".to_string()),
        prop_fields: vec![make_prop("choice", Some("string"), true)],
        ..make_define_props(vec![])
    }];
    let resolved = vec![ResolvedMacroInput {
        props: vec![resolved_prop_input(make_prop(
            "choice",
            Some("Choice"),
            false,
        ))],
        ..resolved_model_inputs(&macros).remove(0)
    }];

    let result = extract_component_meta(model_input(&macros, &resolved));
    let prop = result
        .props
        .iter()
        .find(|prop| prop.name == "choice")
        .expect("the model prop publishes");
    let event = result
        .events
        .iter()
        .find(|event| event.name == "update:choice")
        .expect("the model update event publishes");
    assert_eq!(
        prop.publication.evidence().map(AuthoredTypeEvidence::text),
        Some("Choice"),
        "the model prop publishes the resolved row's type"
    );
    assert!(
        prop.required,
        "the model prop's optionality is the resolved row's (required), not the analyzer field's"
    );
    assert_eq!(
        event.raw_signature.as_deref(),
        Some("[value: Choice]"),
        "the update event payload is the resolved row's type"
    );
    assert_eq!(
        result.models[0].type_source,
        SourcePosition::Present(authored_source(0)),
        "the model type source is the resolved row's"
    );

    let mut with_event = resolved.clone();
    let payload_text = "[emitted: Choice]";
    let (payload, payload_expr_scope) = lower_for_test(Some(payload_text));
    with_event[0].emits = vec![resolved_emit_input(
        verter_session_query::analysis::types::AnalyzedEmitField {
            name: "update:choice".to_string(),
            span: verter_span::Span::default(),
            call_signature_span: None,
            payload_type: Some(payload_text.to_string()),
            payload,
            payload_expr_scope,
            description: None,
            tags: Vec::new(),
        },
    )];
    let with_event = extract_component_meta(model_input(&macros, &with_event));
    assert_eq!(
        with_event
            .events
            .iter()
            .find(|event| event.name == "update:choice")
            .and_then(|event| event.raw_signature.as_deref()),
        Some(payload_text),
        "the update event keeps its own row's authored spelling"
    );

    let unanswered = extract_component_meta(model_input(&macros, &[]));
    let prop = unanswered
        .props
        .iter()
        .find(|prop| prop.name == "choice")
        .expect("the model prop still publishes by name");
    assert_eq!(
        prop.publication.evidence(),
        None,
        "without a resolved row the analyzer field's `string` is never published"
    );
    assert_eq!(
        prop.publication.source_position(),
        SourcePosition::unannotated(),
        "without a resolved row the model prop carries no type source"
    );
    assert_eq!(
        unanswered.models[0].type_source,
        SourcePosition::unannotated(),
        "without a resolved row the model carries no type source"
    );
}

#[test]
fn extracts_named_model() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineModel,
        model_name: Some("title".to_string()),
        prop_fields: vec![make_prop("title", Some("string"), true)],
        ..make_define_props(vec![])
    }];

    let result = extract_component_meta(model_input(&macros, &resolved_model_inputs(&macros)));

    assert_eq!(result.models.len(), 1);
    assert_eq!(result.models[0].name, "title");
}

// ---------------------------------------------------------------------------
// Exposed
// ---------------------------------------------------------------------------

#[test]
fn extracts_exposed_from_define_expose() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineExpose,
        runtime_members_fully_enumerated: false,
        expose_fields: vec![AnalyzedExposeField {
            name: "focus".to_string(),
            span: Some(verter_span::Span::new(0, 5)),
            payload: None,
            type_expr_scope: None,
            referenced_binding: None,
            description: None,
            tags: Vec::new(),
        }],
        ..make_define_props(vec![])
    }];

    let result = extract_component_meta(empty_input(&macros));

    assert_eq!(result.exposed.len(), 1);
    assert_eq!(result.exposed[0].name, "focus");
}

#[test]
fn runtime_macro_domains_require_an_enumeration_certificate() {
    use verter_session_query::analysis::component_meta::MetadataFactGuarantee;
    for (source, enumerated) in [
        ("defineProps({ ...shared, a: String })", false),
        ("defineProps({ [key]: Number, a: String })", false),
        ("defineProps(shared)", false),
        ("defineProps({ a: String })", true),
        ("defineProps()", true),
        ("defineEmits(events)", false),
        ("defineEmits(['saved'])", true),
        ("defineEmits()", true),
        ("defineExpose({ ...api, ready: true })", false),
        ("defineExpose({ ready: true })", true),
        ("defineExpose()", true),
    ] {
        let allocator = oxc_allocator::Allocator::new();
        let snapshot =
            crate::analysis::build_script_analysis(source, oxc_span::SourceType::ts(), &allocator);
        assert_eq!(snapshot.macros.len(), 1, "{source}");
        let result = extract_component_meta(empty_input(&snapshot.macros));
        let claim = match snapshot.macros[0].kind {
            AnalyzedMacroKind::DefineProps => &result.domain_guarantees.props,
            AnalyzedMacroKind::DefineEmits => &result.domain_guarantees.events,
            _ => &result.domain_guarantees.exposed,
        };
        assert_eq!(
            claim,
            &if enumerated {
                MetadataFactGuarantee::complete(false)
            } else {
                MetadataFactGuarantee {
                    kind: 2,
                    open: true,
                    causes: vec![103],
                }
            },
            "{source}"
        );
    }
}

#[test]
fn resolved_macro_domain_claims_do_not_require_expansion_rows() {
    use verter_session_query::analysis::component_meta::MetadataFactGuarantee;
    for kind in [
        AnalyzedMacroKind::DefineProps,
        AnalyzedMacroKind::DefineEmits,
        AnalyzedMacroKind::DefineSlots,
    ] {
        let macros = [AnalyzedMacro {
            kind,
            ..make_define_props(Vec::new())
        }];
        let open = MetadataFactGuarantee::complete(true);
        let mut row = ResolvedMacroInput::default();
        match kind {
            AnalyzedMacroKind::DefineProps => row.props_guarantee = Some(open.clone()),
            AnalyzedMacroKind::DefineEmits => row.events_guarantee = Some(open.clone()),
            _ => row.slots_guarantee = Some(open.clone()),
        }
        let rows = [row];
        let mut input = empty_input(&macros);
        input.resolved_macros = &rows;
        let result = extract_component_meta(input);
        let claim = match kind {
            AnalyzedMacroKind::DefineProps => &result.domain_guarantees.props,
            AnalyzedMacroKind::DefineEmits => &result.domain_guarantees.events,
            _ => &result.domain_guarantees.slots,
        };
        assert_eq!(claim, &open, "{kind:?}");
    }
}

/// `.bindings` holds TWO same-spelling rows of different owners. The
/// expose consumer must join on `(owner, name)` — the same match
/// constructors already use — never first-name. The module-owned
/// constructor shadow is listed FIRST so a name-only `find` would
/// publish its type.
#[test]
fn extract_exposed_matches_resolved_binding_owner_not_first_name() {
    let instance = verter_type_expr::TopLevelOwnerId::instance(0);
    let module = verter_type_expr::TopLevelOwnerId::module(0);
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineExpose,
        owner: instance,
        runtime_members_fully_enumerated: false,
        expose_fields: vec![AnalyzedExposeField {
            name: "String".to_string(),
            span: Some(verter_span::Span::new(0, 6)),
            payload: None,
            type_expr_scope: None,
            referenced_binding: Some(verter_type_expr::DeclBindingKey::new(instance, "String")),
            description: None,
            tags: Vec::new(),
        }],
        ..make_define_props(vec![])
    }];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        bindings: vec![
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: module,
                name: "String".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                ),
                authored_evidence: test_authored_evidence(None, None),
                optional: false,
                exactness:
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                execution_status:
                    verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: instance,
                name: "String".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                ),
                authored_evidence: test_authored_evidence(None, None),
                optional: false,
                exactness:
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                execution_status:
                    verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
        ],
        ..Default::default()
    };
    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);
    assert_eq!(result.exposed.len(), 1);
    assert_eq!(
        result.exposed[0].type_source.present(),
        Some(&closed_leaf(PrimitiveName::Number)),
        "expose must pick the instance-owned same-name binding, not the \
         first name match (the module constructor's string type)"
    );
    assert_ne!(
        result.exposed[0].type_source.present(),
        Some(&closed_leaf(PrimitiveName::String)),
        "the module-owned constructor of the same spelling must not type \
         the instance-owned exposure"
    );
}

/// Type-argument-only `defineExpose<T>()` has no object-literal counterpart
/// and therefore no stored `DeclBindingKey`. Expansion metadata must come
/// from the `(macro_index, name)` exposed lane, never a first-name
/// `.bindings` lookup: a module-owned constructor of the same spelling is
/// listed FIRST in `.bindings` so a name-only `find` would publish its
/// Incomplete expansion (and its diagnostic) onto the type-arg member.
#[test]
fn extract_exposed_type_arg_only_expansion_ignores_same_spelling_bindings_row() {
    let instance = verter_type_expr::TopLevelOwnerId::instance(0);
    let module = verter_type_expr::TopLevelOwnerId::module(0);
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineExpose,
        owner: instance,
        runtime_members_fully_enumerated: false,
        expose_fields: Vec::new(),
        ..make_define_props(vec![])
    }];
    let ctor_diagnostic = verter_session_query::analysis::type_expand::ExpansionDiagnostic {
        reason:
            verter_session_query::analysis::type_expand::ExpansionStopReason::UnresolvedReference,
        context: "module-ctor-shadow".to_string(),
        property_name: Some("String".to_string()),
    };
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        bindings: vec![
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: module,
                name: "String".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                ),
                authored_evidence: test_authored_evidence(None, None),
                optional: false,
                exactness:
                    verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                execution_status:
                    verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: vec![ctor_diagnostic.clone()],
                declared_in_macro_type_arg: false,
            },
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: instance,
                name: "String".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                ),
                authored_evidence: test_authored_evidence(None, None),
                optional: false,
                exactness:
                    verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
                execution_status:
                    verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
        ],
        ..Default::default()
    };
    let resolved_macros = vec![ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        exposed: vec![crate::analysis::component_meta::ResolvedExposeInput {
            field: AnalyzedExposeField {
                name: "String".to_string(),
                span: None,
                payload: None,
                type_expr_scope: None,
                referenced_binding: None,
                description: None,
                tags: Vec::new(),
            },
            authority: verter_type_expr::ResolvedTypeAuthority::present(
                closed_leaf(PrimitiveName::Number),
                verter_type_expr::ResolutionExactness::ExactConcrete,
                verter_type_expr::ResolutionProvenance::FrameworkSurface,
                std::sync::Arc::from([]),
            ),
            authored_evidence: None,
        }],
        ..Default::default()
    }];
    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);
    input.resolved_macros = &resolved_macros;

    let result = extract_component_meta(input);
    assert_eq!(result.exposed.len(), 1);
    assert_eq!(
        result.exposed[0].type_source.present(),
        Some(&closed_leaf(PrimitiveName::Number)),
        "type-arg-only expose publishes the resolved type-argument source, \
         never a .bindings lookup"
    );
    let expansion = result.exposed[0]
        .type_expansion
        .as_ref()
        .expect("type-arg-only expansion metadata must come from the exposed lane");
    assert_eq!(
        expansion.exactness,
        verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
        "expansion must be the exposed-lane ExactConcrete, not the \
         first-name .bindings constructor's Incomplete"
    );
    assert!(
        expansion.diagnostics.is_empty(),
        "the module constructor's expansion diagnostic must not contaminate \
         the type-arg-only member, got {:?}",
        expansion.diagnostics
    );
    assert!(
        !expansion
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.context == "module-ctor-shadow"),
        "the other owner's expansion must be absent from the published member"
    );
}

#[test]
fn resolved_macros_supply_imported_metadata_without_snapshot_mutation() {
    let macros = vec![make_define_props(Vec::new())];
    let resolved_fields = vec![
        make_prop("imported", Some("string"), false),
        make_prop("optionalImported", Some("number"), true),
    ];
    let resolved_macros = vec![ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        props: resolved_fields
            .into_iter()
            .map(resolved_prop_input)
            .collect(),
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
    }];

    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;

    let result = extract_component_meta(input);
    let names: Vec<&str> = result.props.iter().map(|prop| prop.name.as_str()).collect();

    assert!(
        names.contains(&"imported"),
        "component_meta should project host-supplied imported props without mutating macros: {:?}",
        names
    );
    assert!(
        names.contains(&"optionalImported"),
        "component_meta should project all supplied resolved props: {:?}",
        names
    );
}

#[test]
fn resolved_prop_callable_role_survives_component_meta_extraction() {
    let macros = vec![make_define_props(Vec::new())];
    let mut prop = resolved_prop_input(make_prop("row", Some("DisplayWasPerturbed"), false));
    let expected = verter_type_expr::PropCallableRole::SvelteSnippet {
        symbol: verter_type_expr::ResolvedSymbolIdentity {
            canonical_id: "/node_modules/svelte/index.d.ts".into(),
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            symbol: "Snippet".into(),
        },
        exactness: ResolutionExactness::ExactSymbolic,
        provenance: ResolutionProvenance::FrameworkSurface,
    };
    prop.callable_role = expected.clone();
    let resolved_macros = vec![ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        props: vec![prop],
        ..Default::default()
    }];

    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;
    let result = extract_component_meta(input);

    assert_eq!(result.props[0].callable_role, expected);
}

#[test]
fn resolved_macros_merge_with_local_prop_fields_for_mixed_type_sources() {
    let macros = vec![make_define_props(vec![make_prop(
        "localOnly",
        Some("string"),
        false,
    )])];
    let resolved_macros = vec![ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        props: vec![resolved_prop_input(make_prop(
            "importedOnly",
            Some("number"),
            true,
        ))],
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
    }];

    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;

    let result = extract_component_meta(input);
    let names: Vec<&str> = result.props.iter().map(|prop| prop.name.as_str()).collect();

    assert!(
        names.contains(&"localOnly"),
        "local prop fields should still be projected: {:?}",
        names
    );
    assert!(
        names.contains(&"importedOnly"),
        "host-resolved imported fields should merge with local fields for mixed type sources: {:?}",
        names
    );
}

#[test]
fn native_framework_input_preserves_defaults_duplicate_event_publications_and_slot_return() {
    let macros = Vec::new();
    let slot_payload = lower_for_test(Some("number"));
    let resolved_macros = vec![ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        props: vec![resolved_prop_input(make_prop(
            "count",
            Some("number"),
            true,
        ))],
        emits: vec![
            resolved_emit_input(verter_session_query::analysis::types::AnalyzedEmitField {
                name: "save".to_string(),
                span: verter_span::Span::default(),
                call_signature_span: None,
                payload_type: Some("[value: string]".to_string()),
                payload: lower_for_test(Some("[value: string]")).0,
                payload_expr_scope: lower_for_test(Some("[value: string]")).1,
                description: None,
                tags: Vec::new(),
            }),
            resolved_emit_input(verter_session_query::analysis::types::AnalyzedEmitField {
                name: "save".to_string(),
                span: verter_span::Span::default(),
                call_signature_span: None,
                payload_type: Some("[index?: number]".to_string()),
                payload: Some(test_payload(1)),
                payload_expr_scope: Some(verter_type_expr::TypeExprScope::new("test:fixture")),
                description: None,
                tags: Vec::new(),
            }),
        ],
        slots: vec![verter_session_query::analysis::types::AnalyzedSlotField {
            props_anchor: Default::default(),
            name: "itemRow".to_string(),
            is_required: false,
            span: verter_span::Span::default(),
            bindings: Vec::new(),
            return_type: Some("number".to_string()),
            description: None,
            tags: Vec::new(),
            payload: slot_payload.0,
            return_expr_scope: slot_payload.1,
        }],
        slot_return_publications: Vec::new(),
        exposed: Vec::new(),
        default_keys: vec!["count".to_string()],
        props_guarantee: None,
        events_guarantee: None,
        slots_guarantee: None,
        models_guarantee: None,
        exposed_guarantee: None,
    }];
    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved_macros;

    let result = extract_component_meta(input);
    assert!(result.props[0].has_default);
    assert_eq!(
        result
            .events
            .iter()
            .map(|event| event.name.as_str())
            .collect::<Vec<_>>(),
        vec!["save", "save"]
    );
    assert_ne!(
        result.events[0].publication.result().source_position(),
        result.events[1].publication.result().source_position(),
        "duplicate rows retain their own A1 publication authority"
    );
    let publication = result.slots[0]
        .return_publication
        .as_ref()
        .expect("meaningful native slot returns carry producer-owned A1 authority");
    assert_eq!(
        publication.authority().exactness(),
        Some(ResolutionExactness::ExactSymbolic)
    );
    assert_eq!(
        publication.authority().provenance(),
        ResolutionProvenance::FrameworkSurface
    );
    assert!(
        publication.evidence().is_some(),
        "the producer must retain authored slot-return evidence"
    );
}

#[test]
fn type_registry_comes_from_resolved_inputs_not_macro_local_types() {
    let macros = vec![make_define_props(Vec::new())];
    let registry = vec![ResolvedTypeAnalysis {
        name: "ImportedProps".to_string(),
        type_source: SourcePosition::Present(closed_leaf(PrimitiveName::String)),
        type_expansion: None,
    }];

    let mut input = empty_input(&macros);
    input.resolved_type_registry = &registry;

    let result = extract_component_meta(input);

    assert_eq!(
        result.type_registry.len(),
        1,
        "resolved type registry should be projected"
    );
    assert_eq!(result.type_registry[0].name, "ImportedProps");
}

// ---------------------------------------------------------------------------
// Options API fallback
// ---------------------------------------------------------------------------

#[test]
fn options_api_constructor_annotations_are_not_unannotated() {
    let owner = verter_type_expr::TopLevelOwnerId::module(0);
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        bindings: vec![test_expanded_field_owned(
            owner,
            "Thing",
            SourcePosition::Present(closed_ref("Thing")),
        )],
        ..Default::default()
    };
    for constructor in ["Date", "Thing"] {
        let opts = AnalyzedOptionsApi {
            props: vec![verter_session_query::analysis::types::AnalyzedOptionsProp {
                name: "when".to_string(),
                type_constructor: Some(constructor.to_string()),
                is_required: false,
                has_default: false,
                default_value: None,
                type_annotation: None,
                payload: None,
                type_expr_scope: None,
                description: None,
                tags: Vec::new(),
                span: verter_span::Span::default(),
                constructor_bindings: vec![if constructor == "Date" {
                    global_entry(constructor)
                } else {
                    local_entry(constructor, owner, constructor)
                }],
            }],
            ..Default::default()
        };
        let mut input = empty_input(&[]);
        input.options_api = Some(&opts);
        input.evaluated_types = Some(&evaluated);
        let result = extract_component_meta(input);
        // A constructor is an annotation: a non-primitive global publishes
        // the same member value as the `defineProps` route, and a local
        // class publishes its resolved reference.
        let expected = if constructor == "Date" {
            SourcePosition::runtime_member_value_unknown()
        } else {
            SourcePosition::Present(closed_ref("Thing"))
        };
        assert_eq!(
            result.props[0].publication.source_position(),
            expected,
            "{constructor} is an annotation"
        );
    }
}

#[test]
fn options_api_array_prop_is_unannotated() {
    let opts = AnalyzedOptionsApi {
        props: vec![verter_session_query::analysis::types::AnalyzedOptionsProp {
            name: "x".to_string(),
            type_constructor: None,
            is_required: false,
            has_default: false,
            default_value: None,
            type_annotation: None,
            payload: None,
            type_expr_scope: None,
            description: None,
            tags: Vec::new(),
            span: verter_span::Span::default(),
            constructor_bindings: Vec::new(),
        }],
        ..Default::default()
    };
    let mut input = empty_input(&[]);
    input.options_api = Some(&opts);
    let result = extract_component_meta(input);
    assert_eq!(result.props[0].name, "x");
    assert_eq!(
        result.props[0].publication.source_position(),
        SourcePosition::unannotated()
    );
}

#[test]
fn options_api_props_used_when_no_composition_props() {
    let opts = AnalyzedOptionsApi {
        props: vec![verter_session_query::analysis::types::AnalyzedOptionsProp {
            name: "color".to_string(),
            type_constructor: Some("String".to_string()),
            is_required: false,
            has_default: true,
            default_value: None,
            type_annotation: None,
            payload: None,
            type_expr_scope: None,
            description: None,
            tags: Vec::new(),
            span: verter_span::Span::default(),
            constructor_bindings: vec![verter_type_expr::ConstructorBindingEntry {
                identity: verter_type_expr::RuntimeConstructorIdentity::String,
                resolution: verter_type_expr::ConstructorBindingOutcome::Global,
            }],
        }],
        ..Default::default()
    };
    let input = ComponentMetaInput {
        macros: &[],
        resolved_macros: &[],
        resolved_binding_reactivity: &[],
        resolved_type_registry: &[],
        bindings: &[],
        imports: &[],
        template: None,
        options_api: Some(&opts),
        analysis_flags: verter_session_query::analysis::types::AnalysisFlags::HAS_OPTIONS_API,
        styles: &[],
        vue_api_calls: &[],
        store_usages: &[],
        evaluated_types: None,
        file_path: "/App.vue",
    };

    let result = extract_component_meta(input);

    assert_eq!(result.props.len(), 1);
    assert_eq!(result.props[0].name, "color");
    assert!(result.props[0].has_default);
    assert!(result.options_api, "options_api flag should be true");
    assert_eq!(
        result.props[0].publication.source_position(),
        SourcePosition::Present(closed_leaf(PrimitiveName::String)),
        "String runtime type should map to Primitive(String)"
    );
}

#[test]
fn options_api_prop_without_locator_does_not_fabricate_authored_evidence() {
    let opts = AnalyzedOptionsApi {
        props: vec![verter_session_query::analysis::types::AnalyzedOptionsProp {
            name: "canvas".to_string(),
            type_constructor: Some("Object".to_string()),
            is_required: true,
            has_default: false,
            default_value: None,
            type_annotation: Some("HTMLCanvasElement".to_string()),
            // An Options-API `PropType<T>` annotation carries display text
            // only at this layer (no macro-anchored payload position exists);
            // the typed channel is host-raised.
            payload: None,
            type_expr_scope: None,
            description: None,
            tags: Vec::new(),
            span: verter_span::Span::default(),
            constructor_bindings: vec![verter_type_expr::ConstructorBindingEntry {
                identity: verter_type_expr::RuntimeConstructorIdentity::Object,
                resolution: verter_type_expr::ConstructorBindingOutcome::Global,
            }],
        }],
        ..Default::default()
    };
    let input = ComponentMetaInput {
        macros: &[],
        resolved_macros: &[],
        resolved_binding_reactivity: &[],
        resolved_type_registry: &[],
        bindings: &[],
        imports: &[],
        template: None,
        options_api: Some(&opts),
        analysis_flags: verter_session_query::analysis::types::AnalysisFlags::HAS_OPTIONS_API,
        styles: &[],
        vue_api_calls: &[],
        store_usages: &[],
        evaluated_types: None,
        file_path: "/App.vue",
    };

    let result = extract_component_meta(input);

    assert_eq!(result.props.len(), 1);
    // An Options-API `PropType<T>` annotation has no macro-anchored payload
    // position at this layer, so its type is not re-derived from display
    // text: the `Object` constructor publishes the runtime-object
    // member-value `unknown`, and no authored evidence is minted.
    assert_eq!(
        result.props[0].publication.source_position(),
        SourcePosition::runtime_member_value_unknown(),
        "an `Object` constructor publishes the same member value as `defineProps`",
    );
    assert_eq!(
        result.props[0]
            .publication
            .evidence()
            .map(AuthoredTypeEvidence::text),
        None,
        "display text alone cannot mint authored evidence"
    );
}

/// A runtime `as PropType<T>` payload must survive a host-resolved closed-
/// unknown placeholder (the runtime-object DTO surface publishes unknown
/// for member presence). The declared payload is T, not `unknown`.
#[test]
fn runtime_prop_type_payload_wins_over_host_unknown_placeholder() {
    let (payload, type_expr_scope) = lower_for_test(Some("Filter[]"));
    let macros = vec![AnalyzedMacro {
        is_type_based: false,
        prop_fields: vec![AnalyzedPropField {
            name: "filters".to_string(),
            is_optional: true,
            span: verter_span::Span::default(),
            type_annotation: Some("Filter[]".to_string()),
            payload,
            type_expr_scope,
            description: None,
            tags: Vec::new(),
            resolution_source: verter_session_query::analysis::types::TypeResolutionSource::Rust,
            resolution_error: None,
            declared_in_macro_type_arg: true,
            constructor_bindings: Vec::new(),
        }],
        ..make_define_props(vec![])
    }];
    let unknown_authority = ResolvedTypeAuthority::from_source_position(
        &SourcePosition::Present(closed_leaf(PrimitiveName::Unknown)),
        ResolutionExactness::ExactConcrete,
        ResolutionProvenance::SessionProjector,
        Arc::from([]),
    );
    let resolved = [ResolvedMacroInput {
        macro_index: 0,
        diagnostics: Vec::new(),
        props: vec![ResolvedPropInput {
            field: macros[0].prop_fields[0].clone(),
            authority: unknown_authority,
            authored_evidence: None,
            callable_role: verter_type_expr::PropCallableRole::default(),
        }],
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
    }];
    let mut input = empty_input(&macros);
    input.resolved_macros = &resolved;

    let result = extract_component_meta(input);
    assert_eq!(result.props.len(), 1);
    assert_eq!(
        result.props[0].publication.source_position(),
        SourcePosition::Present(authored_source(0)),
        "PropType<T> payload must win over the host unknown placeholder, got {:?}",
        result.props[0].publication.source_position()
    );
}

// ---------------------------------------------------------------------------
// Flags
// ---------------------------------------------------------------------------

#[test]
fn inherit_attrs_false_flag_is_set() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineOptions,
        has_inherit_attrs_false: true,
        component_name: None,
        ..make_define_props(vec![])
    }];

    let result = extract_component_meta(empty_input(&macros));

    assert!(result.flags.has_inherit_attrs_false);
}

#[test]
fn analysis_flags_drive_component_flags() {
    let mut input = empty_input(&[]);
    input.analysis_flags = verter_session_query::analysis::types::AnalysisFlags::ASYNC_SETUP
        | verter_session_query::analysis::types::AnalysisFlags::HAS_REACTIVE_STATE
        | verter_session_query::analysis::types::AnalysisFlags::HAS_COMPUTED
        | verter_session_query::analysis::types::AnalysisFlags::HAS_WATCHERS
        | verter_session_query::analysis::types::AnalysisFlags::HAS_LIFECYCLE_HOOKS
        | verter_session_query::analysis::types::AnalysisFlags::HAS_PROVIDE
        | verter_session_query::analysis::types::AnalysisFlags::HAS_INJECT;

    let result = extract_component_meta(input);

    assert!(result.flags.async_setup);
    assert!(result.flags.has_reactive_state);
    assert!(result.flags.has_computed);
    assert!(result.flags.has_watchers);
    assert!(result.flags.has_lifecycle_hooks);
    assert!(result.flags.has_provide);
    assert!(result.flags.has_inject);
}

#[test]
fn store_usage_flag_is_set_from_input() {
    let store_usage = verter_session_query::analysis::types::StoreUsage {
        binding_name: "userStore".to_string(),
        callee: "useUserStore".to_string(),
        import_source: "@/stores/user".to_string(),
        store_api: verter_session_query::analysis::types::StoreApiClassification::StoreComposable,
        span: verter_span::Span::default(),
        has_store_to_refs: false,
        destructured_props: Vec::new(),
        destructured_without_store_to_refs: false,
    };
    let mut input = empty_input(&[]);
    input.store_usages = std::slice::from_ref(&store_usage);

    let result = extract_component_meta(input);

    assert!(result.flags.has_store_usage);
}

// ---------------------------------------------------------------------------
// Source order preservation
// ---------------------------------------------------------------------------

#[test]
fn preserves_source_order_of_props() {
    let macros = vec![make_define_props(vec![
        make_prop("zebra", Some("string"), false),
        make_prop("alpha", Some("number"), false),
        make_prop("middle", Some("boolean"), false),
    ])];

    let result = extract_component_meta(empty_input(&macros));

    let names: Vec<&str> = result.props.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["zebra", "alpha", "middle"],
        "props must preserve source order, not be sorted"
    );
}

// ===========================================================================
// Root Reachability Tests
// ===========================================================================

use verter_session_query::analysis::template::{
    TemplateAnalysisSnapshot, TemplateAttribute, TemplateComponentUsage, TemplateDirective,
    TemplateElement,
};

fn make_flags(inherit_attrs_false: bool) -> ComponentMetaFlags {
    ComponentMetaFlags {
        has_inherit_attrs_false: inherit_attrs_false,
        ..Default::default()
    }
}

fn make_native_root_element(tag: &str) -> TemplateElement {
    TemplateElement {
        tag: tag.to_string(),
        is_component: false,
        parent_index: None,
        parent_tag: None,
        ..Default::default()
    }
}

fn make_component_root_element(tag: &str) -> TemplateElement {
    TemplateElement {
        tag: tag.to_string(),
        is_component: true,
        parent_index: None,
        parent_tag: None,
        ..Default::default()
    }
}

fn make_template_with_elements(elements: Vec<TemplateElement>) -> TemplateAnalysisSnapshot {
    TemplateAnalysisSnapshot {
        elements,
        ..Default::default()
    }
}

fn make_template_with_elements_and_components(
    elements: Vec<TemplateElement>,
    components: Vec<TemplateComponentUsage>,
) -> TemplateAnalysisSnapshot {
    TemplateAnalysisSnapshot {
        elements,
        components,
        ..Default::default()
    }
}

// ── inheritAttrs: false ──────────────────────────────────────────────────

#[test]
fn root_reachability_inherit_attrs_false() {
    let template = make_template_with_elements(vec![make_native_root_element("div")]);
    let flags = make_flags(true);
    let result = extract_root_reachability(Some(&template), &flags);

    assert!(
        matches!(
            result,
            RootReachability::NoFallthrough {
                reason: NoFallthroughReason::InheritAttrsFalse
            }
        ),
        "inheritAttrs: false must yield NoFallthrough, got: {:?}",
        result
    );
}

// ── No template ──────────────────────────────────────────────────────────

#[test]
fn root_reachability_no_template() {
    let flags = make_flags(false);
    let result = extract_root_reachability(None, &flags);

    assert!(
        matches!(
            result,
            RootReachability::NoFallthrough {
                reason: NoFallthroughReason::NoTemplate
            }
        ),
        "no template must yield NoFallthrough::NoTemplate, got: {:?}",
        result
    );
}

// ── Empty template ──────────────────────────────────────────────────────

#[test]
fn root_reachability_empty_template() {
    let template = make_template_with_elements(vec![]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    assert!(
        matches!(
            result,
            RootReachability::NoFallthrough {
                reason: NoFallthroughReason::EmptyTemplate
            }
        ),
        "empty template must yield NoFallthrough::EmptyTemplate, got: {:?}",
        result
    );
}

// ── Multi-root ──────────────────────────────────────────────────────────

#[test]
fn root_reachability_multi_root() {
    let template = make_template_with_elements(vec![
        make_native_root_element("div"),
        make_native_root_element("span"),
    ]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    assert!(
        matches!(
            result,
            RootReachability::NoFallthrough {
                reason: NoFallthroughReason::MultiRoot
            }
        ),
        "two independent root elements must yield MultiRoot, got: {:?}",
        result
    );
}

// ── Root v-for ──────────────────────────────────────────────────────────

#[test]
fn root_reachability_root_v_for() {
    use verter_session_query::analysis::template::VForDirective;
    let mut el = make_native_root_element("div");
    el.v_for = Some(VForDirective {
        variable: "item".to_string(),
        index: None,
        iterable: "items".to_string(),
        has_key: false,
        key_expression: None,
        key_uses_index: false,
        span: verter_span::Span::default(),
    });

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    assert!(
        matches!(
            result,
            RootReachability::NoFallthrough {
                reason: NoFallthroughReason::RootVFor
            }
        ),
        "root v-for must yield NoFallthrough::RootVFor, got: {:?}",
        result
    );
}

// ── Single native root ──────────────────────────────────────────────────

#[test]
fn root_reachability_single_native_root() {
    let template = make_template_with_elements(vec![make_native_root_element("div")]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            assert_eq!(branches.len(), 1, "single root must produce 1 branch");
            assert_eq!(branches[0].branch_index, 0);
            match &branches[0].target {
                RootTargetRef::NativeElement { tag, .. } => {
                    assert_eq!(tag, "div");
                }
                other => panic!("expected NativeElement, got: {:?}", other),
            }
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── Component root with usage link ──────────────────────────────────────

#[test]
fn root_reachability_component_usage_link_preserved() {
    let mut comp_el = make_component_root_element("MyComp");
    comp_el.component_usage_index = Some(0);

    let components = vec![TemplateComponentUsage {
        name: "MyComp".to_string(),
        import_source: Some("./MyComp.vue".to_string()),
        is_dynamic: false,
        props: vec![],
        has_spread: false,
        slots_used: vec![],
        static_classes: vec![],
        has_dynamic_class: false,
        dynamic_classes: vec![],
        v_models: vec![],
        bindings: vec![],
        events: vec![],
        span: verter_span::Span::default(),
    }];

    let template = make_template_with_elements_and_components(vec![comp_el], components);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            assert_eq!(branches.len(), 1);
            match &branches[0].target {
                RootTargetRef::ComponentUsage {
                    name,
                    import_source,
                    usage_index,
                    ..
                } => {
                    assert_eq!(&**name, "MyComp");
                    assert_eq!(import_source.as_deref(), Some("./MyComp.vue"));
                    assert_eq!(*usage_index, 0);
                }
                other => panic!("expected ComponentUsage, got: {:?}", other),
            }
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── Dynamic component without usage link stays unresolved ───────────────

#[test]
fn root_reachability_dynamic_component_missing_usage_link_is_unresolved_target() {
    let el = TemplateElement {
        tag: "component".to_string(),
        is_component: true,
        parent_index: None,
        parent_tag: None,
        ..Default::default()
    };

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            assert_eq!(branches.len(), 1);
            match &branches[0].target {
                RootTargetRef::UnresolvedTarget { reason, .. } => {
                    assert_eq!(*reason, UnresolvedRootTargetReason::MissingUsageLink);
                }
                other => panic!("expected UnresolvedTarget, got: {:?}", other),
            }
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

#[test]
fn root_reachability_dynamic_component_static_is_is_not_thrown_away() {
    let mut el = TemplateElement {
        tag: "component".to_string(),
        is_component: true,
        parent_index: None,
        parent_tag: None,
        component_usage_index: Some(0),
        ..Default::default()
    };
    el.directives = vec![TemplateDirective {
        name: "bind".to_string(),
        raw_name: ":is".to_string(),
        argument: Some("is".to_string()),
        modifiers: vec![],
        expression: Some("showNative ? 'div' : Child".to_string()),
        span: verter_span::Span::default(),
        name_end: 0,
        arg_span: None,
        expression_span: None,
        modifier_spans: vec![],
    }];

    let components = vec![TemplateComponentUsage {
        name: "component".to_string(),
        import_source: None,
        is_dynamic: true,
        props: vec![
            verter_session_query::analysis::template::TemplatePropUsage {
                name: "is".to_string(),
                is_bound: true,
                constness: verter_session_query::analysis::template::PropValueConstness::Dynamic,
                referenced_bindings: vec!["showNative".to_string(), "Child".to_string()],
                expression: Some("showNative ? 'div' : Child".to_string()),
                expression_locator: None,
                from_spread: false,
                span: verter_span::Span::default(),
                name_span: verter_span::Span::default(),
                is_shorthand: false,
            },
        ],
        has_spread: false,
        slots_used: vec![],
        static_classes: vec![],
        has_dynamic_class: false,
        dynamic_classes: vec![],
        v_models: vec![],
        bindings: vec![],
        events: vec![],
        span: verter_span::Span::default(),
    }];

    let template = make_template_with_elements_and_components(vec![el], components);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            assert_eq!(branches.len(), 1);
            assert!(
                !matches!(
                    &branches[0].target,
                    RootTargetRef::UnresolvedTarget {
                        reason: UnresolvedRootTargetReason::DynamicComponentIs,
                        ..
                    }
                ),
                "static :is candidates must survive into root reachability facts"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

#[test]
fn root_reachability_root_template_vif_single_child_uses_actual_child_target() {
    let wrapper = TemplateElement {
        tag: "template".to_string(),
        is_component: false,
        parent_index: None,
        parent_tag: None,
        has_v_if: true,
        v_if_condition: Some("show".to_string()),
        has_element_children: true,
        ..Default::default()
    };
    let child = TemplateElement {
        tag: "div".to_string(),
        is_component: false,
        parent_index: Some(0),
        parent_tag: Some("template".to_string()),
        ..Default::default()
    };

    let template = make_template_with_elements(vec![wrapper, child]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            assert_eq!(
                branches.len(),
                1,
                "wrapper branch should unwrap to one branch"
            );
            assert_eq!(branches[0].condition_text.as_deref(), Some("show"));
            match &branches[0].target {
                RootTargetRef::NativeElement { tag, element_index } => {
                    assert_eq!(
                        tag, "div",
                        "wrapper should normalize to actual child target"
                    );
                    assert_eq!(
                        *element_index, 1,
                        "branch should point at the actual child element index"
                    );
                }
                other => panic!("expected NativeElement div, got: {:?}", other),
            }
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

#[test]
fn root_reachability_root_template_vif_multi_child_disables_fallthrough() {
    let wrapper = TemplateElement {
        tag: "template".to_string(),
        is_component: false,
        parent_index: None,
        parent_tag: None,
        has_v_if: true,
        v_if_condition: Some("show".to_string()),
        has_element_children: true,
        ..Default::default()
    };
    let child_a = TemplateElement {
        tag: "div".to_string(),
        is_component: false,
        parent_index: Some(0),
        parent_tag: Some("template".to_string()),
        ..Default::default()
    };
    let child_b = TemplateElement {
        tag: "span".to_string(),
        is_component: false,
        parent_index: Some(0),
        parent_tag: Some("template".to_string()),
        ..Default::default()
    };

    let template = make_template_with_elements(vec![wrapper, child_a, child_b]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    assert!(
        matches!(
            result,
            RootReachability::NoFallthrough {
                reason: NoFallthroughReason::BranchNotSingleRoot
            }
        ),
        "root template wrapper with multiple actual child roots must disable fallthrough, got: {:?}",
        result
    );
}

// ── Built-in root is unresolved ────────────────────────────────────

#[test]
fn root_reachability_builtin_root_is_unresolved_target() {
    let el = TemplateElement {
        tag: "Teleport".to_string(),
        is_component: true,
        parent_index: None,
        parent_tag: None,
        ..Default::default()
    };

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            assert_eq!(branches.len(), 1);
            match &branches[0].target {
                RootTargetRef::UnresolvedTarget {
                    reason: UnresolvedRootTargetReason::UnsupportedBuiltin { tag },
                    ..
                } => {
                    assert_eq!(tag, "Teleport");
                }
                other => panic!(
                    "expected UnresolvedTarget::UnsupportedBuiltin, got: {:?}",
                    other
                ),
            }
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── Slot root is unresolved ────────────────────────────────────────

#[test]
fn root_reachability_slot_root_is_unresolved_target() {
    let el = TemplateElement {
        tag: "slot".to_string(),
        is_component: false,
        parent_index: None,
        parent_tag: None,
        ..Default::default()
    };

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            assert_eq!(branches.len(), 1);
            match &branches[0].target {
                RootTargetRef::UnresolvedTarget {
                    reason: UnresolvedRootTargetReason::SlotOutlet,
                    ..
                } => {}
                other => panic!("expected UnresolvedTarget::SlotOutlet, got: {:?}", other),
            }
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── Conditional root (v-if / v-else) ────────────────────────────────────

#[test]
fn root_reachability_conditional_native_branches() {
    let mut div = make_native_root_element("div");
    div.has_v_if = true;
    div.v_if_condition = Some("show".to_string());

    let mut span = make_native_root_element("span");
    span.has_v_else = true;

    let template = make_template_with_elements(vec![div, span]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            assert_eq!(
                branches.len(),
                2,
                "v-if/v-else chain must produce 2 branches"
            );
            // Branch 0: div with condition
            assert_eq!(branches[0].branch_index, 0);
            assert_eq!(branches[0].condition_text.as_deref(), Some("show"));
            assert!(matches!(
                &branches[0].target,
                RootTargetRef::NativeElement { tag, .. } if tag == "div"
            ));
            // Branch 1: span (v-else, no condition)
            assert_eq!(branches[1].branch_index, 1);
            assert!(branches[1].condition_text.is_none());
            assert!(matches!(
                &branches[1].target,
                RootTargetRef::NativeElement { tag, .. } if tag == "span"
            ));
        }
        other => panic!("expected Branches with 2 entries, got: {:?}", other),
    }
}

// ── Consumed attrs and listeners ────────────────────────────────────────

#[test]
fn root_reachability_consumed_attrs_and_listeners() {
    let mut el = make_native_root_element("div");
    el.attributes = vec![
        TemplateAttribute {
            name: "disabled".to_string(),
            value: None,
            is_dynamic: false,
            span: verter_span::Span::default(),
            name_end: 0,
            value_span: None,
        },
        TemplateAttribute {
            name: "id".to_string(),
            value: Some("app".to_string()),
            is_dynamic: true,
            span: verter_span::Span::default(),
            name_end: 0,
            value_span: None,
        },
    ];
    el.directives = vec![TemplateDirective {
        name: "on".to_string(),
        raw_name: "@click".to_string(),
        argument: Some("click".to_string()),
        modifiers: vec![],
        expression: Some("handler".to_string()),
        span: verter_span::Span::default(),
        name_end: 0,
        arg_span: None,
        expression_span: None,
        modifier_spans: vec![],
    }];

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            let consumed = &branches[0].consumed;
            assert!(
                consumed.attrs.contains(&"disabled".to_string()),
                "disabled should be in consumed attrs"
            );
            assert!(
                consumed.attrs.contains(&"id".to_string()),
                "id should be in consumed attrs"
            );
            assert!(
                consumed.listeners.contains(&"click".to_string()),
                "@click should produce consumed listener 'click'"
            );
            // Negative: class and style never consumed
            assert!(
                !consumed.attrs.contains(&"class".to_string()),
                "class must not be consumed"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── class and style never consumed ──────────────────────────────────────

#[test]
fn root_reachability_class_style_not_consumed() {
    let mut el = make_native_root_element("div");
    el.attributes = vec![
        TemplateAttribute {
            name: "class".to_string(),
            value: Some("foo".to_string()),
            is_dynamic: false,
            span: verter_span::Span::default(),
            name_end: 0,
            value_span: None,
        },
        TemplateAttribute {
            name: "style".to_string(),
            value: Some("color: red".to_string()),
            is_dynamic: false,
            span: verter_span::Span::default(),
            name_end: 0,
            value_span: None,
        },
    ];
    // Also add dynamic :class and :style via v-bind
    el.directives = vec![
        TemplateDirective {
            name: "bind".to_string(),
            raw_name: ":class".to_string(),
            argument: Some("class".to_string()),
            modifiers: vec![],
            expression: Some("{ active: true }".to_string()),
            span: verter_span::Span::default(),
            name_end: 0,
            arg_span: None,
            expression_span: None,
            modifier_spans: vec![],
        },
        TemplateDirective {
            name: "bind".to_string(),
            raw_name: ":style".to_string(),
            argument: Some("style".to_string()),
            modifiers: vec![],
            expression: Some("styles".to_string()),
            span: verter_span::Span::default(),
            name_end: 0,
            arg_span: None,
            expression_span: None,
            modifier_spans: vec![],
        },
    ];

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            let consumed = &branches[0].consumed;
            assert!(
                consumed.attrs.is_empty(),
                "class and style must never be consumed, got: {:?}",
                consumed.attrs
            );
            assert!(
                consumed.listeners.is_empty(),
                "no listeners should be consumed, got: {:?}",
                consumed.listeners
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── @click and :onClick normalize to same consumed listener ─────────────

#[test]
fn root_reachability_at_click_and_on_click_normalize_to_same_consumed_name() {
    let mut el = make_native_root_element("div");
    el.directives = vec![
        // @click
        TemplateDirective {
            name: "on".to_string(),
            raw_name: "@click".to_string(),
            argument: Some("click".to_string()),
            modifiers: vec![],
            expression: Some("handler1".to_string()),
            span: verter_span::Span::default(),
            name_end: 0,
            arg_span: None,
            expression_span: None,
            modifier_spans: vec![],
        },
        // :onClick
        TemplateDirective {
            name: "bind".to_string(),
            raw_name: ":onClick".to_string(),
            argument: Some("onClick".to_string()),
            modifiers: vec![],
            expression: Some("handler2".to_string()),
            span: verter_span::Span::default(),
            name_end: 0,
            arg_span: None,
            expression_span: None,
            modifier_spans: vec![],
        },
    ];

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            let consumed = &branches[0].consumed;
            // Both should normalize to "click" and be deduped
            assert_eq!(
                consumed.listeners,
                vec!["click"],
                "@click and :onClick must normalize to one 'click' consumed listener"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── v-bind spread marks dynamic listener name ───────────────────────────

#[test]
fn root_reachability_v_bind_spread_marks_dynamic_listener_name() {
    let mut el = make_native_root_element("div");
    el.directives = vec![
        // v-bind="attrs" (spread without argument)
        TemplateDirective {
            name: "bind".to_string(),
            raw_name: "v-bind".to_string(),
            argument: None,
            modifiers: vec![],
            expression: Some("attrs".to_string()),
            span: verter_span::Span::default(),
            name_end: 0,
            arg_span: None,
            expression_span: None,
            modifier_spans: vec![],
        },
    ];

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            assert!(
                branches[0].has_unknown_spread,
                "v-bind without argument must set has_unknown_spread"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── v-model consumes component model members ────────────────────────────

#[test]
fn root_reachability_v_model_consumes_component_model_members() {
    let mut el = make_component_root_element("MyComp");
    el.component_usage_index = Some(0);
    el.directives = vec![
        // v-model:title
        TemplateDirective {
            name: "model".to_string(),
            raw_name: "v-model:title".to_string(),
            argument: Some("title".to_string()),
            modifiers: vec![],
            expression: Some("myTitle".to_string()),
            span: verter_span::Span::default(),
            name_end: 0,
            arg_span: None,
            expression_span: None,
            modifier_spans: vec![],
        },
    ];

    let components = vec![TemplateComponentUsage {
        name: "MyComp".to_string(),
        import_source: Some("./MyComp.vue".to_string()),
        is_dynamic: false,
        props: vec![],
        has_spread: false,
        slots_used: vec![],
        static_classes: vec![],
        has_dynamic_class: false,
        dynamic_classes: vec![],
        v_models: vec![],
        bindings: vec![],
        events: vec![],
        span: verter_span::Span::default(),
    }];

    let template = make_template_with_elements_and_components(vec![el], components);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            let consumed = &branches[0].consumed;
            assert!(
                consumed.attrs.contains(&"title".to_string()),
                "v-model:title must consume 'title' attr"
            );
            assert!(
                consumed.listeners.contains(&"update:title".to_string()),
                "v-model:title must consume 'update:title' listener"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── v-model consumes native model members ───────────────────────────────

#[test]
fn root_reachability_v_model_consumes_native_model_members() {
    let mut el = make_native_root_element("input");
    el.directives = vec![TemplateDirective {
        name: "model".to_string(),
        raw_name: "v-model".to_string(),
        argument: None,
        modifiers: vec![],
        expression: Some("text".to_string()),
        span: verter_span::Span::default(),
        name_end: 0,
        arg_span: None,
        expression_span: None,
        modifier_spans: vec![],
    }];

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            let consumed = &branches[0].consumed;
            assert!(
                consumed.attrs.contains(&"value".to_string()),
                "native v-model must consume 'value' attr"
            );
            assert!(
                consumed.listeners.contains(&"input".to_string()),
                "native v-model must consume 'input' listener"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── v-else alone doesn't count as independent root ──────────────────────

#[test]
fn root_reachability_v_else_is_branch_not_independent_root() {
    let mut div = make_native_root_element("div");
    div.has_v_if = true;
    div.v_if_condition = Some("show".to_string());

    let mut span = make_native_root_element("span");
    span.has_v_else = true;

    let template = make_template_with_elements(vec![div, span]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    // Should be Branches (conditional single root), NOT MultiRoot
    assert!(
        matches!(result, RootReachability::Branches { .. }),
        "v-if/v-else chain must be Branches (not MultiRoot), got: {:?}",
        result
    );
}

// ── condition_text is debug-only ────────────────────────────────────────

#[test]
fn root_reachability_condition_text_is_debug_only() {
    let mut div = make_native_root_element("div");
    div.has_v_if = true;
    div.v_if_condition = Some("  show  ".to_string());

    let template = make_template_with_elements(vec![div]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            // condition_text is preserved as-is (including whitespace)
            assert_eq!(branches[0].condition_text.as_deref(), Some("  show  "));
            // branch_index is the stable identity, not condition_text
            assert_eq!(branches[0].branch_index, 0);
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── Computed/dynamic attribute names ────────────────────────────────────

#[test]
fn root_reachability_computed_attr_name_marks_dynamic() {
    let mut el = make_native_root_element("div");
    el.attributes = vec![
        // :[key]="value" — computed attr name
        TemplateAttribute {
            name: "[key]".to_string(),
            value: Some("value".to_string()),
            is_dynamic: true,
            span: verter_span::Span::default(),
            name_end: 0,
            value_span: None,
        },
        // :disabled="true" — static name, dynamic value
        TemplateAttribute {
            name: "disabled".to_string(),
            value: Some("true".to_string()),
            is_dynamic: true,
            span: verter_span::Span::default(),
            name_end: 0,
            value_span: None,
        },
    ];

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            let consumed = &branches[0].consumed;
            // Positive: has_dynamic_attr_name must be set for :[key]
            assert!(
                consumed.has_dynamic_attr_name,
                "computed attr name :[key] must set has_dynamic_attr_name"
            );
            // Positive: :disabled has a known name — should be in consumed attrs
            assert!(
                consumed.attrs.contains(&"disabled".to_string()),
                ":disabled should be consumed with known name 'disabled'"
            );
            // Negative: [key] should NOT appear in consumed.attrs (it's dynamic)
            assert!(
                !consumed.attrs.contains(&"[key]".to_string()),
                "computed attr [key] must NOT appear in consumed.attrs"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

#[test]
fn root_reachability_dynamic_event_name_marks_dynamic_listener() {
    let mut el = make_native_root_element("div");
    el.directives = vec![
        // @[eventName]="handler" — computed listener name
        TemplateDirective {
            name: "on".to_string(),
            raw_name: "@[eventName]".to_string(),
            argument: Some("[eventName]".to_string()),
            modifiers: vec![],
            expression: Some("handler".to_string()),
            span: verter_span::Span::default(),
            name_end: 0,
            arg_span: None,
            expression_span: None,
            modifier_spans: vec![],
        },
    ];

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            let consumed = &branches[0].consumed;
            assert!(
                consumed.has_dynamic_listener_name,
                "@[eventName] must set has_dynamic_listener_name"
            );
            // Negative: the computed name should NOT appear as a concrete consumed listener
            assert!(
                consumed.listeners.is_empty(),
                "computed listener name should not be in concrete listeners list"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ── Native v-model element-type-aware consumption ───────────────────────

#[test]
fn root_reachability_v_model_checkbox_consumes_checked_and_change() {
    let mut el = make_native_root_element("input");
    el.attributes = vec![TemplateAttribute {
        name: "type".to_string(),
        value: Some("checkbox".to_string()),
        is_dynamic: false,
        span: verter_span::Span::default(),
        name_end: 0,
        value_span: None,
    }];
    el.directives = vec![TemplateDirective {
        name: "model".to_string(),
        raw_name: "v-model".to_string(),
        argument: None,
        modifiers: vec![],
        expression: Some("checked".to_string()),
        span: verter_span::Span::default(),
        name_end: 0,
        arg_span: None,
        expression_span: None,
        modifier_spans: vec![],
    }];

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            let consumed = &branches[0].consumed;
            assert!(
                consumed.attrs.contains(&"checked".to_string()),
                "checkbox v-model must consume 'checked', got: {:?}",
                consumed.attrs
            );
            assert!(
                consumed.listeners.contains(&"change".to_string()),
                "checkbox v-model must consume 'change' listener, got: {:?}",
                consumed.listeners
            );
            // Negative: must NOT consume 'value' or 'input' for checkbox
            assert!(
                !consumed.attrs.contains(&"value".to_string()),
                "checkbox v-model must NOT consume 'value'"
            );
            assert!(
                !consumed.listeners.contains(&"input".to_string()),
                "checkbox v-model must NOT consume 'input' listener"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

#[test]
fn root_reachability_v_model_select_consumes_value_and_change() {
    let mut el = make_native_root_element("select");
    el.directives = vec![TemplateDirective {
        name: "model".to_string(),
        raw_name: "v-model".to_string(),
        argument: None,
        modifiers: vec![],
        expression: Some("selected".to_string()),
        span: verter_span::Span::default(),
        name_end: 0,
        arg_span: None,
        expression_span: None,
        modifier_spans: vec![],
    }];

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            let consumed = &branches[0].consumed;
            assert!(
                consumed.attrs.contains(&"value".to_string()),
                "select v-model must consume 'value'"
            );
            assert!(
                consumed.listeners.contains(&"change".to_string()),
                "select v-model must consume 'change' listener"
            );
            // Negative: must NOT consume 'input' for select
            assert!(
                !consumed.listeners.contains(&"input".to_string()),
                "select v-model must NOT consume 'input' listener"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

#[test]
fn root_reachability_v_model_radio_consumes_checked_and_change() {
    let mut el = make_native_root_element("input");
    el.attributes = vec![TemplateAttribute {
        name: "type".to_string(),
        value: Some("radio".to_string()),
        is_dynamic: false,
        span: verter_span::Span::default(),
        name_end: 0,
        value_span: None,
    }];
    el.directives = vec![TemplateDirective {
        name: "model".to_string(),
        raw_name: "v-model".to_string(),
        argument: None,
        modifiers: vec![],
        expression: Some("option".to_string()),
        span: verter_span::Span::default(),
        name_end: 0,
        arg_span: None,
        expression_span: None,
        modifier_spans: vec![],
    }];

    let template = make_template_with_elements(vec![el]);
    let flags = make_flags(false);
    let result = extract_root_reachability(Some(&template), &flags);

    match result {
        RootReachability::Branches { ref branches } => {
            let consumed = &branches[0].consumed;
            assert!(
                consumed.attrs.contains(&"checked".to_string()),
                "radio v-model must consume 'checked'"
            );
            assert!(
                consumed.listeners.contains(&"change".to_string()),
                "radio v-model must consume 'change' listener"
            );
            // Negative: must NOT consume 'value' or 'input' for radio
            assert!(
                !consumed.attrs.contains(&"value".to_string()),
                "radio v-model must NOT consume 'value'"
            );
        }
        other => panic!("expected Branches, got: {:?}", other),
    }
}

// ---------------------------------------------------------------------------
// Diagnostic dedup: macro_expansion_diagnostics vs per-field diagnostics
// ---------------------------------------------------------------------------

#[test]
fn macro_wide_diagnostics_split_from_per_field_diagnostics() {
    // Setup: defineProps<{ foo: string; bar: number }> with 3 diagnostics:
    //  - one global (property_name=None, BudgetExceeded)
    //  - one for "foo" (UnresolvedReference)
    //  - one for "bar" (UnsupportedOperator)
    let macros = vec![make_define_props(vec![
        make_prop("foo", Some("string"), false),
        make_prop("bar", Some("number"), false),
    ])];

    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: vec![
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
                name: "foo".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                ),
                authored_evidence: test_authored_evidence(None, None),
                optional: false,
                exactness: verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                execution_status: verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
            verter_session_query::analysis::type_expand::ExpandedField {
                owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
                name: "bar".to_string(),
                authority: test_authority(
                    SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
                    verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                ),
                authored_evidence: test_authored_evidence(None, None),
                optional: false,
                exactness: verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                execution_status: verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: Vec::new(),
                declared_in_macro_type_arg: false,
            },
        ],
        define_props: vec![verter_session_query::analysis::type_expand::ExpandedMacroProps {
            macro_index: 0,
            result: verter_session_query::analysis::type_expand::ExpansionResult::incomplete(
                verter_session_query::analysis::type_expand::ExpandedObjectShape {
                    domain_guarantee: None,
                    properties: vec![
                        verter_session_query::analysis::type_expand::ExpandedProperty {
                            name: "foo".to_string(),
                            ty: SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                            optional: false,
                            readonly: false,
                            visibility: verter_type_expr::MemberVisibility::Public,
                            declared_in_macro_type_arg: false,
                        },
                        verter_session_query::analysis::type_expand::ExpandedProperty {
                            name: "bar".to_string(),
                            ty: SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
                            optional: false,
                            readonly: false,
                            visibility: verter_type_expr::MemberVisibility::Public,
                            declared_in_macro_type_arg: false,
                        },
                    ],
                    index_signatures: Vec::new(),
                    call_signatures: Vec::new(),
                },
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                vec![
                    // Global diagnostic (no property_name)
                    verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                        reason: verter_session_query::analysis::type_expand::ExpansionStopReason::BudgetExceeded,
                        context: "global budget exceeded".to_string(),
                        property_name: None,
                    },
                    // Per-field diagnostic for "foo"
                    verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                        reason:
                            verter_session_query::analysis::type_expand::ExpansionStopReason::UnresolvedReference,
                        context: "unresolved Foo".to_string(),
                        property_name: Some("foo".to_string()),
                    },
                    // Per-field diagnostic for "bar"
                    verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                        reason:
                            verter_session_query::analysis::type_expand::ExpansionStopReason::UnsupportedOperator,
                        context: "unsupported op in bar".to_string(),
                        property_name: Some("bar".to_string()),
                    },
                ],
            ),
        }],
        define_emits: Vec::new(),
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let resolved = [ResolvedMacroInput {
        props: macros[0].prop_fields.iter().cloned().map(|field| {
            let mut row = resolved_prop_input(field);
            let metadata = verter_session_query::analysis::type_expand::ExpansionMetadata {
                exactness: verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
                execution_status: verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                diagnostics: evaluated.define_props[0].result.diagnostics.iter().filter(|diagnostic| {
                    diagnostic.property_name.as_deref() == Some(row.field.name.as_str())
                }).cloned().collect(),
            };
            row.authority = ResolvedTypeAuthority::from_source_position(
                &row.authority.source_position(),
                metadata.exactness.into(),
                ResolutionProvenance::FrameworkSurface,
                diagnostics_from_expansion(Some(&metadata)),
            );
            row
        }).collect(),
        ..Default::default()
    }];

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);
    input.resolved_macros = &resolved;

    let result = extract_component_meta(input);

    // --- macro_expansion_diagnostics ---
    assert_eq!(
        result.macro_expansion_diagnostics.len(),
        1,
        "should have exactly one macro-level diagnostic entry (for defineProps at index 0)"
    );
    let macro_diag = &result.macro_expansion_diagnostics[0];
    assert_eq!(macro_diag.macro_kind, MacroExpansionKind::DefineProps);
    assert_eq!(macro_diag.macro_index, 0);
    assert_eq!(
        macro_diag.diagnostics.len(),
        1,
        "macro-level entry should contain only the global diagnostic (property_name=None)"
    );
    assert_eq!(
        macro_diag.diagnostics[0].reason,
        verter_session_query::analysis::type_expand::ExpansionStopReason::BudgetExceeded
    );
    assert!(
        macro_diag.diagnostics[0].property_name.is_none(),
        "macro-level diagnostic must have property_name=None"
    );

    // --- per-field diagnostics for "foo" ---
    let foo_prop = result
        .props
        .iter()
        .find(|p| p.name == "foo")
        .expect("foo prop should exist");
    let foo_expansion = foo_prop
        .type_expansion
        .as_ref()
        .expect("foo should have expansion metadata");
    assert_eq!(
        foo_expansion.diagnostics.len(),
        1,
        "foo should have exactly 1 per-field diagnostic"
    );
    assert_eq!(
        foo_expansion.diagnostics[0].reason,
        verter_session_query::analysis::type_expand::ExpansionStopReason::UnresolvedReference
    );
    assert_eq!(
        foo_expansion.diagnostics[0].property_name.as_deref(),
        Some("foo")
    );
    // Negative: foo must NOT contain the global BudgetExceeded diagnostic
    assert!(
        !foo_expansion.diagnostics.iter().any(|d| d.reason
            == verter_session_query::analysis::type_expand::ExpansionStopReason::BudgetExceeded),
        "per-field diagnostics for foo must NOT contain the global BudgetExceeded diagnostic"
    );

    // --- per-field diagnostics for "bar" ---
    let bar_prop = result
        .props
        .iter()
        .find(|p| p.name == "bar")
        .expect("bar prop should exist");
    let bar_expansion = bar_prop
        .type_expansion
        .as_ref()
        .expect("bar should have expansion metadata");
    assert_eq!(
        bar_expansion.diagnostics.len(),
        1,
        "bar should have exactly 1 per-field diagnostic"
    );
    assert_eq!(
        bar_expansion.diagnostics[0].reason,
        verter_session_query::analysis::type_expand::ExpansionStopReason::UnsupportedOperator
    );
    // Negative: bar must NOT contain the global diagnostic
    assert!(
        !bar_expansion
            .diagnostics
            .iter()
            .any(|d| d.property_name.is_none()),
        "per-field diagnostics for bar must NOT contain any global (property_name=None) diagnostics"
    );
}

#[test]
fn define_emits_evaluator_call_signatures_do_not_create_event_occurrences() {
    // Setup: defineEmits with call-signature style (e.g. (e: 'change', value: string) => void)
    // with 2 diagnostics: one global (property_name=None), one for property "change"
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineEmits,
        ..make_define_props(vec![])
    }];

    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        props: Vec::new(),
        define_props: Vec::new(),
        define_emits: vec![verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
            macro_index: 0,
            result: verter_session_query::analysis::type_expand::ExpansionResult::incomplete(
                verter_session_query::analysis::type_expand::ExpandedObjectShape {
                    domain_guarantee: None,
                    properties: Vec::new(),
                    index_signatures: Vec::new(),
                    call_signatures: vec![verter_session_query::analysis::type_expand::ExpandedCallSignature {
                        parameters: vec![
                            // First param is the event name literal
                            verter_session_query::analysis::type_expand::ExpandedParameter {
                                name: "e".to_string(),
                                ty: closed_string("change"),
                                optional: false,
                                rest: false,
                            },
                            // Second param is the payload
                            verter_session_query::analysis::type_expand::ExpandedParameter {
                                name: "value".to_string(),
                                ty: closed_leaf(PrimitiveName::String),
                                optional: false,
                                rest: false,
                            },
                        ],
                        return_type: closed_leaf(PrimitiveName::Void),
                        type_parameters: [].into(),
                    }],
                },
                verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
                vec![
                    // Global diagnostic
                    verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                        reason: verter_session_query::analysis::type_expand::ExpansionStopReason::BudgetExceeded,
                        context: "emits budget exceeded".to_string(),
                        property_name: None,
                    },
                    // Per-property diagnostic for "change"
                    verter_session_query::analysis::type_expand::ExpansionDiagnostic {
                        reason:
                            verter_session_query::analysis::type_expand::ExpansionStopReason::UnresolvedReference,
                        context: "unresolved in change handler".to_string(),
                        property_name: Some("change".to_string()),
                    },
                ],
            ),
        }],
        emits: Vec::new(),
        define_slots: Vec::new(),
        slot_bindings: Vec::new(),
        bindings: Vec::new(),
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);

    // --- macro_expansion_diagnostics should capture the global diagnostic ---
    assert_eq!(
        result.macro_expansion_diagnostics.len(),
        1,
        "should have one macro-level diagnostic entry for defineEmits"
    );
    let macro_diag = &result.macro_expansion_diagnostics[0];
    assert_eq!(macro_diag.macro_kind, MacroExpansionKind::DefineEmits);
    assert_eq!(macro_diag.macro_index, 0);
    assert_eq!(
        macro_diag.diagnostics.len(),
        1,
        "macro-level entry should contain only the global diagnostic"
    );
    assert_eq!(
        macro_diag.diagnostics[0].reason,
        verter_session_query::analysis::type_expand::ExpansionStopReason::BudgetExceeded
    );

    assert!(
        result.events.is_empty(),
        "evaluator call signatures are diagnostics only and cannot create typed event membership"
    );
}

// ---------------------------------------------------------------------------
// @defaultValue tag synthesis from withDefaults default_value
// ---------------------------------------------------------------------------

#[test]
fn synthesizes_default_value_tag_from_with_defaults() {
    let define_props = make_define_props(vec![make_prop("label", Some("string"), true)]);
    let with_defaults = AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::WithDefaults,
        default_keys: vec!["label".to_string()],
        default_values: vec![
            verter_session_query::analysis::types::AnalyzedDefaultValue {
                key: "label".to_string(),
                value: "\"hello\"".to_string(),
                span: verter_span::Span::default(),
            },
        ],
        ..make_define_props(vec![])
    };
    let macros = vec![define_props, with_defaults];

    let result = extract_component_meta(empty_input(&macros));

    let label = result.props.iter().find(|p| p.name == "label").unwrap();
    assert_eq!(label.default_value.as_deref(), Some("\"hello\""));
    let default_tag = label.tags.iter().find(|t| t.name == "defaultValue");
    assert!(
        default_tag.is_some(),
        "should synthesize @defaultValue tag from withDefaults"
    );
    assert_eq!(default_tag.unwrap().text.as_deref(), Some("\"hello\""));
}

#[test]
fn does_not_duplicate_existing_default_value_tag() {
    // Source JSDoc already supplied an @defaultValue tag; withDefaults provides
    // a different runtime default. Source JSDoc must win — synthesis must not
    // duplicate or overwrite.
    let mut field = make_prop("as", Some("string"), true);
    field.tags = vec![JsdocTag {
        name: "defaultValue".to_string(),
        text: Some("'button'".to_string()),
    }];
    let define_props = make_define_props(vec![field]);
    let with_defaults = AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::WithDefaults,
        default_keys: vec!["as".to_string()],
        default_values: vec![
            verter_session_query::analysis::types::AnalyzedDefaultValue {
                key: "as".to_string(),
                value: "\"div\"".to_string(),
                span: verter_span::Span::default(),
            },
        ],
        ..make_define_props(vec![])
    };
    let macros = vec![define_props, with_defaults];

    let result = extract_component_meta(empty_input(&macros));

    let prop = result.props.iter().find(|p| p.name == "as").unwrap();
    let default_tags: Vec<_> = prop
        .tags
        .iter()
        .filter(|t| t.name == "defaultValue")
        .collect();
    assert_eq!(
        default_tags.len(),
        1,
        "should not duplicate existing @defaultValue tag"
    );
    assert_eq!(
        default_tags[0].text.as_deref(),
        Some("'button'"),
        "source JSDoc default must be preserved"
    );
}

#[test]
fn no_default_value_means_no_synthesized_tag() {
    let macros = vec![make_define_props(vec![make_prop(
        "name",
        Some("string"),
        false,
    )])];

    let result = extract_component_meta(empty_input(&macros));

    let name = result.props.iter().find(|p| p.name == "name").unwrap();
    assert!(name.default_value.is_none());
    assert!(
        !name.tags.iter().any(|t| t.name == "defaultValue"),
        "no @defaultValue tag should be synthesized when default_value is None"
    );
}

#[test]
fn synthesizes_default_value_tag_for_runtime_define_props() {
    // Runtime defineProps({ msg: { default: 'hi' } }) stores defaults on the
    // DefineProps macro itself, not on a wrapping WithDefaults.
    let define_props = AnalyzedMacro {
        edit_anchors: Default::default(),
        default_keys: vec!["msg".to_string()],
        default_values: vec![
            verter_session_query::analysis::types::AnalyzedDefaultValue {
                key: "msg".to_string(),
                value: "'hi'".to_string(),
                span: verter_span::Span::default(),
            },
        ],
        ..make_define_props(vec![make_prop("msg", Some("string"), true)])
    };
    let macros = vec![define_props];

    let result = extract_component_meta(empty_input(&macros));

    let msg = result.props.iter().find(|p| p.name == "msg").unwrap();
    let tag = msg
        .tags
        .iter()
        .find(|t| t.name == "defaultValue")
        .expect("runtime defineProps default should produce a @defaultValue tag");
    assert_eq!(tag.text.as_deref(), Some("'hi'"));
}

// ---------------------------------------------------------------------------
// Evaluator-only props publish no fabricated JSDoc
// ---------------------------------------------------------------------------

// Doc text rides the span-borne member supply only (analyzer fields or the
// span-sliced macro DTO surface). An evaluator-only member has no source
// field, so it publishes NO description and NO tags — re-adding a name-based
// text recovery (the retired `canonical_source` scan) would fabricate docs
// here and fail this test's no-fabrication contract.
#[test]
fn evaluator_only_props_publish_no_fabricated_jsdoc() {
    let macros = vec![make_define_props(Vec::new())];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        define_props: vec![
            verter_session_query::analysis::type_expand::ExpandedMacroProps {
                macro_index: 0,
                result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                    verter_session_query::analysis::type_expand::ExpandedObjectShape {
                        domain_guarantee: None,
                        properties: vec![
                            verter_session_query::analysis::type_expand::ExpandedProperty {
                                name: "foo".to_string(),
                                ty: SourcePosition::Present(closed_leaf(PrimitiveName::String)),
                                optional: false,
                                readonly: false,
                                visibility: verter_type_expr::MemberVisibility::Public,
                                declared_in_macro_type_arg: false,
                            },
                        ],
                        index_signatures: Vec::new(),
                        call_signatures: Vec::new(),
                    },
                ),
            },
        ],
        ..verter_session_query::analysis::type_expand::ExpandedComponentTypes::default()
    };

    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);

    let result = extract_component_meta(input);

    let foo = result.props.iter().find(|p| p.name == "foo").unwrap();
    assert!(
        foo.description.is_none(),
        "no source field — no description"
    );
    assert!(foo.tags.is_empty(), "no source field — no tags");
}

#[test]
fn evaluator_display_perturbation_cannot_change_publication_inputs_or_result() {
    fn produce(evaluator_display: &str) -> (TypePublication, String, String) {
        let mut source = test_slot("default");
        source.bindings.push(
            verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
                name: "item".to_string(),
                type_annotation: Some("AuthoredAlias".to_string()),
                payload: Some(test_payload(7)),
                binding_expr_scope: Some(verter_type_expr::TypeExprScope::new("test:fixture")),
                span: verter_span::Span::default(),
            },
        );

        let mut evaluated_binding = test_slot_binding("default", "item", PrimitiveName::String);
        evaluated_binding.authored_evidence = test_authored_evidence(
            Some(evaluator_display.to_string()),
            Some(AuthoredBodyLocator::MacroPayload(test_payload(8))),
        );
        let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
            slot_bindings: vec![evaluated_binding],
            ..verter_session_query::analysis::type_expand::ExpandedComponentTypes::default()
        };
        let produced_evaluator_display = evaluated.slot_bindings[0]
            .authored_evidence
            .as_ref()
            .expect("evaluator row display")
            .text()
            .to_string();
        let expanded = SlotBindingIndex::new(Some(&evaluated)).bindings_for("default");
        let bindings = merge_slot_bindings_with_source(&source, expanded);
        let output = SlotAnalysis {
            name: source.name,
            is_scoped: true,
            bindings,
            is_required: source.is_required,
            return_type: source.return_type,
            return_publication: None,
            return_publication_scope: None,
            description: None,
            tags: Vec::new(),
            declared_in_macro_type_arg: true,
        };
        let publication = output.bindings.into_iter().next().unwrap().publication;
        let terminal_display = publication
            .evidence()
            .expect("source binding evidence must win the merge")
            .text()
            .to_string();
        (publication, produced_evaluator_display, terminal_display)
    }

    let (baseline, baseline_evaluator_display, baseline_terminal_display) = produce("string");
    let (decoy, decoy_evaluator_display, decoy_terminal_display) =
        produce("DecoyThatPreviouslyFlippedRawTypeSource");
    assert_ne!(baseline_evaluator_display, decoy_evaluator_display);
    assert_eq!(baseline_terminal_display, decoy_terminal_display);
    assert_eq!(baseline.authority(), decoy.authority());
    assert_eq!(baseline.evidence(), decoy.evidence());
    assert_eq!(baseline.result(), decoy.result());
}

#[test]
fn slot_merge_replaces_evidence_atomically_and_failed_authority_is_absorbing() {
    let old_locator = verter_type_expr::locators::AuthoredBodyLocator::DeclBody(
        verter_type_expr::locators::TypeBodySlot {
            anchor: test_payload(1).anchor,
            path: verter_type_expr::OwnedSlice::from([]),
        },
    );
    // SAFETY: the fixture supplies one atomic authored locator/text row.
    let mint = unsafe { verter_type_expr::AuthoredSourceMint::new_unchecked() };
    let old_evidence =
        AuthoredTypeEvidence::from_authored_body(&mint, &old_locator, Arc::from("OldType"));
    let authority = ResolvedTypeAuthority::present(
        closed_ref("ResolvedType"),
        ResolutionExactness::ExactSymbolic,
        ResolutionProvenance::SemanticEvaluator,
        Arc::from([]),
    );
    let expanded = SlotBindingAnalysis {
        name: "item".to_string(),
        publication: TypePublication::new(
            authority.clone(),
            Some(old_evidence),
            &PublicationPolicy::exact_only(),
        ),
        type_expansion: None,
    };
    let mut source = test_slot("default");
    let new_locator = test_payload(9);
    source.bindings.push(
        verter_session_query::analysis::types::AnalyzedSlotFieldBinding {
            name: "item".to_string(),
            type_annotation: Some("NewType".to_string()),
            payload: Some(new_locator.clone()),
            binding_expr_scope: Some(verter_type_expr::TypeExprScope::new("test:fixture")),
            span: verter_span::Span::default(),
        },
    );

    let merged = merge_slot_bindings_with_source(&source, vec![expanded]);
    let evidence = merged[0]
        .publication
        .evidence()
        .expect("source row supplies bundled evidence");
    assert_eq!(merged[0].publication.authority(), &authority);
    assert_eq!(evidence.text(), "NewType");
    assert_eq!(
        evidence.source().locator(),
        &verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(new_locator)
    );
    assert_eq!(
        evidence.provenance(),
        verter_type_expr::AuthoredProvenance::MacroPayload
    );

    let failed = SlotBindingAnalysis {
        name: "item".to_string(),
        publication: TypePublication::new(
            ResolvedTypeAuthority::failed(
                TypedResolutionFailure::SourceConstruction(
                    verter_type_expr::facts::SemanticSourceFailure::UnrepresentableRequiredMemberValue,
                ),
                ResolutionProvenance::SemanticEvaluator,
                Arc::from([]),
            ),
            None,
            &PublicationPolicy::exact_only(),
        ),
        type_expansion: None,
    };
    let failed_merged = merge_slot_bindings_with_source(&source, vec![failed]);
    assert!(failed_merged[0].publication.is_failed());
    assert!(matches!(
        failed_merged[0].publication.result(),
        verter_type_expr::PublicationResult::Failed { .. }
    ));
}

// ── constructor_binding_source_position ─────────────────────────────────

fn test_expanded_field(
    name: &str,
    position: SourcePosition,
) -> verter_session_query::analysis::type_expand::ExpandedField {
    test_expanded_field_owned(verter_type_expr::TopLevelOwnerId::module(0), name, position)
}

fn test_expanded_field_owned(
    owner: verter_type_expr::TopLevelOwnerId,
    name: &str,
    position: SourcePosition,
) -> verter_session_query::analysis::type_expand::ExpandedField {
    verter_session_query::analysis::type_expand::ExpandedField {
        owner,
        name: name.to_string(),
        authority: test_authority(
            position,
            verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
        ),
        authored_evidence: None,
        optional: false,
        exactness: verter_session_query::analysis::type_expand::ExpansionExactness::ExactConcrete,
        execution_status:
            verter_session_query::analysis::type_expand::ExpansionExecutionStatus::Completed,
        diagnostics: Vec::new(),
        declared_in_macro_type_arg: false,
    }
}

fn local_entry(
    spelling: &str,
    owner: verter_type_expr::TopLevelOwnerId,
    name: &str,
) -> verter_type_expr::ConstructorBindingEntry {
    verter_type_expr::ConstructorBindingEntry {
        identity: verter_type_expr::RuntimeConstructorIdentity::classify(spelling),
        resolution: verter_type_expr::ConstructorBindingOutcome::Local(
            verter_type_expr::DeclBindingKey::new(owner, name),
        ),
    }
}

fn global_entry(spelling: &str) -> verter_type_expr::ConstructorBindingEntry {
    verter_type_expr::ConstructorBindingEntry {
        identity: verter_type_expr::RuntimeConstructorIdentity::classify(spelling),
        resolution: verter_type_expr::ConstructorBindingOutcome::Global,
    }
}

/// The literal-`null` constructor-array element. NOT reachable through
/// [`global_entry`]: `classify` reads IDENTIFIER spellings, and `null` is a
/// literal, so `classify("null")` is deliberately `Other("null")` (no
/// primitive fold). The producer
/// (`macros::resolve_runtime_constructor_array`) mints
/// `RuntimeConstructorIdentity::NullLiteral` for the literal element
/// directly — this helper mirrors that producer exactly.
fn global_null_literal_entry() -> verter_type_expr::ConstructorBindingEntry {
    verter_type_expr::ConstructorBindingEntry {
        identity: verter_type_expr::RuntimeConstructorIdentity::NullLiteral,
        resolution: verter_type_expr::ConstructorBindingOutcome::Global,
    }
}

fn unrepresentable_failure() -> SourcePosition {
    SourcePosition::Failed(
        verter_type_expr::facts::SemanticSourceFailure::UnrepresentableRequiredMemberValue,
    )
}

#[test]
fn constructor_local_resolves_via_evaluated_bindings() {
    let owner = verter_type_expr::TopLevelOwnerId::module(0);
    let bindings = vec![local_entry("String", owner, "String")];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        bindings: vec![test_expanded_field(
            "String",
            SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
        )],
        ..Default::default()
    };
    let position = constructor_binding_source_position(&bindings, Some(&evaluated));
    assert_eq!(
        position,
        Some(SourcePosition::Present(closed_leaf(PrimitiveName::Number)))
    );
}

#[test]
fn constructor_array_mixing_local_with_anything_else_fails_closed() {
    // `[LocalString, Number]` — publishing only one element's type and
    // silently dropping the rest would be worse than an honest failure.
    let owner = verter_type_expr::TopLevelOwnerId::module(0);
    let bindings = vec![
        local_entry("String", owner, "String"),
        global_entry("Number"),
    ];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        bindings: vec![test_expanded_field(
            "String",
            SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
        )],
        ..Default::default()
    };
    let position = constructor_binding_source_position(&bindings, Some(&evaluated));
    assert_eq!(position, Some(unrepresentable_failure()));
}

#[test]
fn constructor_local_ambiguous_same_owner_name_collision_fails_closed() {
    // NOT a discriminator of the owner-aware `(name, owner)` filter itself
    // — both entries below already share the SAME owner, so a hypothetical
    // name-only matcher would see the identical two candidates and fail
    // closed identically. What this DOES discriminate is the SEPARATE
    // post-filter multiplicity check (`matching.next().is_some()` in
    // `constructor_binding_source_position`): deleting just that check
    // silently picks the FIRST matching entry (`Present(Number)`) instead
    // of failing closed — verified by temporarily deleting it and
    // confirming this test goes RED, then restoring it and confirming
    // GREEN again. Two `.bindings` entries sharing BOTH the constructor's
    // shadowing name AND its owner (never expected in practice — a single
    // owner cannot legally bind one name to two different declarations)
    // must still never let the lookup silently pick one.
    let module_owner = verter_type_expr::TopLevelOwnerId::module(0);
    let bindings = vec![local_entry("String", module_owner, "String")];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        bindings: vec![
            test_expanded_field_owned(
                module_owner,
                "String",
                SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
            ),
            test_expanded_field_owned(
                module_owner,
                "String",
                SourcePosition::Present(closed_leaf(PrimitiveName::Boolean)),
            ),
        ],
        ..Default::default()
    };
    let position = constructor_binding_source_position(&bindings, Some(&evaluated));
    assert_eq!(position, Some(unrepresentable_failure()));
}

#[test]
fn constructor_local_cross_owner_same_name_disambiguates_by_owner() {
    // `ExpandedComponentTypes.bindings` can admit a module-owned constructor
    // shadow alongside an unrelated instance-owned `defineExpose` binding of
    // the SAME name. `key.owner` — the SAME owner `RootBindingIndex` proved
    // this identifier resolves under — narrows the match to the correct
    // entry instead of failing closed on a same-name collision that is not
    // actually ambiguous once owner is consulted.
    let module_owner = verter_type_expr::TopLevelOwnerId::module(0);
    let instance_owner = verter_type_expr::TopLevelOwnerId::instance(0);
    let bindings = vec![local_entry("String", module_owner, "String")];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        bindings: vec![
            test_expanded_field_owned(
                module_owner,
                "String",
                SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
            ),
            test_expanded_field_owned(
                instance_owner,
                "String",
                SourcePosition::Present(closed_leaf(PrimitiveName::Boolean)),
            ),
        ],
        ..Default::default()
    };
    let position = constructor_binding_source_position(&bindings, Some(&evaluated));
    assert_eq!(
        position,
        Some(SourcePosition::Present(closed_leaf(PrimitiveName::Number)))
    );
}

#[test]
fn constructor_local_absent_evaluated_authority_fails_closed() {
    // A PROVEN `Local` binding whose evaluated authority came back `Absent`
    // must fail closed (`Failed`), never `None` — `None` from this function
    // means "no closed-fact position, fall back to the caller's own
    // display-text route", which for a proven-local spelling (e.g.
    // `"String"`) would treat it as if it might still be the global
    // constructor, exactly the false-global fold this gate exists to
    // prevent.
    let owner = verter_type_expr::TopLevelOwnerId::module(0);
    let bindings = vec![local_entry("String", owner, "String")];
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        bindings: vec![test_expanded_field_owned(
            owner,
            "String",
            SourcePosition::unannotated(),
        )],
        ..Default::default()
    };
    let position = constructor_binding_source_position(&bindings, Some(&evaluated));
    assert_eq!(position, Some(unrepresentable_failure()));
}

#[test]
fn constructor_indeterminate_fails_closed_never_global() {
    let bindings = vec![verter_type_expr::ConstructorBindingEntry {
        identity: verter_type_expr::RuntimeConstructorIdentity::String,
        resolution: verter_type_expr::ConstructorBindingOutcome::Indeterminate,
    }];
    let position = constructor_binding_source_position(&bindings, None);
    assert_eq!(position, Some(unrepresentable_failure()));
}

#[test]
fn constructor_empty_bindings_is_no_position() {
    assert_eq!(constructor_binding_source_position(&[], None), None);
}

#[test]
fn constructor_global_nonprimitive_keeps_display_only_route() {
    for bindings in [
        vec![global_entry("Array")],
        vec![global_entry("Date")],
        vec![global_entry("String"), global_entry("Date")],
    ] {
        assert_eq!(constructor_binding_source_position(&bindings, None), None);
    }
}

#[test]
fn constructor_array_null_element_folds_to_primitive_null_union() {
    // `[String, null]` publishes `string | null` — confirmed against
    // `@vue/runtime-core`'s own `assertType`/`getType`, see
    // `resolve_runtime_constructor_array`'s doc comment.
    let bindings = vec![global_entry("String"), global_null_literal_entry()];
    let position = constructor_binding_source_position(&bindings, None);
    assert_eq!(
        position,
        Some(SourcePosition::Present(
            verter_type_expr::facts::SemanticTypeSource::Closed(
                verter_type_expr::facts::ClosedTypeFact::LeafUnion(
                    vec![
                        verter_type_expr::facts::LeafTypeFact::Primitive(PrimitiveName::String),
                        verter_type_expr::facts::LeafTypeFact::Primitive(PrimitiveName::Null),
                    ]
                    .into(),
                )
            )
        ))
    );
}

fn typed_slot_binding(
    slot: Option<&str>,
    binding: &str,
    surface_kind: verter_type_expr::SyntheticCarrierSurfaceKind,
    flat_name: &str,
) -> verter_session_query::analysis::type_expand::ExpandedField {
    let key = verter_type_expr::SyntheticCarrierKey {
        scope_canonical_id: From::from("test:component"),
        surface_kind,
        slot_name: slot.map(verter_type_expr::OwnedStr::from),
        binding_name: From::from(binding),
        value_node: 0,
    };
    verter_session_query::analysis::type_expand::ExpandedField {
        name: flat_name.to_string(),
        authority: test_authority(
            SourcePosition::Present(SemanticTypeSource::SyntheticSlotBinding(From::from(key))),
            verter_session_query::analysis::type_expand::ExpansionExactness::ExactSymbolic,
        ),
        ..test_slot_binding("unused", "unused", PrimitiveName::String)
    }
}

fn slot_binding_names<'s>(slots: &'s [SlotAnalysis], slot: &str) -> Vec<&'s str> {
    slots
        .iter()
        .find(|candidate| candidate.name == slot)
        .unwrap_or_else(|| panic!("slot {slot} must publish"))
        .bindings
        .iter()
        .map(|binding| binding.name.as_str())
        .collect()
}

/// Every slot joins only its own evaluated rows: the inspected-row count is
/// one partition pass plus each slot's own bucket, so it grows linearly with
/// the slot count instead of slots × total binding rows.
#[test]
fn slot_binding_join_inspects_rows_proportional_to_slot_count() {
    const BINDINGS: [&str; 4] = ["item", "index", "open", "close"];
    let mut visits_per_size = Vec::new();
    for slot_count in [128usize, 256, 512, 1024] {
        let names: Vec<String> = (0..slot_count).map(|i| format!("slot{i}")).collect();
        let macros = vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            kind: AnalyzedMacroKind::DefineSlots,
            // Authored lane for the first half; the shape lane alone carries
            // the second half, so both join paths are exercised.
            slot_fields: names[..slot_count / 2]
                .iter()
                .map(|name| test_slot(name))
                .collect(),
            ..make_define_props(vec![])
        }];
        let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
            define_slots: vec![
                verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
                    macro_index: 0,
                    result: verter_session_query::analysis::type_expand::ExpansionResult::exact(
                        verter_session_query::analysis::type_expand::ExpandedObjectShape {
                            domain_guarantee: None,
                            properties: names
                                .iter()
                                .map(|name| test_expanded_slot(name, false))
                                .collect(),
                            index_signatures: Vec::new(),
                            call_signatures: Vec::new(),
                        },
                    ),
                },
            ],
            slot_bindings: names
                .iter()
                .flat_map(|name| {
                    BINDINGS
                        .iter()
                        .map(move |binding| test_slot_binding(name, binding, PrimitiveName::String))
                })
                .collect(),
            ..Default::default()
        };
        let mut input = empty_input(&macros);
        input.evaluated_types = Some(&evaluated);

        take_slot_binding_row_visits();
        let result = extract_component_meta(input);
        let visits = take_slot_binding_row_visits();

        assert_eq!(result.slots.len(), slot_count);
        for (slot, name) in result.slots.iter().zip(&names) {
            assert_eq!(
                &slot.name, name,
                "slot order follows authored then shape order"
            );
            let bindings: Vec<_> = slot.bindings.iter().map(|b| b.name.as_str()).collect();
            assert_eq!(bindings, BINDINGS, "slot={name}");
        }
        let rows = (slot_count * BINDINGS.len()) as u64;
        assert_eq!(
            visits,
            2 * rows,
            "one partition pass plus one bucket read per slot at {slot_count} slots"
        );
        visits_per_size.push(visits);
    }
    for pair in visits_per_size.windows(2) {
        assert_eq!(
            pair[1],
            2 * pair[0],
            "doubling slots doubles inspected rows"
        );
    }
}

/// Partitioning keeps exact slot identity: typed rows join only their own
/// slot even when their flat spellings collide, flat rows keep prefix
/// semantics, rows of another carrier kind use the flat key, and duplicate
/// rows/names keep first-wins order and unavailable status.
#[test]
fn slot_binding_partition_keeps_exact_identity_and_order() {
    use verter_type_expr::SyntheticCarrierSurfaceKind::{Binding, SlotBinding};
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![
            test_slot("a"),
            test_slot("a.b"),
            test_slot("x"),
            test_slot("x.y"),
            test_slot("dup"),
            // A duplicate authored name publishes once.
            test_slot("a"),
        ],
        ..make_define_props(vec![])
    }];
    let mut failed = test_slot_binding("dup", "broken", PrimitiveName::String);
    failed.authority = test_authority(
        SourcePosition::Failed(
            verter_type_expr::facts::SemanticSourceFailure::UnrepresentableRequiredMemberValue,
        ),
        verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete,
    );
    failed.exactness = verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete;
    let evaluated = verter_session_query::analysis::type_expand::ExpandedComponentTypes {
        slot_bindings: vec![
            // Same flat spelling `a.b.c`, distinct typed identities.
            typed_slot_binding(Some("a"), "b.c", SlotBinding, "a.b.c"),
            typed_slot_binding(Some("a.b"), "c", SlotBinding, "a.b.c"),
            // No slot name: joins no slot, and is never re-read through its
            // flat spelling.
            typed_slot_binding(None, "orphan", SlotBinding, "a.orphan"),
            // Another carrier kind falls back to the flat transport key.
            typed_slot_binding(Some("a"), "ignored", Binding, "x.kind"),
            // Flat rows are visible to every prefixing slot.
            test_slot_binding("x.y", "z", PrimitiveName::Number),
            test_slot_binding("dup", "first", PrimitiveName::Number),
            failed,
            // Duplicate binding identity: the first row wins.
            test_slot_binding("dup", "first", PrimitiveName::Boolean),
            // Empty binding names never join.
            test_slot_binding("dup", "", PrimitiveName::Boolean),
        ],
        ..Default::default()
    };
    let mut input = empty_input(&macros);
    input.evaluated_types = Some(&evaluated);
    let result = extract_component_meta(input);

    let slot_names: Vec<_> = result.slots.iter().map(|slot| slot.name.as_str()).collect();
    assert_eq!(slot_names, vec!["a", "a.b", "x", "x.y", "dup"]);
    assert_eq!(slot_binding_names(&result.slots, "a"), vec!["b.c"]);
    assert_eq!(slot_binding_names(&result.slots, "a.b"), vec!["c"]);
    assert_eq!(slot_binding_names(&result.slots, "x"), vec!["kind", "y.z"]);
    assert_eq!(slot_binding_names(&result.slots, "x.y"), vec!["z"]);
    assert_eq!(
        slot_binding_names(&result.slots, "dup"),
        vec!["first", "broken"]
    );

    let dup = result.slots.iter().find(|slot| slot.name == "dup").unwrap();
    assert_eq!(
        dup.bindings[0].publication.source_position(),
        SourcePosition::Present(closed_leaf(PrimitiveName::Number)),
        "first duplicate row is authoritative"
    );
    assert_eq!(
        dup.bindings[1].publication.source_position(),
        SourcePosition::Failed(
            verter_type_expr::facts::SemanticSourceFailure::UnrepresentableRequiredMemberValue,
        ),
        "an unavailable binding type keeps its failed status"
    );
    assert_eq!(
        dup.bindings[1]
            .type_expansion
            .as_ref()
            .expect("evaluated row keeps expansion metadata")
            .exactness,
        verter_session_query::analysis::type_expand::ExpansionExactness::Incomplete
    );
}

/// Template slots join the published set by exact name: names the macro
/// lanes already published and repeated template names publish once.
#[test]
fn template_slots_append_unpublished_names_once() {
    let macros = vec![AnalyzedMacro {
        edit_anchors: Default::default(),
        kind: AnalyzedMacroKind::DefineSlots,
        slot_fields: vec![test_slot("default")],
        ..make_define_props(vec![])
    }];
    let template = TemplateAnalysisSnapshot {
        defined_slots: ["default", "footer", "footer", "header"]
            .into_iter()
            .map(
                |name| verter_session_query::analysis::template::DefinedSlot {
                    name: name.to_string(),
                    has_bindings: name == "footer",
                    binding_names: Vec::new(),
                    binding_expressions: Vec::new(),
                    binding_value_spans: Vec::new(),
                    has_fallback_content: false,
                    span: verter_span::Span::default(),
                },
            )
            .collect(),
        ..Default::default()
    };
    let mut input = empty_input(&macros);
    input.template = Some(&template);
    let result = extract_component_meta(input);

    let slot_names: Vec<_> = result.slots.iter().map(|slot| slot.name.as_str()).collect();
    assert_eq!(slot_names, vec!["default", "footer", "header"]);
    assert!(
        !result.slots[0].is_scoped,
        "macro row keeps its own scoping"
    );
    assert!(result.slots[1].is_scoped);
}
