use super::*;
use std::collections::BTreeMap;
use verter_session_query::analysis::types::{
    AnalyzedImport, AnalyzedImportBinding, AnalyzedMacro, AnalyzedMacroKind, ImportBindingKind,
    ResolvedLocalType,
};
use verter_session_query::declarations::metadata::ResolvedExportTarget;
use verter_session_query::declarations::DeclarationId;
use verter_span::Span;
use verter_type_expr::{PrimitiveName, TopLevelOwnerId};

/// The analyzer's synthesized closed shape for a locally-resolved type
/// reference: a non-primitive body stays a shallow named-reference locator
/// resolved on demand, under the analyzer's local-file scope convention (the
/// empty producing canonical) — the same idiom as the production
/// `local_type_ref_shape` producer in `verter_semantic::analysis::macros`.
fn local_ref_shape(type_ref: &str) -> verter_type_expr::facts::ResolvedLocalShape {
    verter_type_expr::facts::ResolvedLocalShape::Ref(
        verter_type_expr::locators::SymbolBodyLocator {
            anchor: verter_type_expr::locators::AuthoredAnchor {
                canonical_id: verter_type_expr::OwnedStr::from(""),
                owner: TopLevelOwnerId::instance(0),
                symbol: verter_type_expr::OwnedStr::from(type_ref),
                space: verter_type_expr::locators::LocatorSymbolSpace::Type,
            },
        },
    )
}

#[derive(Clone)]
struct TestSnapshot {
    imports: Vec<AnalyzedImport>,
    macros: Vec<AnalyzedMacro>,
    macro_type_deps: Vec<verter_session_query::analysis::types::MacroTypeDep>,
}

struct TestHost {
    native_prop_sources: BTreeMap<(String, String), ()>,
    eval_outputs: ComponentMetaEvalOutputs,
    projectable_owner_local_roots: BTreeSet<String>,
    // Owner-local roots that project to a NON-EMPTY prepared surface. The
    // cold resolver gates the owner-local
    // authority entry on a boolean ("does this root have a surface?") via
    // `owner_local_macro_root_has_surface` (covering `DefineExpose` alongside
    // the other macro kinds); the published props/emits/slots/exposed
    // surface itself is owned by the typeinfo path. This set mirrors that
    // gate: a root present here returns `true`.
    owner_local_roots_with_surface: BTreeSet<String>,
}

impl crate::resolver_core::DeclarationMetadataResolver for TestHost {
    fn resolve_export_target(
        &self,
        _dep_canonical: &str,
        _dep_owner: TopLevelOwnerId,
        _requested_name: &str,
    ) -> Option<ResolvedExportTarget> {
        None
    }

    fn get_export_span_follow_reexports(
        &self,
        _dep_canonical: &str,
        _requested_name: &str,
    ) -> Option<Span> {
        None
    }

    fn type_declaration_id(
        &self,
        _canonical_source: &str,
        _owner: TopLevelOwnerId,
        _resolved_name: &str,
    ) -> Option<DeclarationId> {
        None
    }

    fn resolve_type_dependency_canonical(
        &self,
        _from_canonical: &str,
        _import_source: &str,
    ) -> Option<String> {
        None
    }
}

impl ComponentMetaResolverHost for TestHost {
    type Snapshot = TestSnapshot;
    type EvalContext = ();

    fn snapshot_imports<'a>(&self, snapshot: &'a Self::Snapshot) -> &'a [AnalyzedImport] {
        &snapshot.imports
    }

    fn snapshot_macros<'a>(&self, snapshot: &'a Self::Snapshot) -> &'a [AnalyzedMacro] {
        &snapshot.macros
    }

    fn snapshot_macro_type_deps<'a>(
        &self,
        snapshot: &'a Self::Snapshot,
    ) -> &'a [verter_session_query::analysis::types::MacroTypeDep] {
        &snapshot.macro_type_deps
    }

    fn build_eval_outputs(
        &self,
        _owner_canonical: &str,
        _snapshot: &Self::Snapshot,
        _eval_context: Option<&Self::EvalContext>,
        _purpose: ComponentMetaResolutionPurpose,
    ) -> ComponentMetaEvalOutputs {
        self.eval_outputs.clone()
    }

    fn projectable_owner_local_macro_roots(
        &self,
        _owner_canonical: &str,
        mac: &AnalyzedMacro,
    ) -> Vec<String> {
        self.projectable_owner_local_roots
            .iter()
            .filter(|root_name| mac.type_references.iter().any(|name| name == *root_name))
            .cloned()
            .collect()
    }

    fn owner_local_macro_root_has_surface(
        &self,
        _owner_canonical: &str,
        _owner: verter_type_expr::TopLevelOwnerId,
        root_name: &str,
        _macro_kind: AnalyzedMacroKind,
    ) -> bool {
        self.owner_local_roots_with_surface.contains(root_name)
    }

    fn resolve_native_props(
        &self,
        _owner_canonical: &str,
        import_source: &str,
        exported_name: &str,
        _tracked_deps: &mut BTreeSet<String>,
        _resolution_deps: &mut BTreeSet<String>,
        _cache: &mut NativePropProjectionCache,
    ) -> Option<Vec<ResolvedNativeProp>> {
        self.native_prop_sources
            .get(&(import_source.to_string(), exported_name.to_string()))
            .map(|_| Vec::new())
    }

    fn resolve_jsdoc_block(
        &self,
        _canonical_source: &str,
        _span: Span,
        _expanded: bool,
        _tracked_deps: &mut BTreeSet<String>,
    ) -> Option<ResolvedJsdocBlock> {
        None
    }

    fn workspace_is_package_backed(&self, canonical_id: &str) -> bool {
        canonical_id.contains("/node_modules/")
    }

    fn sync_transitive_macro_type_dependencies(
        &self,
        _canonical_id: &str,
        _tracked_deps: &BTreeSet<String>,
    ) {
    }

    fn current_dependency_fact_versions(
        &self,
        _canonical: &str,
        _tracked_deps: &BTreeSet<String>,
    ) -> Vec<FactVersionRef> {
        Vec::new()
    }
}

struct CombinedSurfaceTestHost {
    imported_surface_calls: std::cell::Cell<usize>,
    eval_outputs: ComponentMetaEvalOutputs,
}

impl crate::resolver_core::DeclarationMetadataResolver for CombinedSurfaceTestHost {
    fn resolve_export_target(
        &self,
        _dep_canonical: &str,
        _dep_owner: TopLevelOwnerId,
        _requested_name: &str,
    ) -> Option<ResolvedExportTarget> {
        None
    }

    fn get_export_span_follow_reexports(
        &self,
        _dep_canonical: &str,
        _requested_name: &str,
    ) -> Option<Span> {
        None
    }

