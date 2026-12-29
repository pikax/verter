#![deny(missing_docs)]
//! The framework-neutral macro-surface result vocabulary.
//!
//! [`MacroSurfaceDtos`] is the framework-neutral macro-payload result the
//! executor resolves and the adapter normalizes. It covers EVERY framework
//! surface the wire taxonomy defines (props / emits / slots / options / expose /
//! model) — including the prop/emit index signatures the Vue macro surface
//! carries and the options/expose/model object surfaces that today flow through
//! separate projection paths. A narrower prop/emit/slot-only vocabulary would
//! silently emit supported-empty OPTIONS/EXPOSE entries for components with real
//! `defineOptions<T>()` / `defineExpose<T>()` — a status-fidelity violation.
//!
//! [`ResolvedOutcome<T>`] carries the per-surface status basis DIRECTLY:
//! `Resolved` / `Partial` / `Unsupported` / `Missing` map onto the wire
//! `FrameworkSurfaceKindSupport` (SUPPORTED / PARTIAL / UNSUPPORTED) without
//! inferring status from a bare `Option` — a supported-but-empty surface is
//! `Resolved(empty)`, distinct from `Missing` (the selector has no such surface)
//! and from `Unsupported` (the adapter does not produce the kind).

use std::sync::Arc;

use verter_session_query::analysis::type_expand::ExpandedIndexSignature;
use verter_session_query::analysis::types::{
    AnalyzedDefaultValue, AnalyzedExposeField, AnalyzedPropField, AnalyzedSlotField,
};

use verter_session_query::declarations::metadata::ResolvedTypeDeclaration;

/// The resolved `defineProps` surface: named prop fields plus index signatures.
///
/// A props member is `properties + index signatures` per the props-surface
/// rule, so the resolved props surface carries both the named
/// [`ResolvedPropField`] rows (each pairing its [`AnalyzedPropField`] analysis
/// with the session-resolved member-value SOURCE) and the surface's
/// [`ExpandedIndexSignature`] rows (`defineProps<{ [k: string]: string }>()`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PropsSurface {
    /// Named prop rows, each paired with its session-resolved value source.
    pub fields: Vec<ResolvedPropField>,
    /// Index signatures on the props type-argument surface.
    pub index_signatures: Vec<ExpandedIndexSignature>,
    /// Prop DEFAULT values — a framework-neutral SIDECAR populated only by an
    /// adapter that captures runtime defaults (Svelte runes `$props()`
    /// destructuring defaults + `$bindable(<default>)` fallbacks). The Vue
    /// analyzer pipeline carries defaults through its own `withDefaults`
    /// merge path and leaves this empty. Source-text + span, keyed by prop
    /// name — NOT a `TypeExpr` (defaults are runtime expressions).
    pub prop_defaults: Vec<AnalyzedDefaultValue>,
    /// Prop ORIGIN entries — a framework-neutral SIDECAR carrying the
    /// resolver-known declaration provenance for each prop whose type resolved
    /// to a declaration. Populated only from routes the shared resolver already
    /// traversed; an inline/local prop carries a [`OriginHop::Local`], an
    /// unresolved prop carries NO entry (never source-text-guessed).
    pub prop_origins: Vec<PropOriginEntry>,
}

/// One prop's resolver-known declaration origin (a framework-neutral SIDECAR
/// entry on [`PropsSurface`]).
#[derive(Debug, Clone, PartialEq)]
pub struct PropOriginEntry {
    /// The prop name this origin describes.
    pub prop_name: String,
    /// The resolved origin.
    pub origin: PropOrigin,
}

/// The declaration origin of a prop type: the final resolved declaration plus
/// the ordered hop chain the shared resolver traversed to reach it.
///
/// Built ENTIRELY from resolver-known routes (`ResolvedTypeDeclaration` +
/// requested-vs-resolved name / canonical comparison) — never a new traversal,
/// never a source-text guess.
#[derive(Debug, Clone, PartialEq)]
pub struct PropOrigin {
    /// The final resolved declaration (canonical source, resolved name, span,
    /// kind), as produced by the shared resolver's `resolve_type_declaration`.
    pub declaration: ResolvedTypeDeclaration,
    /// The ordered hop chain from the requesting file to the declaration.
    pub chain: Vec<OriginHop>,
}

/// One hop in a prop's origin chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginHop {
    /// The declaration lives in the requesting file (no cross-file hop).
    Local,
    /// The declaration was reached by an import from another module.
    Import {
        /// The module the symbol was imported from (the resolved canonical).
        from: String,
        /// The raw import specifier, when recorded.
        specifier: Option<String>,
        /// The imported name (the name in the SOURCE module).
        imported_name: String,
    },
    /// The declaration was reached by a re-export chain.
    Reexport {
        /// The re-exporting module.
        from: String,
        /// The module the symbol re-exports TO (the next hop's canonical).
        to: String,
        /// The name the symbol is re-exported under.
        exported_name: String,
        /// The original name before the re-export rename.
        original_name: String,
    },
    /// The declaration was reached by a same-name-changing alias
    /// (`export { Foo as Bar }` / `type Bar = Foo`) within a file.
    Alias {
        /// The alias target name.
        name: String,
    },
}

/// The resolved `defineEmits` surface: named emit fields plus index signatures.
///
/// The emits object is `properties (events) + index signatures`; an
/// index-signature-only emits surface has no named events but still carries its
/// index signature (`defineEmits<{ [event: string]: [v: number] }>()`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EmitsSurface {
    /// Complete canonical emit occurrences in resolver order.
    pub fields: Vec<ResolvedEmitOccurrence>,
    /// Index signatures on the emits type-argument surface.
    pub index_signatures: Vec<ExpandedIndexSignature>,
}

/// One session-resolved emit row: the emit analysis field plus the payload's
/// published SOURCE POSITION.
///
/// `payload_source` carries the content-free source a consumer re-raises
/// through the one shared dispatch — and it is the emit payload AUTHORITY
/// (`define_emits_shape` publishes it directly; the flat evaluated fields
/// contribute metadata only). A LOCAL authored property event carries its
/// exact authored macro-payload position (`Authored(MacroPayload(..))`, the
/// analyzer-stamped locator); an INHERITED / substituted property event
/// carries the graph-native closed/use-site source projected from its value
/// node (a complete closed leaf / leaf-union / tuple fact, the projected
/// member-path route, or the arg-preserving authored use-site body slot);
/// a realized call-signature event carries the closed payload tuple built
/// from the post-event-name parameters in the node domain — label /
/// optionality / rest / order preserved, with leaf and leaf-union element
/// facts (`Closed(Tuple(..))`) — when every parameter is closed-expressible,
/// and the exact callable-occurrence replay route when any parameter is
/// richer (a named reference / composite / nested
/// object / array / callback / instantiated generic — the demand side
/// replays the signature's raw parameters through the one shared dispatch).
/// A realized emit's payload position is REQUIRED: with no stamped macro
/// type-argument base to replay off the row carries the typed
/// `Failed(UnrepresentableRequiredPayload)` position — output
/// materialization fails it instead of rendering a fabricated `unknown`
/// success.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedEmitOccurrence {
    /// Resolver-minted opaque identity for this producer/name-arm occurrence.
    pub id: verter_type_expr::facts::ResolvedEmitOccurrenceId,
    /// Event-name literal arm.
    pub name: String,
    /// Exact authored producer span when available.
    pub span: verter_span::Span,
    /// The authored producer with its file: `span` alone is one of any file
    /// that the emits type takes members from.
    pub declaration: Option<crate::typeinfo::CanonicalSpan>,
    /// Display-only payload type.
    pub payload_type: Option<String>,
    /// Exact authored payload locator when one faithfully denotes the
    /// resolved payload.
    pub payload: Option<verter_type_expr::locators::MacroPayloadLocator>,
    /// Scope paired with [`Self::payload_type`].
    pub payload_expr_scope: Option<verter_type_expr::TypeExprScope>,
    /// Authored producer description.
    pub description: Option<String>,
    /// Authored producer JSDoc tags.
    pub tags: Vec<verter_session_query::analysis::types::JsdocTag>,
    /// The payload's published source position.
    pub payload_source: verter_type_expr::facts::SourcePosition,
    /// The payload's sealed member type, read from [`Self::payload_source`]
    /// at normalize time: the tuple the emit member exports.
    pub payload_value: NamedTypeMemberOutput,
    /// Atomic payload authority, exactness, degradation, provenance, and
    /// authored evidence for this occurrence.
    pub payload_publication: verter_type_expr::TypePublication,
    /// Producer-owned callable return publication. `Some` is reserved for
    /// callable event producers; property/event-map rows use the implicit
    /// `void` contract and carry `None`.
    pub return_publication: Option<verter_type_expr::TypePublication>,
    /// Scope used to raise [`Self::return_publication`]'s selected source.
    /// Kept separate from the synthesized payload's scope.
    pub return_publication_scope: Option<verter_type_expr::TypeExprScope>,
}

pub(crate) fn resolved_emit_payload_publication(
    position: &verter_type_expr::facts::SourcePosition,
    evidence: Option<verter_type_expr::AuthoredTypeEvidence>,
) -> verter_type_expr::TypePublication {
    use verter_type_expr::facts::SemanticTypeSource;
    let exactness = match position.present() {
        Some(
            SemanticTypeSource::Closed(_)
            | SemanticTypeSource::Projected(_)
            | SemanticTypeSource::Synthesized(_),
        ) => verter_type_expr::ResolutionExactness::ExactConcrete,
        Some(SemanticTypeSource::Authored(_) | SemanticTypeSource::SyntheticSlotBinding(_)) => {
            verter_type_expr::ResolutionExactness::ExactSymbolic
        }
        None => verter_type_expr::ResolutionExactness::Incomplete,
    };
    verter_type_expr::TypePublication::from_source_position(
        position,
        exactness,
        verter_type_expr::ResolutionProvenance::FrameworkSurface,
        std::sync::Arc::from([]),
        evidence,
        &verter_type_expr::PublicationPolicy::exact_only(),
    )
}

/// One session-resolved prop row: the prop analysis field plus the member
/// VALUE's published SOURCE POSITION — the prop-type AUTHORITY
/// (`define_props_shape` publishes it directly, including its own expansion metadata). A PROVEN local authored member carries its
/// exact authored macro-payload position (`Authored(MacroPayload(..))`, the
/// analyzer-stamped locator — proven by the shared raised-shape equality);
/// a member value that decides a complete closed leaf / leaf-union / tuple
/// carries the closed fact; a resolvable reference carries its shallow
/// symbol-reference carrier; every remaining KNOWN structural value carries
/// the projected MEMBER-PATH replay route off the macro's stamped
/// type-argument base
/// ([`ProjectedTypeFact::MemberPath`](verter_type_expr::facts::ProjectedTypeFact)
/// — replayed through the one shared dispatch on demand). A type-based
/// macro member's value-type position is REQUIRED: a genuine miss carries
/// the typed `Failed(UnrepresentableRequiredMemberValue)` position — output
/// materialization fails it instead of rendering a fabricated `unknown`
/// success. A `defineModel` synthesized prop row carries its authored
/// type-argument position, or the PROVEN unannotated absence for an untyped
/// `defineModel()`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPropField {
    /// The prop analysis row (name, optionality, display annotation, JSDoc,
    /// authored payload locator).
    pub analysis: AnalyzedPropField,
    /// Immutable resolved member-value authority.
    pub authority: verter_type_expr::ResolvedTypeAuthority,
    /// Atomic locator/text/provenance evidence, when both authored parts exist.
    pub authored_evidence: Option<verter_type_expr::AuthoredTypeEvidence>,
    /// Typed callable role established from semantic identity.
    pub callable_role: verter_type_expr::PropCallableRole,
    /// Sealed shallow member type for the zero-dispatch wire encoder.
    /// `None` when no resolved type was available; `Some(Opaque)` when a
    /// resolved value lies outside the shallow vocabulary.
    pub member_type: Option<NamedTypeMemberOutput>,
}

impl ResolvedPropField {
    /// Construct a framework-surface prop row without deriving authority from
    /// display text.
    pub(crate) fn from_source_position(
        analysis: AnalyzedPropField,
        source: verter_type_expr::facts::SourcePosition,
        callable_role: verter_type_expr::PropCallableRole,
    ) -> Self {
        use verter_type_expr::facts::SemanticTypeSource;
        let exactness = match source.present() {
            Some(SemanticTypeSource::Closed(_)) => {
                verter_type_expr::ResolutionExactness::ExactConcrete
            }
            Some(_) => verter_type_expr::ResolutionExactness::ExactSymbolic,
            None => verter_type_expr::ResolutionExactness::ExactConcrete,
        };
        let authored_evidence = crate::authored_evidence_producer::from_analyzed_prop(&analysis);
        Self {
            analysis,
            authority: verter_type_expr::ResolvedTypeAuthority::from_source_position(
                &source,
                exactness,
                verter_type_expr::ResolutionProvenance::FrameworkSurface,
                Arc::from([]),
            ),
            authored_evidence,
            callable_role,
            member_type: None,
        }
    }
}