    fn type_declaration_id(
        &self,
        _canonical_source: &str,
        _owner: TopLevelOwnerId,
        _resolved_name: &str,
    ) -> Option<DeclarationId> {
        None
    }

    fn resolve_type_dependency_canonical(
        &self,
        _from_canonical: &str,
        _import_source: &str,
    ) -> Option<String> {
        Some("/dep.ts".to_string())
    }
}

impl ComponentMetaResolverHost for CombinedSurfaceTestHost {
    type Snapshot = TestSnapshot;
    type EvalContext = ();

    fn resolve_type_declaration(
        &self,
        _dep_canonical: &str,
        _owner: TopLevelOwnerId,
        _requested_name: &str,
    ) -> ResolvedTypeDeclaration {
        panic!("resolve_component_meta_parts should use the combined imported-macro surface path");
    }

    fn snapshot_imports<'a>(&self, snapshot: &'a Self::Snapshot) -> &'a [AnalyzedImport] {
        &snapshot.imports
    }

    fn snapshot_macros<'a>(&self, snapshot: &'a Self::Snapshot) -> &'a [AnalyzedMacro] {
        &snapshot.macros
    }

    fn snapshot_macro_type_deps<'a>(
        &self,
        snapshot: &'a Self::Snapshot,
    ) -> &'a [verter_session_query::analysis::types::MacroTypeDep] {
        &snapshot.macro_type_deps
    }

    fn build_eval_outputs(
        &self,
        _owner_canonical: &str,
        _snapshot: &Self::Snapshot,
        _eval_context: Option<&Self::EvalContext>,
        _purpose: ComponentMetaResolutionPurpose,
    ) -> ComponentMetaEvalOutputs {
        self.eval_outputs.clone()
    }

    fn resolve_native_props(
        &self,
        _owner_canonical: &str,
        _import_source: &str,
        _exported_name: &str,
        _tracked_deps: &mut BTreeSet<String>,
        _resolution_deps: &mut BTreeSet<String>,
        _cache: &mut NativePropProjectionCache,
    ) -> Option<Vec<ResolvedNativeProp>> {
        panic!(
            "resolve_component_meta_parts should not separately ask for imported macro elements"
        );
    }

    fn resolve_imported_macro_surface(
        &self,
        _owner_canonical: &str,
        _import_source: &str,
        exported_name: &str,
        _tracked_deps: &mut BTreeSet<String>,
        _resolution_deps: &mut BTreeSet<String>,
        _cache: &mut NativePropProjectionCache,
    ) -> Option<ResolvedImportedMacroSurface> {
        self.imported_surface_calls
            .set(self.imported_surface_calls.get() + 1);
        Some(ResolvedImportedMacroSurface {
            declaration: ResolvedTypeDeclaration {
                requested_name: exported_name.to_string(),
                declaration_id: None,
                resolved_name: "Props".to_string(),
                canonical_source: "/dep.ts".to_string(),
                owner: TopLevelOwnerId::ordinary_file(),
                span: Span::new(0, 29),
                kind:
                    verter_session_query::declarations::metadata::ResolvedDeclarationKind::Interface,
                text: Some("export interface Props { label: string }".to_string()),
            },
            native_props: vec![crate::resolver_core::ResolvedNativeProp {
                name: "secret".to_string(),
                is_optional: true,
                type_annotation: Some("boolean".to_string()),
                visibility: verter_type_expr::MemberVisibility::Private,
                span: Span::default(),
            }],
        })
    }

    fn resolve_jsdoc_block(
        &self,
        _canonical_source: &str,
        _span: Span,
        _expanded: bool,
        _tracked_deps: &mut BTreeSet<String>,
    ) -> Option<ResolvedJsdocBlock> {
        None
    }

    fn workspace_is_package_backed(&self, canonical_id: &str) -> bool {
        canonical_id.contains("/node_modules/")
    }

    fn sync_transitive_macro_type_dependencies(
        &self,
        _canonical_id: &str,
        _tracked_deps: &BTreeSet<String>,
    ) {
    }

    fn current_dependency_fact_versions(
        &self,
        _canonical: &str,
        _tracked_deps: &BTreeSet<String>,
    ) -> Vec<FactVersionRef> {
        Vec::new()
    }
}