/// One session-resolved expose row: the expose analysis field plus the
/// member VALUE's published SOURCE POSITION — the exposed-type AUTHORITY
/// for `defineExpose<T>()` type-argument surface members (the extraction
/// layer publishes it directly; the flat evaluated lane contributes
/// metadata only). Same source vocabulary as [`ResolvedPropField`]; expose
/// analyzer fields never stamp an authored payload, so the sources are the
/// closed/ref upgrades, the projected member-path replay route, or the
/// typed failure for a genuine miss.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedExposeField {
    /// The expose analysis row (name, JSDoc).
    pub analysis: AnalyzedExposeField,
    /// Authority of this exact resolved member, independent of another expansion lane.
    pub authority: verter_type_expr::ResolvedTypeAuthority,
    /// Authored value evidence when the producer can address the exact value.
    pub authored_evidence: Option<verter_type_expr::AuthoredTypeEvidence>,
}

/// The resolved `defineOptions<T>()` object surface.
///
/// The pass-through object surface the options projection produces — the named
/// members of the options type argument, each carrying its sealed shallow
/// [`NamedTypeMemberOutput`] value.
#[derive(Debug, Clone, Default, PartialEq, verter_no_typeexpr::NoTypeExpr)]
pub struct OptionsSurface {
    /// Named members of the options object surface.
    pub members: Vec<NamedTypeMember>,
}

/// The resolved `defineExpose<T>()` object surface.
#[derive(Debug, Clone, Default, PartialEq, verter_no_typeexpr::NoTypeExpr)]
pub struct ExposeSurface {
    /// Named members of the expose object surface.
    pub members: Vec<NamedTypeMember>,
}

/// The resolved `defineModel<T>()` binding(s).
///
/// Each `defineModel` macro contributes one model binding (the model name plus
/// the synthesized prop field for the binding's value type).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelSurface {
    /// One entry per `defineModel` binding.
    pub bindings: Vec<ModelBinding>,
}

/// One `defineModel` binding.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelBinding {
    /// The model name (`defineModel("title")` → `"title"`; the default model is
    /// `"modelValue"`).
    pub name: String,
    /// The synthesized prop field carrying the binding's value type.
    pub prop: AnalyzedPropField,
    /// The binding value's sealed shallow output, read off the same props
    /// row [`Self::prop`] comes from: `None` when no resolved type was
    /// available.
    pub value: Option<NamedTypeMemberOutput>,
    /// The binding value's published source: the address a reference to the
    /// model member replays. `None` when the row published no source.
    pub source: Option<verter_type_expr::facts::SemanticTypeSource>,
}

/// The sealed shallow OUTPUT value of a named object-surface member — the
/// CLOSED vocabulary the zero-dispatch wire encoder publishes for a
/// member value. One arm per shallow-encodable shape: a primitive /
/// literal leaf, a bare named reference (type arguments are NOT
/// carried — expanding them would be an eager second walk), the empty
/// object surface, a one-level object (function-parameter slot
/// bindings), a root function with one-level parameter/return
/// structure, and the [`Self::Opaque`] degradation for every value
/// outside that vocabulary (never a fabricated ref, never a raw
/// `TypeExpr`). `NoTypeExpr` by derive; there is no public unwrap back to
/// a `TypeExpr`.
#[derive(Debug, Clone, PartialEq, verter_no_typeexpr::NoTypeExpr)]
pub enum NamedTypeMemberOutput {
    /// A primitive leaf (`string` / `number` / …).
    Primitive(verter_type_expr::PrimitiveName),
    /// A literal leaf (`"solid"` / `42` / `true` / `1n`).
    Literal(verter_type_expr::LiteralValue),
    /// A bare named reference — the shallow-by-default escape (the consumer
    /// re-resolves the name on demand).
    Ref {
        /// The referenced type name.
        name: Arc<str>,
    },
    /// The empty object surface (`{}`) — the one structural shape the shallow
    /// vocabulary encodes directly.
    EmptyObject,
    /// A root callable with one-level parameter/return structure.
    Function {
        /// Source-ordered parameters.
        parameters: Vec<NamedCallableParam>,
        /// Return type; `None` is honest absence (the wire signature uses
        /// node id 0 rather than fabricating `void`).
        return_type: Option<NamedTypeLeaf>,
    },
    /// A tuple of leaf or leaf-union elements: an emit's payload, one
    /// element per payload position.
    Tuple {
        /// Whether the tuple is readonly.
        readonly: bool,
        /// Source-ordered elements.
        elements: Vec<NamedTupleElement>,
    },
    /// A resolved value outside the shallow output vocabulary — degraded at
    /// CONSTRUCTION time (the producer classifies and discards its transient
    /// raised form), encoded as a structurally-unencodable opaque on the wire.
    Opaque,
}

/// One tuple element in the sealed vocabulary. Not recursive.
#[derive(Debug, Clone, PartialEq, verter_no_typeexpr::NoTypeExpr)]
pub struct NamedTupleElement {
    /// The element label; `None` for an unlabeled element.
    pub label: Option<Arc<str>>,
    /// Whether the element is optional.
    pub optional: bool,
    /// Whether the element is a rest element.
    pub rest: bool,
    /// The element type.
    pub ty: NamedTupleElementType,
}

/// A tuple element's sealed type: a leaf, or a finite union of leaves.
#[derive(Debug, Clone, PartialEq, verter_no_typeexpr::NoTypeExpr)]
pub enum NamedTupleElementType {
    /// A primitive / literal / ref / empty-object / opaque leaf.
    Leaf(NamedTypeLeaf),
    /// A finite union of leaves (`'a' | 'b'`).
    Union(Vec<NamedTypeLeaf>),
}

/// A non-recursive leaf in the sealed vocabulary (function return / object
/// property). Nested callables degrade to [`Self::Opaque`].
#[derive(Debug, Clone, PartialEq, verter_no_typeexpr::NoTypeExpr)]
pub enum NamedTypeLeaf {
    /// A primitive leaf.
    Primitive(verter_type_expr::PrimitiveName),
    /// A literal leaf.
    Literal(verter_type_expr::LiteralValue),
    /// A bare named reference.
    Ref {
        /// The referenced type name.
        name: Arc<str>,
    },
    /// The empty object surface.
    EmptyObject,
    /// Outside the leaf vocabulary.
    Opaque,
}

/// One named property of a one-level object in the sealed vocabulary.
#[derive(Debug, Clone, PartialEq, verter_no_typeexpr::NoTypeExpr)]
pub struct NamedObjectProperty {
    /// Property name.
    pub name: Arc<str>,
    /// Sealed property type (a leaf — no nested objects).
    pub ty: NamedTypeLeaf,
    /// Whether the property is optional.
    pub optional: bool,
}

/// One callable parameter in the sealed vocabulary.
#[derive(Debug, Clone, PartialEq, verter_no_typeexpr::NoTypeExpr)]
pub struct NamedCallableParam {
    /// Parameter name, when present.
    pub name: Option<Arc<str>>,
    /// Sealed parameter type: a leaf or a one-level bindings object.
    pub ty: NamedParamType,
    /// Whether the parameter is optional.
    pub optional: bool,
    /// Whether the parameter is a rest parameter.
    pub rest: bool,
}

/// A function parameter's sealed type: a leaf, or a one-level object of
/// leaves (Vue slot bindings). Not recursive.
#[derive(Debug, Clone, PartialEq, verter_no_typeexpr::NoTypeExpr)]
pub enum NamedParamType {
    /// A primitive / literal / ref / empty-object / opaque leaf.
    Leaf(NamedTypeLeaf),
    /// A one-level named-property object.
    Object {
        /// Source-ordered named properties.
        properties: Vec<NamedObjectProperty>,
    },
}

impl NamedTypeMemberOutput {
    /// Convert the graph-native raised-shape classifier into the wire-facing
    /// shallow vocabulary. No reverse materialization occurs on this path.
    pub(crate) fn from_raised_shallow(
        raised: verter_type_engine::project_semantic_dispatch::raise::RaisedShallowMemberOutput,
    ) -> Self {
        use verter_type_engine::project_semantic_dispatch::raise::RaisedShallowMemberOutput;

        match raised {
            RaisedShallowMemberOutput::Primitive(name) => Self::Primitive(name),
            RaisedShallowMemberOutput::Literal(lit) => Self::Literal(lit),
            RaisedShallowMemberOutput::Ref { name } => Self::Ref { name },
            RaisedShallowMemberOutput::EmptyObject => Self::EmptyObject,
            RaisedShallowMemberOutput::Object { .. } => Self::Opaque,
            RaisedShallowMemberOutput::Function {
                parameters,
                return_type,
            } => Self::Function {
                parameters: parameters
                    .into_iter()
                    .map(|param| NamedCallableParam {
                        name: param.name,
                        ty: NamedParamType::from_raised_shallow(param.ty),
                        optional: param.optional,
                        rest: param.rest,
                    })
                    .collect(),
                return_type: return_type.map(|ty| NamedTypeLeaf::from_raised_shallow(*ty)),
            },
            RaisedShallowMemberOutput::Opaque => Self::Opaque,
        }
    }
}

impl NamedTypeMemberOutput {
    /// An emit payload's member type, read from its published payload
    /// position: a closed tuple fact is converted as it stands; a replayable
    /// source is raised under the navigable published view a framework
    /// member reference replays under, and its tuple read element by element.
    /// A failed, absent or unraisable payload is opaque.
    pub(crate) fn emit_payload<C: verter_type_engine::resolver_core::ResolverCapabilities>(
        dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<'_, C>,
        scope_canonical: &str,
        position: &verter_type_expr::facts::SourcePosition,
    ) -> Self {
        use verter_type_expr::facts::{ClosedTypeFact, SemanticTypeSource};
        let Some(source) = position.present() else {
            return Self::Opaque;
        };
        if let SemanticTypeSource::Closed(ClosedTypeFact::Tuple(tuple)) = source {
            return Self::Tuple {
                readonly: tuple.readonly,
                elements: tuple
                    .elements
                    .iter()
                    .map(|element| NamedTupleElement {
                        label: element.label.as_deref().map(Arc::from),
                        optional: element.optional,
                        rest: element.rest,
                        ty: NamedTupleElementType::from_fact(&element.ty),
                    })
                    .collect(),
            };
        }
        if !crate::typeinfo::node_refs::is_replayable_source(source) {
            return Self::Opaque;
        }
        // The raised payload lives only while a construction scope roots it:
        // classify it inside one, whatever scope the caller holds.
        let _scope = dispatch.enter_construction_scope();
        crate::typeinfo::node_refs::source_scope_owner(source)
            .and_then(|scope_owner| {
                crate::typeinfo::node_refs::raise_framework_member_source(
                    dispatch,
                    scope_canonical,
                    scope_owner,
                    source,
                )
            })
            .map_or(Self::Opaque, |node| Self::raised_payload(dispatch, node))
    }

    /// A raised payload node: a tuple element by element, else its shallow
    /// output.
    fn raised_payload<C: verter_type_engine::resolver_core::ResolverCapabilities>(
        dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<'_, C>,
        node: verter_type_engine::semantic_query::SemanticNodeId,
    ) -> Self {
        use verter_type_engine::project_semantic_dispatch::raise::node_shallow_member_output_with_dispatch;
        use verter_type_engine::semantic_query::SemanticNodeData;
        if let Some(data) = dispatch.graph().read_in_scope(node) {
            if let SemanticNodeData::Tuple { elements, readonly } = data.as_ref() {
                return Self::Tuple {
                    readonly: *readonly,
                    elements: elements
                        .iter()
                        .map(|element| NamedTupleElement {
                            label: element
                                .label
                                .as_ref()
                                .map(|label| Arc::from(label.to_string())),
                            optional: element.optional,
                            rest: element.rest,
                            ty: dispatch.node_leaf_fact_or_union(element.value).map_or_else(
                                || {
                                    NamedTupleElementType::Leaf(
                                        node_shallow_member_output_with_dispatch(
                                            dispatch,
                                            element.value,
                                        )
                                        .map_or(
                                            NamedTypeLeaf::Opaque,
                                            NamedTypeLeaf::from_raised_shallow,
                                        ),
                                    )
                                },
                                |fact| NamedTupleElementType::from_fact(&fact),
                            ),
                        })
                        .collect(),
                };
            }
        }
        node_shallow_member_output_with_dispatch(dispatch, node)
            .map_or(Self::Opaque, Self::from_raised_shallow)
    }
}