#[test]
fn resolve_component_meta_parts_prefers_combined_imported_macro_surface() {
    let host = CombinedSurfaceTestHost {
        imported_surface_calls: std::cell::Cell::new(0),
        eval_outputs: ComponentMetaEvalOutputs::default(),
    };
    let snapshot = TestSnapshot {
        imports: vec![AnalyzedImport {
            owner: TopLevelOwnerId::instance(0),
            source: "./dep".to_string(),
            is_type_only: true,
            bindings: vec![AnalyzedImportBinding {
                name: "Props".to_string(),
                kind: ImportBindingKind::Named,
                imported_name: Some("Props".to_string()),
                is_type_only: true,
                vue_api: None,
                span: Span::new(0, 5),
            }],
            span: Span::new(0, 26),
            resolved_canonical_id: Some("/dep.ts".to_string()),
        }],
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["Props".to_string()],
            binding_name: None,
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: Vec::new(),
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, 20),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            macro_index: 0,
            import_source: "./dep".to_string(),
            type_name: "Props".to_string(),
            macro_kind: AnalyzedMacroKind::DefineProps,
            macro_span: Span::new(0, 20),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );

    assert_eq!(
        host.imported_surface_calls.get(),
        1,
        "expanded imported-macro resolution should use the combined surface path exactly once",
    );
    assert_eq!(resolved.resolved_macros.len(), 1);
    // The combined imported-macro surface feeds `native_props` (the
    // class-member visibility carrier) DIRECTLY from the resolution payload
    // (`ResolvedImportedMacroSurface.native_props`) — the cold resolver plumbs the
    // CARRIED rows through without re-projecting them from the elements
    // DTO. The mock's two carriers deliberately DIVERGE (`elements` holds
    // only the public `label` prop; `native_props` holds only the private
    // `secret` row), so this discriminates the sourcing: a regression that
    // re-derived `native_props` from `elements` would publish
    // `label`/Public here and FAIL. The published props surface is owned by
    // the typeinfo path and is not carried on `ResolvedMacroMeta`.
    let native = &resolved.resolved_macros[0].native_props;
    assert_eq!(
        native.len(),
        1,
        "exactly the carried native row must come through: {:?}",
        native.iter().map(|p| p.name.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(native[0].name, "secret");
    assert_eq!(
        native[0].visibility,
        verter_type_expr::MemberVisibility::Private,
        "the carried row's visibility must survive verbatim"
    );
    assert!(native[0].is_optional);
    assert_eq!(native[0].type_annotation.as_deref(), Some("boolean"));
    assert_eq!(native[0].span, Span::default());
    assert!(
        !native.iter().any(|p| p.name == "label"),
        "native_props must NOT contain the elements-DTO prop `label` — its \
         presence would mean the rows were re-derived from `elements` \
         instead of the carried `resolution.native_props`"
    );
    assert_eq!(
        resolved.resolved_macros[0].declaration.canonical_source, "/dep.ts",
        "combined imported-macro resolution should still preserve declaration ownership",
    );
}

#[test]
fn resolve_component_meta_parts_fallthrough_reuses_combined_imported_macro_surface() {
    let host = CombinedSurfaceTestHost {
        imported_surface_calls: std::cell::Cell::new(0),
        eval_outputs: ComponentMetaEvalOutputs::default(),
    };
    let snapshot = TestSnapshot {
        imports: vec![AnalyzedImport {
            owner: TopLevelOwnerId::instance(0),
            source: "./dep".to_string(),
            is_type_only: true,
            bindings: vec![AnalyzedImportBinding {
                name: "Emits".to_string(),
                kind: ImportBindingKind::Named,
                imported_name: Some("Emits".to_string()),
                is_type_only: true,
                vue_api: None,
                span: Span::new(0, 5),
            }],
            span: Span::new(0, 26),
            resolved_canonical_id: Some("/dep.ts".to_string()),
        }],
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineEmits,
            is_type_based: true,
            type_references: vec!["Emits".to_string()],
            binding_name: Some("emit".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: Vec::new(),
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, 20),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            macro_index: 0,
            import_source: "./dep".to_string(),
            type_name: "Emits".to_string(),
            macro_kind: AnalyzedMacroKind::DefineEmits,
            macro_span: Span::new(0, 20),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Fallthrough,
    );

    assert_eq!(
        host.imported_surface_calls.get(),
        1,
        "fallthrough imported-macro resolution should still use the combined surface path",
    );
    assert_eq!(resolved.resolved_macros.len(), 1);
    assert_eq!(
        resolved.resolved_macros[0].macro_kind,
        AnalyzedMacroKind::DefineEmits
    );
    assert_eq!(resolved.resolved_macros[0].type_name, "Emits");
    assert_eq!(
        resolved.resolved_macros[0].declaration.canonical_source, "",
        "fallthrough should still skip declaration ownership materialization",
    );
}

#[test]
fn resolve_component_meta_parts_fallthrough_skips_imported_define_emits_when_eval_shape_exists() {
    let host = CombinedSurfaceTestHost {
        imported_surface_calls: std::cell::Cell::new(0),
        eval_outputs: ComponentMetaEvalOutputs {
            evaluated_types: Some(
                verter_session_query::analysis::type_expand::ExpandedComponentTypes {
                    props: Vec::new(),
                    define_props: Vec::new(),
                    define_emits: vec![
                        verter_session_query::analysis::type_expand::ExpandedMacroObjectShape {
                            macro_index: 0,
                            result: verter_session_query::analysis::type_expand::ExpansionResult::exact_symbolic(
                                verter_session_query::analysis::type_expand::ExpandedObjectShape {
                                    domain_guarantee: None,
                                    properties: vec![
                                        verter_session_query::analysis::type_expand::ExpandedProperty {
                                            name: "save".to_string(),
                                            ty: verter_type_expr::facts::SourcePosition::Present(verter_type_expr::facts::SemanticTypeSource::Synthesized(
                                                verter_type_expr::facts::ResolvedLocalShape::Tuple(
                                                    verter_type_expr::facts::TuplePayloadFact {
                                                        readonly: false,
                                                        elements: From::from(vec![
                                                            verter_type_expr::facts::TupleElementFact {
                                                                label: Some("value".to_string()),
                                                                optional: false,
                                                                rest: false,
                                                                ty: verter_type_expr::facts::FactOrLocator::Leaf(
                                                                    verter_type_expr::facts::LeafTypeFact::Primitive(
                                                                        verter_type_expr::PrimitiveName::String,
                                                                    ),
                                                                ),
                                                            },
                                                        ]),
                                                    },
                                                ),
                                            )),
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
                },
            ),
            tracked_dependencies: BTreeSet::new(),
            surface_identities: None,
        },
    };
    let snapshot = TestSnapshot {
        imports: vec![AnalyzedImport {
            owner: TopLevelOwnerId::instance(0),
            source: "./dep".to_string(),
            is_type_only: true,
            bindings: vec![AnalyzedImportBinding {
                name: "Emits".to_string(),
                kind: ImportBindingKind::Named,
                imported_name: Some("Emits".to_string()),
                is_type_only: true,
                vue_api: None,
                span: Span::new(0, 5),
            }],
            span: Span::new(0, 26),
            resolved_canonical_id: Some("/dep.ts".to_string()),
        }],
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineEmits,
            is_type_based: true,
            type_references: vec!["Emits".to_string()],
            binding_name: Some("emit".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: Vec::new(),
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, 20),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            macro_index: 0,
            import_source: "./dep".to_string(),
            type_name: "Emits".to_string(),
            macro_kind: AnalyzedMacroKind::DefineEmits,
            macro_span: Span::new(0, 20),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Fallthrough,
    );

    assert_eq!(
        host.imported_surface_calls.get(),
        0,
        "fallthrough should keep type-based imported defineEmits on the evaluated shape path when that shape is already authoritative",
    );
    assert!(
        resolved
            .resolved_macros
            .iter()
            .all(|entry| entry.type_name != "Emits"),
        "fallthrough should not materialize an imported defineEmits surface when evaluated_types already provide the declared events"
    );
    let evaluated = resolved
        .evaluated_types
        .as_ref()
        .expect("the authoritative evaluated defineEmits shape should be preserved");
    assert_eq!(
        evaluated.define_emits.len(),
        1,
        "the evaluated defineEmits shape should still drive downstream extraction",
    );
}

#[test]
fn resolve_component_meta_parts_fallthrough_skips_imported_define_emits_for_local_wrapper_root() {
    let source = r#"
import type { RootEmits } from './dep'

interface Emits extends RootEmits {}

defineEmits<Emits>()
"#;
    let host = CombinedSurfaceTestHost {
        imported_surface_calls: std::cell::Cell::new(0),
        eval_outputs: ComponentMetaEvalOutputs::default(),
    };
    let snapshot = TestSnapshot {
        imports: vec![AnalyzedImport {
            owner: TopLevelOwnerId::instance(0),
            source: "./dep".to_string(),
            is_type_only: true,
            bindings: vec![AnalyzedImportBinding {
                name: "RootEmits".to_string(),
                kind: ImportBindingKind::Named,
                imported_name: Some("RootEmits".to_string()),
                is_type_only: true,
                vue_api: None,
                span: Span::new(0, 9),
            }],
            span: Span::new(0, 34),
            resolved_canonical_id: Some("/dep.ts".to_string()),
        }],
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineEmits,
            is_type_based: true,
            type_references: vec!["Emits".to_string()],
            binding_name: Some("emit".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![ResolvedLocalType {
                owner: TopLevelOwnerId::instance(0),
                name: "Emits".to_string(),
                expanded: "interface Emits extends RootEmits {}".to_string(),
                shape: local_ref_shape("Emits"),
                span: Span::new(0, source.len() as u32),
            }],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, source.len() as u32),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            macro_index: 0,
            import_source: "./dep".to_string(),
            type_name: "RootEmits".to_string(),
            macro_kind: AnalyzedMacroKind::DefineEmits,
            macro_span: Span::new(0, source.len() as u32),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Fallthrough,
    );

    assert_eq!(
        host.imported_surface_calls.get(),
        0,
        "fallthrough should leave transitive imported defineEmits deps lazy when an owner-local wrapper root will drive object-shape projection later",
    );
    assert!(
        resolved
            .resolved_macros
            .iter()
            .all(|entry| entry.type_name != "RootEmits"),
        "fallthrough should keep the imported defineEmits root off resolved_macros when the owner-local wrapper is the requested route",
    );
}

#[test]
fn local_resolved_macro_types_push_authoritative_owner_local_entry() {
    // An owner-local emit root that projects to a non-empty surface produces
    // an authoritative `ResolvedMacroMeta` entry (the cold resolver's
    // contract). The published emit payload itself is NOT carried on
    // `ResolvedMacroMeta` — it is owned by the typeinfo
    // macro-surface path (covered in `typeinfo_tests::vue_adapter`); this
    // test pins the entry identity + authority the materialiser gates on.
    let host = TestHost {
        native_prop_sources: BTreeMap::new(),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::from(["AccordionEmits".to_string()]),
        owner_local_roots_with_surface: BTreeSet::from(["AccordionEmits".to_string()]),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro { edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineEmits,
            is_type_based: true,
            type_references: vec!["AccordionEmits".to_string()],
            binding_name: Some("emit".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![ResolvedLocalType {
                owner: TopLevelOwnerId::instance(0),
                name: "AccordionEmits".to_string(),
                expanded:
                    "{ 'update:modelValue': [value: (T extends 'single' ? string : string[]) | undefined] }"
                        .to_string(),
                shape: local_ref_shape("AccordionEmits"),
                span: Span::new(0, 1),
            }],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, 1),
        }],
        macro_type_deps: Vec::new(),
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/Accordion.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );

    assert_eq!(resolved.resolved_macros.len(), 1);
    assert_eq!(resolved.resolved_macros[0].macro_index, 0);
    assert_eq!(
        resolved.resolved_macros[0].macro_kind,
        AnalyzedMacroKind::DefineEmits
    );
    assert_eq!(resolved.resolved_macros[0].type_name, "AccordionEmits");
    assert_eq!(
        resolved.resolved_macros[0].declaration.resolved_name,
        "AccordionEmits"
    );
    // Discriminator: the owner-local entry is authoritative. If
    // `owner_local_macro_root_has_surface` returned false (root absent from
    // `owner_local_roots_with_surface`), no entry would be pushed.
    assert!(resolved.resolved_macros[0].surface_is_authoritative);
}

#[test]
fn projectable_local_emit_roots_fill_resolved_macros_without_resolved_local_types() {
    let host = TestHost {
        native_prop_sources: BTreeMap::new(),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::from(["AppEmits".to_string()]),
        owner_local_roots_with_surface: BTreeSet::from(["AppEmits".to_string()]),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineEmits,
            is_type_based: true,
            type_references: vec!["AppEmits".to_string()],
            binding_name: Some("emit".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: Vec::new(),
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, 1),
        }],
        macro_type_deps: Vec::new(),
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );

    assert_eq!(resolved.resolved_macros.len(), 1);
    assert_eq!(resolved.resolved_macros[0].type_name, "AppEmits");
    assert_eq!(
        resolved.resolved_macros[0].macro_kind,
        AnalyzedMacroKind::DefineEmits
    );
    assert!(resolved.resolved_macros[0].surface_is_authoritative);
}

#[test]
fn local_resolved_slot_types_push_authoritative_owner_local_entry() {
    // An owner-local slot root that projects to a non-empty surface produces
    // an authoritative `ResolvedMacroMeta` entry. The slot binding
    // type-resolution (e.g. `Pick<X,'day'>` → leaf `Date`) is owned by the
    // typeinfo macro-surface path and characterized in
    // `typeinfo_tests::vue_adapter::define_slots_normalizer_extracts_pick_bindings`;
    // here we pin the cold resolver's entry-identity contract only.
    let source = r#"
interface CalendarCellTriggerProps {
  day: Date
  month: number
}

interface CalendarSlots {
  day?: (props: Pick<CalendarCellTriggerProps, 'day'>) => any
}

defineSlots<CalendarSlots>()
"#;
    let host = TestHost {
        native_prop_sources: BTreeMap::new(),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::from(["CalendarSlots".to_string()]),
        owner_local_roots_with_surface: BTreeSet::from(["CalendarSlots".to_string()]),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineSlots,
            is_type_based: true,
            type_references: vec!["CalendarSlots".to_string()],
            binding_name: None,
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![ResolvedLocalType {
                owner: TopLevelOwnerId::instance(0),
                name: "CalendarSlots".to_string(),
                expanded: "{ day?: (props: { day: Date }) => any }".to_string(),
                shape: local_ref_shape("CalendarSlots"),
                span: Span::new(0, source.len() as u32),
            }],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, source.len() as u32),
        }],
        macro_type_deps: Vec::new(),
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );

    assert_eq!(resolved.resolved_macros.len(), 1);
    assert_eq!(resolved.resolved_macros[0].type_name, "CalendarSlots");
    assert_eq!(
        resolved.resolved_macros[0].macro_kind,
        AnalyzedMacroKind::DefineSlots
    );
    assert!(resolved.resolved_macros[0].surface_is_authoritative);
}

#[test]
fn resolve_component_meta_parts_does_not_preseed_transitive_imported_macro_deps() {
    let source = r#"
type Props = {
  item?: LocalItem
}

type LocalItem = {
  label?: string
}
"#;
    let mut native_prop_sources = BTreeMap::new();
    native_prop_sources.insert(("./types".to_string(), "ImportedBase".to_string()), ());
    native_prop_sources.insert(("./types".to_string(), "ImportedKeys".to_string()), ());
    let host = TestHost {
        native_prop_sources,
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::new(),
        owner_local_roots_with_surface: BTreeSet::new(),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["Props".to_string()],
            binding_name: Some("props".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![ResolvedLocalType {
                owner: TopLevelOwnerId::instance(0),
                name: "Props".to_string(),
                expanded: "{ item?: LocalItem }".to_string(),
                shape: local_ref_shape("Props"),
                span: Span::new(0, source.len() as u32),
            }],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, source.len() as u32),
        }],
        macro_type_deps: vec![
            verter_session_query::analysis::types::MacroTypeDep {
                type_name: "ImportedBase".to_string(),
                import_source: "./types".to_string(),
                macro_kind: AnalyzedMacroKind::DefineProps,
                macro_index: 0,
                macro_span: Span::new(0, source.len() as u32),
                usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
            },
            verter_session_query::analysis::types::MacroTypeDep {
                type_name: "ImportedKeys".to_string(),
                import_source: "./types".to_string(),
                macro_kind: AnalyzedMacroKind::DefineProps,
                macro_index: 0,
                macro_span: Span::new(0, source.len() as u32),
                usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
            },
        ],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );
    let registry_names: Vec<&str> = resolved
        .resolved_type_registry
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();

    assert_eq!(
        registry_names,
        vec!["Props"],
        "transitive imported macro deps should stay out of the initial registry seed; later append can publish only what the owner surface actually requests"
    );
}