impl NamedTypeMemberOutput {
    /// A member value's sealed shallow type read from its replayable
    /// `source`, raised (inside its own construction scope) in the
    /// navigable published view a member reference replays under. `None`
    /// when the source is not replayable or does not raise.
    pub(crate) fn from_member_source<C: verter_type_engine::resolver_core::ResolverCapabilities>(
        dispatch: &verter_type_engine::project_semantic_dispatch::ProjectSemanticDispatch<'_, C>,
        scope_canonical: &str,
        source: &verter_type_expr::facts::SemanticTypeSource,
    ) -> Option<Self> {
        if !crate::typeinfo::node_refs::is_replayable_source(source) {
            return None;
        }
        let _scope = dispatch.enter_construction_scope();
        let scope_owner = crate::typeinfo::node_refs::source_scope_owner(source)?;
        let node = crate::typeinfo::node_refs::raise_framework_member_source(
            dispatch,
            scope_canonical,
            scope_owner,
            source,
        )?;
        verter_type_engine::project_semantic_dispatch::raise::node_shallow_member_output_with_dispatch(
            dispatch, node,
        )
        .map(Self::from_raised_shallow)
    }
}

impl NamedTupleElementType {
    /// A closed element fact: a leaf or a leaf union; any other element
    /// form is an opaque leaf.
    fn from_fact(fact: &verter_type_expr::facts::FactOrLocator) -> Self {
        use verter_type_expr::facts::FactOrLocator;
        match fact {
            FactOrLocator::Leaf(leaf) => Self::Leaf(NamedTypeLeaf::from_leaf_fact(leaf)),
            FactOrLocator::LeafUnion(leaves) => {
                Self::Union(leaves.iter().map(NamedTypeLeaf::from_leaf_fact).collect())
            }
            FactOrLocator::Locator(_)
            | FactOrLocator::MacroPayload(_)
            | FactOrLocator::LeafObject(_) => Self::Leaf(NamedTypeLeaf::Opaque),
        }
    }
}

impl NamedTypeLeaf {
    /// A closed leaf fact. A number literal whose stored text does not
    /// parse as a number is opaque.
    fn from_leaf_fact(leaf: &verter_type_expr::facts::LeafTypeFact) -> Self {
        use verter_type_expr::facts::LeafTypeFact;
        use verter_type_expr::LiteralValue;
        match leaf {
            LeafTypeFact::Primitive(name) => Self::Primitive(*name),
            LeafTypeFact::StringLiteral(text) => Self::Literal(LiteralValue::String(text.clone())),
            LeafTypeFact::NumberLiteral(text) => {
                text.parse::<f64>().map_or(Self::Opaque, |number| {
                    Self::Literal(LiteralValue::Number(number))
                })
            }
            LeafTypeFact::BooleanLiteral(flag) => Self::Literal(LiteralValue::Boolean(*flag)),
            LeafTypeFact::Ref(name) => Self::Ref {
                name: Arc::from(name.as_str()),
            },
        }
    }

    fn from_raised_shallow(
        raised: verter_type_engine::project_semantic_dispatch::raise::RaisedShallowMemberOutput,
    ) -> Self {
        use verter_type_engine::project_semantic_dispatch::raise::RaisedShallowMemberOutput;
        match raised {
            RaisedShallowMemberOutput::Primitive(name) => Self::Primitive(name),
            RaisedShallowMemberOutput::Literal(lit) => Self::Literal(lit),
            RaisedShallowMemberOutput::Ref { name } => Self::Ref { name },
            RaisedShallowMemberOutput::EmptyObject => Self::EmptyObject,
            RaisedShallowMemberOutput::Object { .. }
            | RaisedShallowMemberOutput::Function { .. }
            | RaisedShallowMemberOutput::Opaque => Self::Opaque,
        }
    }
}

impl NamedParamType {
    fn from_raised_shallow(
        raised: verter_type_engine::project_semantic_dispatch::raise::RaisedShallowMemberOutput,
    ) -> Self {
        use verter_type_engine::project_semantic_dispatch::raise::RaisedShallowMemberOutput;
        match raised {
            RaisedShallowMemberOutput::Object { properties } => Self::Object {
                properties: properties
                    .into_iter()
                    .map(|property| NamedObjectProperty {
                        name: property.name,
                        ty: NamedTypeLeaf::from_raised_shallow(property.ty),
                        optional: property.optional,
                    })
                    .collect(),
            },
            other => Self::Leaf(NamedTypeLeaf::from_raised_shallow(other)),
        }
    }
}

/// A named member of a resolved object surface (options / expose).
#[derive(Debug, Clone, PartialEq, verter_no_typeexpr::NoTypeExpr)]
pub struct NamedTypeMember {
    /// The member name.
    pub name: String,
    /// Whether the member is optional.
    pub is_optional: bool,
    /// The member's sealed shallow output value: `None` when no resolved type
    /// was available at all; `Some(NamedTypeMemberOutput::Opaque)` when a
    /// resolved value exists but lies outside the shallow output vocabulary.
    /// The two states stay distinct on the wire (different opaque
    /// diagnostics).
    pub value: Option<NamedTypeMemberOutput>,
    /// Exact TypeScript display of the resolved member value when the producing
    /// output sink materialized the full value type. This is a display-only
    /// publication sidecar: semantic decisions continue to use the graph node
    /// and [`Self::value`] remains the closed shallow wire vocabulary.
    pub type_annotation: Option<String>,
    /// Named type references preserved by [`Self::type_annotation`]. Public
    /// declaration projectors use this inventory to retain only the imports
    /// required by the emitted annotation; it is never a resolution input.
    pub type_references: Vec<String>,
    /// The most relevant authored member-name span in the owning carrier, when
    /// the framework capture can provide one. Generated declaration source maps
    /// use this anchor for definition/navigation fidelity.
    pub source_span: Option<verter_span::Span>,
}