#[test]
fn resolve_component_meta_parts_skips_transitive_imported_macro_resolution_when_eval_surface_is_authoritative(
) {
    // `authoritative_resolved_local` is now
    // `projectable_owner_local`; configuring `Props` as a
    // projectable owner-local root makes the transitive
    // imported `ImportedBase` dep suppressible alongside the
    // eval-surface authority signal.
    let source = r#"
type Props = Pick<ImportedBase, 'href'>
"#;
    let host = TestHost {
        native_prop_sources: BTreeMap::from([(
            ("./types".to_string(), "ImportedBase".to_string()),
            (),
        )]),
        eval_outputs: ComponentMetaEvalOutputs {
            evaluated_types: Some(verter_session_query::analysis::type_expand::ExpandedComponentTypes {
                define_props: vec![
                    verter_session_query::analysis::type_expand::ExpandedMacroProps {
                        macro_index: 0,
                        result: verter_session_query::analysis::type_expand::ExpansionResult::exact_symbolic(
                            verter_session_query::analysis::type_expand::ExpandedObjectShape {
                                domain_guarantee: None,
                                properties: vec![
                                    verter_session_query::analysis::type_expand::ExpandedProperty {
                                        name: "href".to_string(),
                                        ty: verter_type_expr::facts::SourcePosition::Present(
                                            verter_type_expr::facts::SemanticTypeSource::Closed(
                                                verter_type_expr::facts::ClosedTypeFact::Leaf(
                                                    verter_type_expr::facts::LeafTypeFact::Primitive(
                                                        PrimitiveName::String,
                                                    ),
                                                ),
                                            ),
                                        ),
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
                ..Default::default()
}),
            tracked_dependencies: BTreeSet::new(),
            surface_identities: None,
        },
        projectable_owner_local_roots: BTreeSet::from(["Props".to_string()]),
        owner_local_roots_with_surface: BTreeSet::from(["Props".to_string()]),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["Props".to_string()],
            binding_name: Some("props".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![ResolvedLocalType {
                owner: TopLevelOwnerId::instance(0),
                name: "Props".to_string(),
                expanded: "{ href?: string }".to_string(),
                shape: local_ref_shape("Props"),
                span: Span::new(0, source.len() as u32),
            }],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, source.len() as u32),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            type_name: "ImportedBase".to_string(),
            import_source: "./types".to_string(),
            macro_kind: AnalyzedMacroKind::DefineProps,
            macro_index: 0,
            macro_span: Span::new(0, source.len() as u32),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );

    assert!(
        resolved
            .resolved_macros
            .iter()
            .all(|entry| entry.type_name != "ImportedBase"),
        "authoritative owner-evaluated surfaces should keep transitive imported macro deps off resolved_macros: {:?}",
        resolved
            .resolved_macros
            .iter()
            .map(|entry| entry.type_name.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn resolve_component_meta_parts_skips_transitive_imported_macro_resolution_when_raw_surface_is_authoritative(
) {
    // `authoritative_resolved_local` is now
    // `projectable_owner_local`; configuring `Props` as a
    // projectable owner-local root makes the owner-local
    // surface authoritative and suppresses the transitive
    // imported `ImportedBase` dep.
    let source = r#"
type Props = Pick<ImportedBase, 'href'>
"#;
    let host = TestHost {
        native_prop_sources: BTreeMap::from([(
            ("./types".to_string(), "ImportedBase".to_string()),
            (),
        )]),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::from(["Props".to_string()]),
        owner_local_roots_with_surface: BTreeSet::from(["Props".to_string()]),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["Props".to_string()],
            binding_name: Some("props".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: vec![verter_session_query::analysis::types::AnalyzedPropField {
                name: "href".to_string(),
                is_optional: true,
                span: Span::new(0, 0),
                type_annotation: Some("string".to_string()),
                payload: Some(verter_type_expr::locators::MacroPayloadLocator {
                    anchor: verter_type_expr::locators::AuthoredAnchor {
                        canonical_id: verter_type_expr::OwnedStr::from("/test.ts"),
                        owner: TopLevelOwnerId::instance(0),
                        symbol: verter_type_expr::OwnedStr::from("default"),
                        space: verter_type_expr::locators::LocatorSymbolSpace::Value,
                    },
                    macro_index: 0,
                    payload: verter_type_expr::locators::MacroPayloadPosition::Field {
                        field_index: 0,
                    },
                }),
                type_expr_scope: Some(verter_type_expr::TypeExprScope::new("/test.ts")),
                description: None,
                tags: Vec::new(),
                resolution_source:
                    verter_session_query::analysis::types::TypeResolutionSource::Rust,
                resolution_error: None,
                declared_in_macro_type_arg: false,
                constructor_bindings: Vec::new(),
            }],
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![ResolvedLocalType {
                owner: TopLevelOwnerId::instance(0),
                name: "Props".to_string(),
                expanded: "{ href?: string }".to_string(),
                shape: local_ref_shape("Props"),
                span: Span::new(0, source.len() as u32),
            }],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, source.len() as u32),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            type_name: "ImportedBase".to_string(),
            import_source: "./types".to_string(),
            macro_kind: AnalyzedMacroKind::DefineProps,
            macro_index: 0,
            macro_span: Span::new(0, source.len() as u32),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );

    assert!(
        resolved
            .resolved_macros
            .iter()
            .all(|entry| entry.type_name != "ImportedBase"),
        "authoritative owner-local raw fields should keep transitive imported macro deps off resolved_macros: {:?}",
        resolved
            .resolved_macros
            .iter()
            .map(|entry| entry.type_name.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn resolve_component_meta_parts_skips_transitive_imported_macro_resolution_when_resolved_local_surface_is_authoritative(
) {
    // `authoritative_resolved_local` is now
    // `projectable_owner_local`; configuring `Props` as a
    // projectable owner-local root drives the suppression.
    let source = r#"
type Props = {
  href?: ImportedBase['href']
}
"#;
    let host = TestHost {
        native_prop_sources: BTreeMap::from([(
            ("./types".to_string(), "ImportedBase".to_string()),
            (),
        )]),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::from(["Props".to_string()]),
        owner_local_roots_with_surface: BTreeSet::from(["Props".to_string()]),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["Props".to_string()],
            binding_name: Some("props".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![ResolvedLocalType {
                owner: TopLevelOwnerId::instance(0),
                name: "Props".to_string(),
                expanded: "{ href?: ImportedBase['href'] }".to_string(),
                shape: local_ref_shape("Props"),
                span: Span::new(0, source.len() as u32),
            }],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, source.len() as u32),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            type_name: "ImportedBase".to_string(),
            import_source: "./types".to_string(),
            macro_kind: AnalyzedMacroKind::DefineProps,
            macro_index: 0,
            macro_span: Span::new(0, source.len() as u32),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );

    assert!(
        resolved
            .resolved_macros
            .iter()
            .all(|entry| entry.type_name != "ImportedBase"),
        "authoritative resolved-local surfaces should keep transitive imported macro deps off resolved_macros: {:?}",
        resolved
            .resolved_macros
            .iter()
            .map(|entry| entry.type_name.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn resolve_component_meta_parts_skips_direct_imported_macro_resolution_when_resolved_local_surface_is_authoritative(
) {
    // `authoritative_resolved_local` is now
    // `projectable_owner_local`. The macro's
    // `type_references = ["Props", "ImportedBase"]` lists
    // ImportedBase as an indirect reference (used inside
    // `Props`'s body). Configuring `Props` as the projectable
    // root makes the owner-local surface authoritative, which
    // suppresses the indirect ImportedBase dep.
    let source = r#"
type Props = {
  tooltip?: ImportedBase
}
"#;
    let host = TestHost {
        native_prop_sources: BTreeMap::from([(
            ("./types".to_string(), "ImportedBase".to_string()),
            (),
        )]),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::from(["Props".to_string()]),
        owner_local_roots_with_surface: BTreeSet::from(["Props".to_string()]),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["Props".to_string(), "ImportedBase".to_string()],
            binding_name: Some("props".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![ResolvedLocalType {
                owner: TopLevelOwnerId::instance(0),
                name: "Props".to_string(),
                expanded: "{ tooltip?: ImportedBase }".to_string(),
                shape: local_ref_shape("Props"),
                span: Span::new(0, source.len() as u32),
            }],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, source.len() as u32),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            type_name: "ImportedBase".to_string(),
            import_source: "./types".to_string(),
            macro_kind: AnalyzedMacroKind::DefineProps,
            macro_index: 0,
            macro_span: Span::new(0, source.len() as u32),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );

    assert!(
        resolved
            .resolved_macros
            .iter()
            .all(|entry| entry.type_name != "ImportedBase"),
        "authoritative resolved-local surfaces should keep nested direct imported macro deps off resolved_macros: {:?}",
        resolved
            .resolved_macros
            .iter()
            .map(|entry| entry.type_name.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn resolve_component_meta_parts_skips_direct_imported_macro_resolution_when_local_wrapper_type_expr_is_available(
) {
    // `authoritative_resolved_local` is now
    // `projectable_owner_local`; configuring `Props` as a
    // projectable owner-local root drives the suppression of
    // the indirect ImportedBase dep.
    let source = r#"
type Props = Omit<ImportedBase, 'hidden'>
"#;
    let host = TestHost {
        native_prop_sources: BTreeMap::from([(
            ("./types".to_string(), "ImportedBase".to_string()),
            (),
        )]),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::from(["Props".to_string()]),
        owner_local_roots_with_surface: BTreeSet::from(["Props".to_string()]),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["Props".to_string(), "ImportedBase".to_string()],
            binding_name: Some("props".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![ResolvedLocalType {
                owner: TopLevelOwnerId::instance(0),
                name: "Props".to_string(),
                expanded: "Omit<ImportedBase, 'hidden'>".to_string(),
                shape: local_ref_shape("Props"),
                span: Span::new(0, source.len() as u32),
            }],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, source.len() as u32),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            type_name: "ImportedBase".to_string(),
            import_source: "./types".to_string(),
            macro_kind: AnalyzedMacroKind::DefineProps,
            macro_index: 0,
            macro_span: Span::new(0, source.len() as u32),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );

    assert!(
        resolved
            .resolved_macros
            .iter()
            .all(|entry| entry.type_name != "ImportedBase"),
        "local wrapper type_expr should keep direct imported macro deps off resolved_macros: {:?}",
        resolved
            .resolved_macros
            .iter()
            .map(|entry| entry.type_name.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn resolve_component_meta_parts_skips_direct_imported_macro_resolution_when_owner_local_prepared_surface_is_available(
) {
    let source = r#"
type Props = Omit<ImportedBase, 'hidden'>
"#;
    let host = TestHost {
        native_prop_sources: BTreeMap::from([(
            ("./types".to_string(), "ImportedBase".to_string()),
            (),
        )]),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::from(["Props".to_string()]),
        // graph-only: precomputed owner-local
        // surface for `Props` (the prepared shape resolves
        // `Omit<ImportedBase, 'hidden'>` graph-natively in
        // production via `host.resolve_owner_local_macro_surface`;
        // the test seeds the result directly).
        owner_local_roots_with_surface: BTreeSet::from(["Props".to_string()]),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["Props".to_string(), "ImportedBase".to_string()],
            binding_name: Some("props".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![ResolvedLocalType {
                owner: TopLevelOwnerId::instance(0),
                name: "Props".to_string(),
                expanded: "{}".to_string(),
                shape: local_ref_shape("Props"),
                span: Span::new(0, source.len() as u32),
            }],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, source.len() as u32),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            type_name: "ImportedBase".to_string(),
            import_source: "./types".to_string(),
            macro_kind: AnalyzedMacroKind::DefineProps,
            macro_index: 0,
            macro_span: Span::new(0, source.len() as u32),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );

    assert!(
        resolved
            .resolved_macros
            .iter()
            .all(|entry| entry.type_name != "ImportedBase"),
        "prepared owner-local wrapper surfaces should keep direct imported macro deps off resolved_macros: {:?}",
        resolved
            .resolved_macros
            .iter()
            .map(|entry| entry.type_name.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn resolve_component_meta_parts_keeps_direct_imported_macro_root_seeded() {
    let host = TestHost {
        native_prop_sources: BTreeMap::from([(("./types".to_string(), "Props".to_string()), ())]),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::new(),
        owner_local_roots_with_surface: BTreeSet::new(),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["Props".to_string()],
            binding_name: Some("props".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: Vec::new(),
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, 1),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            type_name: "Props".to_string(),
            import_source: "./types".to_string(),
            macro_kind: AnalyzedMacroKind::DefineProps,
            macro_index: 0,
            macro_span: Span::new(0, 1),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );
    let registry_names: Vec<&str> = resolved
        .resolved_type_registry
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();

    assert_eq!(
        registry_names,
        vec!["Props"],
        "the direct imported macro root should still seed the initial registry"
    );
}

#[test]
fn resolve_component_meta_parts_seeds_imported_macro_root_when_graph_metadata_unknown() {
    // the prior assertion ("direct non-object
    // imported aliases stay out of the initial registry seed")
    // depended on the source-text reparse path: the
    // resolver derived `kind=TypeAlias` + body-text from the
    // host source-text reader, parsed the body, and skipped the
    // seed when the alias was non-object
    // (`string | VNode | (() => VNode)`).
    //
    // that source-text reparse path is gone. The
    // host returns whatever graph metadata the
    // `local_type_symbol_metadata` index carries; for an imported
    // alias with no metadata seeded, `kind` is `Unknown`. The
    // graph-only `should_seed_direct_macro_registry_entry` then
    // seeds the entry (kind != TypeAlias short-circuits the
    // body-text inspection).
    //
    // This is the architecturally correct contract under the
    // graph-only resolver: registry seeding is governed by the
    // direct-macro-reference predicate plus the graph-typed
    // declaration, NOT by a substring scan of the underlying
    // alias body.
    let host = TestHost {
        native_prop_sources: BTreeMap::from([(
            ("./types".to_string(), "StringOrVNode".to_string()),
            (),
        )]),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::new(),
        owner_local_roots_with_surface: BTreeSet::new(),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["StringOrVNode".to_string()],
            binding_name: Some("props".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: Vec::new(),
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, 1),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            type_name: "StringOrVNode".to_string(),
            import_source: "./types".to_string(),
            macro_kind: AnalyzedMacroKind::DefineProps,
            macro_index: 0,
            macro_span: Span::new(0, 1),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );
    let registry_names: Vec<&str> = resolved
        .resolved_type_registry
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(
        registry_names,
        vec!["StringOrVNode"],
        "graph-only registry seeding: imported macro root with non-empty surface seeds the registry regardless of underlying alias body"
    );
}

#[test]
fn resolve_component_meta_parts_keeps_non_root_local_helpers_off_resolved_macros() {
    // under the graph-only resolver only roots
    // the host's `projectable_owner_local_macro_roots` returns
    // are eligible for owner-local projection. The TestHost
    // models this by configuring `projectable_owner_local_roots`
    // to contain only `Props` (the direct macro reference) and
    // not `Helper` (the alias body's referent).
    let source = r#"
type Props = Helper

interface Helper {
  label?: string
}
"#;
    let host = TestHost {
        native_prop_sources: BTreeMap::new(),
        eval_outputs: ComponentMetaEvalOutputs::default(),
        projectable_owner_local_roots: BTreeSet::from(["Props".to_string()]),
        owner_local_roots_with_surface: BTreeSet::from(["Props".to_string()]),
    };
    let snapshot = TestSnapshot {
        imports: Vec::new(),
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineProps,
            is_type_based: true,
            type_references: vec!["Props".to_string()],
            binding_name: Some("props".to_string()),
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: vec![
                ResolvedLocalType {
                    owner: TopLevelOwnerId::instance(0),
                    name: "Props".to_string(),
                    expanded: "{ label?: string }".to_string(),
                    shape: local_ref_shape("Props"),
                    span: Span::new(0, "type Props = Helper".len() as u32),
                },
                ResolvedLocalType {
                    owner: TopLevelOwnerId::instance(0),
                    name: "Helper".to_string(),
                    expanded: "{ label?: string }".to_string(),
                    shape: local_ref_shape("Helper"),
                    span: Span::new(0, source.len() as u32),
                },
            ],
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(0, source.len() as u32),
        }],
        macro_type_deps: Vec::new(),
    };

    let resolved = resolve_component_meta_parts(
        &host,
        "/src/App.vue",
        &snapshot,
        true,
        None,
        ComponentMetaResolutionPurpose::Full,
    );
    let resolved_names: Vec<&str> = resolved
        .resolved_macros
        .iter()
        .map(|entry| entry.type_name.as_str())
        .collect();

    assert_eq!(
        resolved_names,
        vec!["Props"],
        "only the direct local macro root should project into resolved_macros; helper companions should stay lazy",
    );
}

/// A host whose every imported macro type resolves to a one-row surface,
/// recording the import source of each resolution it is asked for.
struct SlotHelperTestHost {
    surface_requests: std::cell::RefCell<Vec<String>>,
}

impl crate::resolver_core::DeclarationMetadataResolver for SlotHelperTestHost {
    fn resolve_export_target(
        &self,
        _dep_canonical: &str,
        _dep_owner: TopLevelOwnerId,
        _requested_name: &str,
    ) -> Option<ResolvedExportTarget> {
        None
    }

    fn get_export_span_follow_reexports(
        &self,
        _dep_canonical: &str,
        _requested_name: &str,
    ) -> Option<Span> {
        None
    }

    fn type_declaration_id(
        &self,
        _canonical_source: &str,
        _owner: TopLevelOwnerId,
        _resolved_name: &str,
    ) -> Option<DeclarationId> {
        None
    }

    fn resolve_type_dependency_canonical(
        &self,
        _from_canonical: &str,
        import_source: &str,
    ) -> Option<String> {
        Some(format!("/node_modules/{import_source}/index.d.ts"))
    }
}

impl ComponentMetaResolverHost for SlotHelperTestHost {
    type Snapshot = TestSnapshot;
    type EvalContext = ();

    fn snapshot_imports<'a>(&self, snapshot: &'a Self::Snapshot) -> &'a [AnalyzedImport] {
        &snapshot.imports
    }

    fn snapshot_macros<'a>(&self, snapshot: &'a Self::Snapshot) -> &'a [AnalyzedMacro] {
        &snapshot.macros
    }

    fn snapshot_macro_type_deps<'a>(
        &self,
        snapshot: &'a Self::Snapshot,
    ) -> &'a [verter_session_query::analysis::types::MacroTypeDep] {
        &snapshot.macro_type_deps
    }

    fn build_eval_outputs(
        &self,
        _owner_canonical: &str,
        _snapshot: &Self::Snapshot,
        _eval_context: Option<&Self::EvalContext>,
        _purpose: ComponentMetaResolutionPurpose,
    ) -> ComponentMetaEvalOutputs {
        ComponentMetaEvalOutputs::default()
    }

    fn resolve_native_props(
        &self,
        _owner_canonical: &str,
        _import_source: &str,
        _exported_name: &str,
        _tracked_deps: &mut BTreeSet<String>,
        _resolution_deps: &mut BTreeSet<String>,
        _cache: &mut NativePropProjectionCache,
    ) -> Option<Vec<ResolvedNativeProp>> {
        None
    }

    fn resolve_imported_macro_surface(
        &self,
        _owner_canonical: &str,
        import_source: &str,
        exported_name: &str,
        _tracked_deps: &mut BTreeSet<String>,
        _resolution_deps: &mut BTreeSet<String>,
        _cache: &mut NativePropProjectionCache,
    ) -> Option<ResolvedImportedMacroSurface> {
        self.surface_requests
            .borrow_mut()
            .push(import_source.to_string());
        Some(ResolvedImportedMacroSurface {
            declaration: ResolvedTypeDeclaration {
                requested_name: exported_name.to_string(),
                declaration_id: None,
                resolved_name: exported_name.to_string(),
                canonical_source: format!("/node_modules/{import_source}/index.d.ts"),
                owner: TopLevelOwnerId::ordinary_file(),
                span: Span::new(0, 40),
                kind:
                    verter_session_query::declarations::metadata::ResolvedDeclarationKind::Interface,
                text: Some("export interface Slot { header(): unknown }".to_string()),
            },
            native_props: vec![crate::resolver_core::ResolvedNativeProp {
                name: "header".to_string(),
                is_optional: false,
                type_annotation: Some("() => unknown".to_string()),
                visibility: verter_type_expr::MemberVisibility::Public,
                span: Span::default(),
            }],
        })
    }

    fn resolve_jsdoc_block(
        &self,
        _canonical_source: &str,
        _span: Span,
        _expanded: bool,
        _tracked_deps: &mut BTreeSet<String>,
    ) -> Option<ResolvedJsdocBlock> {
        None
    }

    fn workspace_is_package_backed(&self, canonical_id: &str) -> bool {
        canonical_id.contains("/node_modules/")
    }

    fn sync_transitive_macro_type_dependencies(
        &self,
        _canonical_id: &str,
        _tracked_deps: &BTreeSet<String>,
    ) {
    }

    fn current_dependency_fact_versions(
        &self,
        _canonical: &str,
        _tracked_deps: &BTreeSet<String>,
    ) -> Vec<FactVersionRef> {
        Vec::new()
    }
}

/// `import type { Slot } from "<import_source>"` + `defineSlots<Slot>()`.
fn define_slots_of_imported_slot(import_source: &str) -> TestSnapshot {
    TestSnapshot {
        imports: vec![AnalyzedImport {
            owner: TopLevelOwnerId::instance(0),
            source: import_source.to_string(),
            is_type_only: true,
            bindings: vec![AnalyzedImportBinding {
                name: "Slot".to_string(),
                kind: ImportBindingKind::Named,
                imported_name: Some("Slot".to_string()),
                is_type_only: true,
                vue_api: None,
                span: Span::new(0, 4),
            }],
            span: Span::new(0, 30),
            resolved_canonical_id: Some(format!("/node_modules/{import_source}/index.d.ts")),
        }],
        macros: vec![AnalyzedMacro {
            edit_anchors: Default::default(),
            owner: TopLevelOwnerId::instance(0),
            kind: AnalyzedMacroKind::DefineSlots,
            is_type_based: true,
            type_references: vec!["Slot".to_string()],
            binding_name: None,
            model_name: None,
            has_inherit_attrs_false: false,
            component_name: None,
            prop_fields: Vec::new(),
            emit_fields: Vec::new(),
            slot_fields: Vec::new(),
            default_keys: Vec::new(),
            default_values: Vec::new(),
            runtime_members_fully_enumerated: false,
            expose_fields: Vec::new(),
            resolved_local_types: Vec::new(),
            parsed_type_argument: None,
            parsed_type_argument_scope: None,
            span: Span::new(31, 50),
        }],
        macro_type_deps: vec![verter_session_query::analysis::types::MacroTypeDep {
            macro_index: 0,
            import_source: import_source.to_string(),
            type_name: "Slot".to_string(),
            macro_kind: AnalyzedMacroKind::DefineSlots,
            macro_span: Span::new(31, 50),
            usage: verter_session_query::analysis::types::MacroTypeDepUsage::Surface,
        }],
    }
}

/// The Vue runtime's own `Slot` helper named as a `defineSlots` type is not
/// resolved as an imported slots surface; the same name from any other
/// package is. The two components differ only in the import source.
#[test]
fn the_vue_slot_helper_is_not_resolved_as_a_slots_surface_but_a_same_named_type_is() {
    let resolve = |import_source: &str| {
        let host = SlotHelperTestHost {
            surface_requests: std::cell::RefCell::new(Vec::new()),
        };
        let resolved = resolve_component_meta_parts(
            &host,
            "/src/App.vue",
            &define_slots_of_imported_slot(import_source),
            true,
            None,
            ComponentMetaResolutionPurpose::Full,
        );
        let rows: Vec<Vec<String>> = resolved
            .resolved_macros
            .iter()
            .map(|entry| {
                assert_eq!(entry.type_name, "Slot");
                entry
                    .native_props
                    .iter()
                    .map(|row| row.name.clone())
                    .collect()
            })
            .collect();
        (host.surface_requests.into_inner(), rows)
    };

    let (requests, rows) = resolve("vue");
    assert!(
        requests.is_empty(),
        "the Vue `Slot` helper must not be resolved as a slots surface, got requests {requests:?}"
    );
    assert_eq!(
        rows,
        vec![Vec::<String>::new()],
        "the Vue `Slot` helper stays a bare entry with no surface rows"
    );

    let (requests, rows) = resolve("my-lib");
    assert_eq!(
        requests,
        vec!["my-lib".to_string()],
        "a `Slot` type from another package is resolved as the slots surface"
    );
    assert_eq!(
        rows,
        vec![vec!["header".to_string()]],
        "the other package's `Slot` surface rows are carried"
    );
}