/// The framework-neutral macro-payload result covering all six surfaces.
///
/// A surface is `Some` when the adapter resolved it (possibly empty); `None`
/// when the selector carries no such macro. Every framework adapter produces
/// the same six-surface shapes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MacroSurfaceDtos {
    /// Diagnostics of the resolution that produced these rows, retained on warm reads.
    pub diagnostics: Vec<verter_session_query::analysis::component_meta::MacroExpansionDiagnostics>,
    /// Output projection of this macro membership demand, independent of its fields.
    pub domain_guarantee:
        Option<verter_session_query::analysis::component_meta::MetadataFactGuarantee>,
    /// The resolved props surface.
    pub props: Option<PropsSurface>,
    /// The resolved emits surface.
    pub emits: Option<EmitsSurface>,
    /// The resolved slots surface.
    pub slots: Option<Vec<AnalyzedSlotField>>,
    /// Producer-owned slot return publications aligned one-for-one with
    /// [`Self::slots`]. A missing row is an invariant violation at the
    /// framework boundary; `None` within the vector means that slot has no
    /// typed return source.
    pub slot_return_publications: Vec<Option<verter_type_expr::TypePublication>>,
    /// Sealed per-slot member types keyed by slot name for the
    /// zero-dispatch encoder. Empty when the slot normalizer did not
    /// classify callables.
    pub slot_member_types: Vec<NamedTypeMember>,
    /// The resolved options object surface.
    pub options: Option<OptionsSurface>,
    /// The resolved expose object surface (the framework-neutral
    /// [`NamedTypeMember`] pass-through, consumed by the wire `graph_export`).
    pub expose: Option<ExposeSurface>,
    /// The resolved expose rows in the component-meta shape — the per-member
    /// normalize that carries the JSDoc the [`ExposeSurface`] pass-through
    /// drops, each paired with its session-resolved member-value SOURCE.
    /// Empty when no `defineExpose` surface was resolved. The component-meta
    /// extract layer reads these (the SFC object-literal fields union with
    /// them downstream).
    pub exposed_fields: Vec<ResolvedExposeField>,
    /// Each options member's value source, by member name: the address a
    /// reference to the member replays. Empty when no `defineOptions`
    /// surface was resolved.
    pub option_sources: Vec<MemberValueSource>,
    /// Each slot's value source, by slot name: the address a reference to
    /// the slot member replays (its realized callable root is read off the
    /// replayed value, as [`Self::slot_member_types`] is). Empty when no
    /// `defineSlots` surface was resolved.
    pub slot_sources: Vec<MemberValueSource>,
    /// The resolved model binding(s).
    pub model: Option<ModelSurface>,
}

/// One named member's published value source.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberValueSource {
    /// The member's published name.
    pub name: String,
    /// The member value's source position.
    pub source: verter_type_expr::facts::SourcePosition,
}

impl MacroSurfaceDtos {
    /// The resolved prop fields, or an empty slice when no props surface was
    /// resolved.
    ///
    /// The flat-vector accessor the meta-shape consumers
    /// (`meta_resolve::projectors::define_shapes`,
    /// `resolver_core::component_meta`) read: the props surface NESTS its named
    /// fields inside [`PropsSurface`], and these accessors hand back the inner
    /// vectors so a consumer reads `prop_fields()` / `prop_index_signatures()`
    /// without unwrapping the surface.
    #[must_use]
    pub fn prop_fields(&self) -> &[ResolvedPropField] {
        self.props
            .as_ref()
            .map_or(&[], |surface| surface.fields.as_slice())
    }

    /// The resolved props index signatures, or an empty slice when no props
    /// surface was resolved (`defineProps<{ [k: string]: string }>()`).
    #[must_use]
    pub fn prop_index_signatures(&self) -> &[ExpandedIndexSignature] {
        self.props
            .as_ref()
            .map_or(&[], |surface| surface.index_signatures.as_slice())
    }

    /// The resolved emit rows (analysis field + payload source), or an empty
    /// slice when no emits surface was resolved.
    #[must_use]
    pub fn emit_fields(&self) -> &[ResolvedEmitOccurrence] {
        self.emits
            .as_ref()
            .map_or(&[], |surface| surface.fields.as_slice())
    }

    /// The resolved emits index signatures, or an empty slice when no emits
    /// surface was resolved (`defineEmits<{ [event: string]: [v: number] }>()`).
    #[must_use]
    pub fn emit_index_signatures(&self) -> &[ExpandedIndexSignature] {
        self.emits
            .as_ref()
            .map_or(&[], |surface| surface.index_signatures.as_slice())
    }

    /// The resolved slot fields, or an empty slice when no slots surface was
    /// resolved.
    #[must_use]
    pub fn slot_fields(&self) -> &[AnalyzedSlotField] {
        self.slots.as_deref().unwrap_or(&[])
    }

    /// Producer-owned return publications aligned with [`Self::slot_fields`].
    #[must_use]
    pub fn slot_return_publications(&self) -> &[Option<verter_type_expr::TypePublication>] {
        self.slot_return_publications.as_slice()
    }

    /// The resolved expose fields in the component-meta [`AnalyzedExposeField`]
    /// shape, or an empty slice when no `defineExpose` surface was resolved.
    /// Mirrors [`Self::prop_fields`] / [`Self::emit_fields`] / [`Self::slot_fields`]
    /// for the expose surface.
    #[must_use]
    pub fn expose_fields(&self) -> &[ResolvedExposeField] {
        self.exposed_fields.as_slice()
    }

    /// The resolved prop DEFAULT values (the framework-neutral SIDECAR), or an
    /// empty slice when no props surface was resolved or the adapter captured
    /// no defaults.
    #[must_use]
    pub fn prop_defaults(&self) -> &[AnalyzedDefaultValue] {
        self.props
            .as_ref()
            .map_or(&[], |surface| surface.prop_defaults.as_slice())
    }

    /// The resolved prop ORIGIN entries (the framework-neutral SIDECAR), or an
    /// empty slice when no props surface was resolved or no prop origin was
    /// resolver-known.
    #[must_use]
    pub fn prop_origins(&self) -> &[PropOriginEntry] {
        self.props
            .as_ref()
            .map_or(&[], |surface| surface.prop_origins.as_slice())
    }
}

impl crate::framework::surface_store::FrameworkSurfaceDtoBundle for MacroSurfaceDtos {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Why a `.vue` macro DTO demand was refused before any DTO was computed.
///
/// A refusal is never a surface: it is not cached and never reads as a
/// complete empty bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroDtosRefusal {
    /// The host's framework options do not admit the Vue adapter, so it has
    /// no Vue surface store.
    VueNotAdmitted,
    /// The owner file is a carrier (or adapter module) of another framework.
    IncompatibleCarrier,
    /// No current store view settled within the store-view manager's
    /// budget. Churn, not a query fault.
    UnsettledInput,
}

impl MacroDtosRefusal {
    /// The refusal as a read an in-request consumer folds: an empty bundle
    /// marked PARTIAL, so the enclosing result is never admitted as complete.
    #[must_use]
    pub fn into_partial_read(self) -> MacroDtosRead {
        use verter_type_engine::semantic_query::{FactStatus, PartialReason, PartialReasonSet};
        let (guarantee, reasons) = match self {
            Self::VueNotAdmitted | Self::IncompatibleCarrier => (
                crate::typeinfo::surface_resolution::unavailable_query_fault_guarantee(),
                PartialReasonSet::SEMANTIC_QUERY_FAULT,
            ),
            // Churn is not a query fault: the read is unavailable because the
            // view was unstable.
            Self::UnsettledInput => (
                crate::typeinfo::surface_resolution::metadata_guarantee(
                    FactStatus::Unavailable(
                        verter_type_engine::semantic_query::surface_resolution::NonEmptyReasons::of(
                            PartialReason::UnstableState,
                        ),
                    ),
                    true,
                ),
                PartialReasonSet::UNSTABLE_STATE,
            ),
        };
        MacroDtosRead {
            dtos: std::sync::Arc::new(MacroSurfaceDtos {
                domain_guarantee: Some(guarantee),
                ..MacroSurfaceDtos::default()
            }),
            completeness: verter_type_engine::semantic_query::ResultCompleteness::partial(reasons),
        }
    }
}

/// A resolved macro DTO bundle PLUS the per-result completeness the cold
/// compute observed.
///
/// `vue_macro_dtos_with_ctx` hands this back instead of a bare
/// `Arc<MacroSurfaceDtos>` so every consumer can fold the surface's
/// partiality into its own request-result completeness. A `Partial` bundle
/// (a budget exhaustion / fatal `QueryError` tripped the surface
/// resolution mid-materialisation) is RETURNED to the caller but is NEVER
/// admitted into the host's `vue_surface_store` — a partial surface in the
/// store would launder a warm complete replay on the next request (the
/// no-poison invariant). Consumers fold `completeness` via
/// [`verter_type_engine::request_context::mark_request_result_partial`]
/// (see [`Self::observe_partial`]) so the enclosing component-meta result's
/// warm promotion is refused too.
#[derive(Debug, Clone)]
pub struct MacroDtosRead {
    /// The resolved (possibly partial) DTO bundle.
    pub dtos: std::sync::Arc<MacroSurfaceDtos>,
    /// The completeness of the cold compute that produced `dtos`. `Complete`
    /// when the bundle was served from a warm store hit (only `Complete`
    /// bundles ever enter the store) or resolved without tripping a fuse.
    pub completeness: verter_type_engine::semantic_query::ResultCompleteness,
}

impl MacroDtosRead {
    /// Whether the resolved surface is a genuine partial.
    #[must_use]
    pub fn is_partial(&self) -> bool {
        self.completeness.is_partial()
    }

    /// Fold a partial surface into the active request-result completeness so
    /// the enclosing component-meta result's warm promotion is refused. A
    /// no-op when the surface is `Complete`.
    ///
    /// The bundle's OWN reason classes are folded, not the anonymous
    /// boolean bridge. A consumer that treats one class as CONTAINED cannot
    /// tell a contained-only observation from a mixed one once the
    /// unclassified bit is present, so re-lifting a named class as
    /// `PROPAGATED` silently un-contains it — and this read is holding the
    /// producer's classes the whole time.
    pub fn observe_partial(&self) {
        if self.completeness.is_partial() {
            verter_type_engine::request_context::mark_request_result_partial_from_read_with(
                self.completeness.reasons(),
            );
        }
    }
}

/// The per-surface resolution outcome the executor produces.
///
/// Maps DIRECTLY onto the wire `FrameworkSurfaceKindSupport` — `None` can NOT
/// stand in for the supported-empty / miss / partial / unsupported distinction:
/// - [`ResolvedOutcome::Resolved`] → SUPPORTED (a supported-empty surface is
///   `Resolved(empty)`, never `Missing`);
/// - [`ResolvedOutcome::Partial`] → PARTIAL (e.g. a budget-exceeded usable
///   subset);
/// - [`ResolvedOutcome::Unsupported`] → UNSUPPORTED;
/// - [`ResolvedOutcome::Missing`] → the selector has no such surface (e.g. no
///   `defineOptions`) — distinct from supported-empty; a `Missing` outcome for a
///   kind the adapter DOES support resolves to SUPPORTED-empty downstream.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedOutcome<T> {
    /// A fully-resolved surface (SUPPORTED).
    Resolved(T),
    /// A partially-resolved surface plus its diagnostic MESSAGES (PARTIAL).
    ///
    /// Diagnostics carry their message TEXT (not a pre-baked wire
    /// `GraphDiagnostic` with a fabricated `message_name_id`); the wire encoder
    /// (`graph_export`) is the SOLE interner — it puts each message into the
    /// graph string table and stamps the diagnostic's `message_name_id` so it
    /// always indexes a real entry.
    Partial {
        /// The usable resolved subset.
        value: T,
        /// Diagnostic messages describing the partiality.
        diagnostics: Vec<String>,
    },
    /// The surface is unsupported plus its diagnostic MESSAGES (UNSUPPORTED).
    Unsupported {
        /// Diagnostic messages describing why the surface is unsupported.
        diagnostics: Vec<String>,
    },
    /// The selector carries no such surface (distinct from supported-empty).
    Missing,
}

impl<T> ResolvedOutcome<T> {
    /// Downgrade an outcome whose RESOLUTION was degraded.
    ///
    /// The wire's `SUPPORTED` + `GRAPH_EXACTNESS_EXACT_RESOLVED` pair is a
    /// CLAIM: "this is the surface, exactly". A resolution that could not
    /// determine part of what it read has no business making it — a
    /// degraded surface was byte-indistinguishable on the wire from a
    /// clean one, empty members and all, so a consumer had no way to tell
    /// "this component declares no props" from "we could not work out its
    /// props".
    ///
    /// `Missing` is downgraded too, and that arm is the one that mattered:
    /// a demand whose resolution degraded to nothing encoded as
    /// SUPPORTED-EMPTY-EXACT. `empty` supplies the value-shaped carrier for
    /// the resulting `Partial`; `Unsupported` is already the strongest
    /// negative and is left alone.
    #[must_use]
    pub fn degraded_by(self, diagnostic: impl Into<String>, empty: impl FnOnce() -> T) -> Self {
        match self {
            ResolvedOutcome::Resolved(value) => ResolvedOutcome::Partial {
                value,
                diagnostics: vec![diagnostic.into()],
            },
            ResolvedOutcome::Partial {
                value,
                mut diagnostics,
            } => {
                diagnostics.push(diagnostic.into());
                ResolvedOutcome::Partial { value, diagnostics }
            }
            ResolvedOutcome::Unsupported { diagnostics } => {
                ResolvedOutcome::Unsupported { diagnostics }
            }
            ResolvedOutcome::Missing => ResolvedOutcome::Partial {
                value: empty(),
                diagnostics: vec![diagnostic.into()],
            },
        }
    }

    /// The resolved value, if the outcome carries one (`Resolved` or `Partial`).
    #[must_use]
    pub fn value(&self) -> Option<&T> {
        match self {
            ResolvedOutcome::Resolved(v) | ResolvedOutcome::Partial { value: v, .. } => Some(v),
            ResolvedOutcome::Unsupported { .. } | ResolvedOutcome::Missing => None,
        }
    }
}

/// The resolved macro-payload bundle as the executor hands it to `normalize`.
pub type ResolvedMacroPayload = ResolvedOutcome<Arc<MacroSurfaceDtos>>;

/// One normalized framework surface: the wire kind plus its per-kind DTO
/// outcome.
///
/// The output of [`FrameworkSurfaceAdapter::normalize`](crate::typeinfo::framework_surface::FrameworkSurfaceAdapter::normalize):
/// the adapter folds the executor-resolved [`ResolvedSurfaces`](crate::typeinfo::framework_surface::ResolvedSurfaces)
/// into one [`MacroSurfaceDtos`] outcome per surface kind. The wire encoder
/// (`graph_export`) consumes these per-kind outcomes as DATA — it never
/// re-resolves. The outcome's status maps DIRECTLY onto the wire support enum;
/// a supported-but-empty surface is `Resolved` with an empty bundle, distinct
/// from `Missing`.
#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedSurface {
    /// The wire surface kind.
    pub kind: verter_protocol::typeinfo::graph::FrameworkSurfaceKind,
    /// The per-kind normalized DTO bundle outcome.
    pub outcome: ResolvedOutcome<MacroSurfaceDtos>,
}

/// The full set of normalized surfaces an adapter's `normalize` produces.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NormalizedSurfaces {
    /// One normalized surface per kind the adapter produced.
    pub surfaces: Vec<NormalizedSurface>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framework::surface_store::FrameworkSurfaceDtoBundle;

    #[test]
    fn macro_surface_dtos_covers_all_six_surfaces() {
        // Whole-struct destructure pin: every wire surface kind has a slot, so a
        // future surface addition forces this test to acknowledge it.
        let dtos = MacroSurfaceDtos::default();
        let MacroSurfaceDtos {
            domain_guarantee: _,
            diagnostics: _,
            props,
            emits,
            slots,
            slot_return_publications,
            slot_member_types,
            options,
            expose,
            exposed_fields,
            option_sources,
            slot_sources,
            model,
        } = &dtos;
        assert!(props.is_none());
        assert!(emits.is_none());
        assert!(slots.is_none());
        assert!(slot_return_publications.is_empty());
        assert!(slot_member_types.is_empty());
        assert!(options.is_none());
        assert!(expose.is_none());
        assert!(exposed_fields.is_empty());
        assert!(option_sources.is_empty());
        assert!(slot_sources.is_empty());
        assert!(model.is_none());
    }

    #[test]
    fn props_surface_carries_fields_and_index_signatures() {
        // Whole-struct destructure pin: the props surface is `fields + index
        // signatures` — dropping the index-signature slot must fail this.
        let surface = PropsSurface::default();
        let PropsSurface {
            fields,
            index_signatures,
            prop_defaults,
            prop_origins,
        } = &surface;
        assert!(fields.is_empty());
        assert!(index_signatures.is_empty());
        assert!(prop_defaults.is_empty());
        assert!(prop_origins.is_empty());
    }

    #[test]
    fn emits_surface_carries_fields_and_index_signatures() {
        // Whole-struct destructure pin: the emits surface is `fields + index
        // signatures` — an index-signature-only emits surface still carries its
        // index signature, so the slot must stay.
        let surface = EmitsSurface::default();
        let EmitsSurface {
            fields,
            index_signatures,
        } = &surface;
        assert!(fields.is_empty());
        assert!(index_signatures.is_empty());
    }

    #[test]
    fn resolved_outcome_distinguishes_empty_from_missing() {
        // Supported-empty is Resolved(empty) — distinct from Missing.
        let empty: ResolvedOutcome<Vec<u32>> = ResolvedOutcome::Resolved(Vec::new());
        let missing: ResolvedOutcome<Vec<u32>> = ResolvedOutcome::Missing;
        assert_ne!(empty, missing);
        assert!(empty.value().is_some());
        assert!(missing.value().is_none());
    }

    #[test]
    fn resolved_outcome_value_reaches_partial_subset() {
        let partial: ResolvedOutcome<u32> = ResolvedOutcome::Partial {
            value: 7,
            diagnostics: Vec::new(),
        };
        assert_eq!(partial.value(), Some(&7));
        let unsupported: ResolvedOutcome<u32> = ResolvedOutcome::Unsupported {
            diagnostics: Vec::new(),
        };
        assert!(unsupported.value().is_none());
    }

    #[test]
    fn macro_surface_dtos_is_a_dto_bundle() {
        let dtos = MacroSurfaceDtos::default();
        // The bundle's Any bridge downcasts back to the concrete type.
        let erased: &dyn FrameworkSurfaceDtoBundle = &dtos;
        assert!(erased.as_any().downcast_ref::<MacroSurfaceDtos>().is_some());
    }
}
