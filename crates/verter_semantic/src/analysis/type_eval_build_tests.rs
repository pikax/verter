use super::type_eval_build::{parse_and_build_env, parse_and_lower_parts};
use crate::analysis::type_eval_build::{
    expand_macro_types_impl_with_expander, FieldExpansionContext, FieldKind, LoweredFileParts,
    MacroExpansionScope,
};
use std::sync::Arc;
use verter_session_query::analysis::field_path::PathSegment;
use verter_session_query::analysis::type_expand::{ExpandedNormalizedExpr, ExpansionResult};
use verter_session_query::analysis::types::{
    AnalyzedEmitField, AnalyzedMacro, AnalyzedMacroKind, AnalyzedPropField, AnalyzedSlotField,
    AnalyzedSlotFieldBinding, TypeResolutionSource,
};
use verter_session_query::declarations::*;
use verter_type_expr::facts::{
    AuthoredReferenceArgLocator, AuthoredReferenceHeadFact, ClosedTypeFact, EnumPrimitiveDomain,
    EnumScalar, FunctionPartIdentity, FunctionReturnSource, FunctionSignatureFact,
    InferenceUnavailableReason, LeafTypeFact, ObjectMemberFact, ObjectShapeFact,
    SemanticExpressionSource, SemanticTypeSource, ValueAnnotationClass,
};
use verter_type_expr::locators::{
    AuthoredBodyLocator, FunctionReturnLocator, LocatorSymbolSpace, TypeBodyPathStep,
    TypeParamBoundPosition,
};
use verter_type_expr::*;

/// The fixture canonical `parse_and_build_env` anchors minted locators at.
const FIXTURE_CANONICAL: &str = "inline:parse-and-build-env";

/// The TRANSIENT lowered typed-IR view of `source` — the pre-fact-minting
/// parts the producer derives the stored facts/locators from.
fn lowered(source: &str) -> LoweredFileParts {
    parse_and_lower_parts(source)
}

fn svelte_runes_statement(source: &str) -> crate::analysis::type_eval_build::LoweredStatementParts {
    let allocator = oxc_allocator::Allocator::default();
    let parsed =
        verter_parser::oxc_parse::Parser::new(&allocator, source, oxc_span::SourceType::ts())
            .parse();
    assert!(!parsed.fatal_error, "fixture must parse: {source}");
    let statement = parsed.program.body.first().expect("one statement fixture");
    crate::analysis::type_eval_build::lower_svelte_runes_statement_parts(
        statement,
        source,
        &Default::default(),
    )
}

#[test]
fn owner_aware_eval_env_keeps_setup_and_module_locators_distinct() {
    use oxc_allocator::Allocator;
    use oxc_span::SourceType;
    use verter_parser::oxc_parse::Parser;
    use verter_session_query::analysis::top_level_owners::TopLevelOwnerTable;
    use verter_type_expr::{DeclBindingKey, TopLevelOwnerId};

    let source = r#"
interface Shared { module: string }
interface Shared { setup: number }
namespace Ns { export class C { value!: string } }
"#;
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
    assert!(!parsed.fatal_error, "fixture must parse");
    let module = TopLevelOwnerId::module(0);
    let instance = TopLevelOwnerId::instance(0);
    let owners = TopLevelOwnerTable::try_from_statement_owners(
        parsed.program.body.len(),
        [module, instance, instance],
    )
    .expect("validated owner table");
    let context = crate::analysis::type_eval_build::BuildEvalEnvContext::new("/src/App.vue");
    let env = crate::analysis::type_eval_build::build_eval_env_with_owners(
        &parsed.program,
        source,
        &context,
        &owners,
        &Default::default(),
    );

    let module_group = env
        .type_symbols
        .get(&DeclBindingKey::new(module, "Shared"))
        .expect("module Shared");
    let instance_group = env
        .type_symbols
        .get(&DeclBindingKey::new(instance, "Shared"))
        .expect("instance Shared");
    assert_eq!(module_group.contributors().len(), 1);
    assert_eq!(instance_group.contributors().len(), 1);
    assert_eq!(module_group.primary().body.anchor.owner, module);
    assert_eq!(instance_group.primary().body.anchor.owner, instance);
    assert_ne!(module_group.primary().body, instance_group.primary().body);

    let namespaced = DeclBindingKey::new(instance, "Ns.C");
    assert_eq!(
        env.type_symbols
            .get(&namespaced)
            .expect("Ns.C type")
            .primary()
            .body
            .anchor
            .owner,
        instance
    );
    assert!(env.value_symbols.contains_key(&namespaced));
}

#[test]
fn jsdoc_typedef_bodies_lower_by_exact_owner_qualified_comment() {
    use crate::analysis::decl_headers::build_decl_header_index_with_owners;
    use oxc_allocator::Allocator;
    use oxc_span::SourceType;
    use verter_parser::oxc_parse::Parser;
    use verter_session_query::analysis::top_level_owners::TopLevelOwnerTable;
    use verter_type_expr::{DeclBindingKey, TopLevelOwnerId};

    let source = r#"
/** @typedef {string} Shared */
const moduleMarker = 0;
/** @typedef {number} Shared */
const instanceMarker = 0;
"#;
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
    let module = TopLevelOwnerId::module(0);
    let instance = TopLevelOwnerId::instance(0);
    let owners = TopLevelOwnerTable::try_from_statement_owners(
        parsed.program.body.len(),
        [module, instance],
    )
    .expect("validated owner table");
    let context = crate::analysis::type_eval_build::BuildEvalEnvContext::new("/src/App.vue");
    let env = crate::analysis::type_eval_build::build_eval_env_with_owners(
        &parsed.program,
        source,
        &context,
        &owners,
        &Default::default(),
    );
    assert_eq!(
        env.type_symbols[&DeclBindingKey::new(module, "Shared")]
            .primary()
            .body
            .anchor
            .owner,
        module
    );
    assert_eq!(
        env.type_symbols[&DeclBindingKey::new(instance, "Shared")]
            .primary()
            .body
            .anchor
            .owner,
        instance
    );

    let headers = build_decl_header_index_with_owners(&parsed.program, source, &owners);
    let module_comment = headers.type_headers[&DeclBindingKey::new(module, "Shared")]
        .jsdoc_typedef
        .expect("module typedef locator")
        .comment_span
        .start;
    let instance_comment = headers.type_headers[&DeclBindingKey::new(instance, "Shared")]
        .jsdoc_typedef
        .expect("instance typedef locator")
        .comment_span
        .start;
    let mut module_env = EvalEnv::new();
    let module_body = crate::analysis::type_eval_build::lower_jsdoc_typedef_at_comment(
        &parsed.program.comments,
        source,
        "Shared",
        module,
        module_comment,
        &context,
        &mut module_env,
    )
    .expect("module typedef body")
    .body;
    let mut instance_env = EvalEnv::new();
    let instance_body = crate::analysis::type_eval_build::lower_jsdoc_typedef_at_comment(
        &parsed.program.comments,
        source,
        "Shared",
        instance,
        instance_comment,
        &context,
        &mut instance_env,
    )
    .expect("instance typedef body")
    .body;
    assert_ne!(module_body, instance_body);
}

// =============================================================================
// Type alias extraction
// =============================================================================

#[test]
fn extracts_type_alias() {
    let source = "type Color = \"red\" | \"blue\" | \"green\"";
    let env = parse_and_build_env(source);
    assert!(env.type_symbols.contains_key("Color"));
    let decl = env.type_symbols["Color"].primary();
    assert_eq!(decl.kind, TypeDeclKind::Alias);
    assert!(decl.type_parameters.params.is_empty());

    // STORED form: the content-free whole-body slot of the authored decl —
    // anchored at the fixture canonical + declared symbol, type space, empty
    // path. A producer that fabricated a different anchor or a sub-path would
    // fail these equalities.
    assert_eq!(&*decl.body.anchor.canonical_id, FIXTURE_CANONICAL);
    assert_eq!(&*decl.body.anchor.symbol, "Color");
    assert_eq!(decl.body.anchor.space, LocatorSymbolSpace::Type);
    assert!(decl.body.path.is_empty(), "whole-body slot has no sub-path");

    // TRANSIENT lowering (what the minting consumed): the union body.
    let parts = lowered(source);
    let body = &parts.type_decl("Color").expect("lowered Color").body;
    match body {
        TypeExpr::Union(types) => {
            assert_eq!(types.len(), 3);
            assert!(types.contains(&TypeExpr::string_literal("red")));
        }
        _ => panic!("expected union, got {body:?}"),
    }
}

#[test]
fn extracts_generic_type_alias() {
    let env = parse_and_build_env("type Box<T> = { value: T }");
    let decl = env.type_symbols["Box"].primary();
    assert_eq!(decl.type_parameters.params.len(), 1);
    assert_eq!(decl.type_parameters.params[0].name, "T");
    assert_eq!(decl.type_parameters.params[0].ordinal, 0);
    // No authored bound ⇒ no bound locator (never a fabricated slot).
    assert!(decl.type_parameters.params[0].constraint.is_none());
    assert!(decl.type_parameters.params[0].default.is_none());
}

#[test]
fn decl_header_type_param_bounds_mint_type_param_bound_slots() {
    // A decl-header type parameter's AUTHORED constraint / default bound
    // positions mint `[TypeParamBound { ordinal, position }]` slots rooted at
    // the declaration's own anchor; an unauthored bound mints NONE. A producer
    // that swapped positions, dropped ordinals, or fabricated slots for absent
    // bounds fails below.
    let env = parse_and_build_env("type Box<T extends Item = DefaultItem, U> = { value: T }");
    let params = &env.type_symbols["Box"].primary().type_parameters.params;
    assert_eq!(params.len(), 2);

    let t = &params[0];
    assert_eq!(t.name, "T");
    let constraint = t.constraint.as_ref().expect("T has an authored constraint");
    assert_eq!(&*constraint.anchor.symbol, "Box");
    assert_eq!(constraint.anchor.space, LocatorSymbolSpace::Type);
    assert_eq!(
        &*constraint.path,
        &[TypeBodyPathStep::TypeParamBound {
            ordinal: 0,
            position: TypeParamBoundPosition::Constraint,
        }],
    );
    let default = t.default.as_ref().expect("T has an authored default");
    assert_eq!(
        &*default.path,
        &[TypeBodyPathStep::TypeParamBound {
            ordinal: 0,
            position: TypeParamBoundPosition::Default,
        }],
    );

    let u = &params[1];
    assert_eq!(u.name, "U");
    assert_eq!(u.ordinal, 1);
    assert!(u.constraint.is_none(), "U authored no constraint");
    assert!(u.default.is_none(), "U authored no default");
}

#[test]
fn parse_type_parameter_clause_preserves_constraint_and_default() {
    let params =
        super::type_eval_build::parse_type_parameter_clause("T extends Item = DefaultItem, U");

    assert_eq!(params.len(), 2);
    assert_eq!(params[0].name, "T");
    assert!(matches!(
        params[0].constraint.as_deref(),
        Some(TypeExpr::Ref { name, .. }) if name.as_ref() == "Item"
    ));
    assert!(matches!(
        params[0].default.as_deref(),
        Some(TypeExpr::Ref { name, .. }) if name.as_ref() == "DefaultItem"
    ));
    assert_eq!(params[1].name, "U");
    assert!(params[1].constraint.is_none());
    assert!(params[1].default.is_none());
}

#[test]
fn parse_and_build_env_assigns_stable_type_declaration_ids_for_unchanged_source() {
    let env_a = parse_and_build_env("type Box<T> = { value: T }\ninterface User { id: number }");
    let env_b = parse_and_build_env("type Box<T> = { value: T }\ninterface User { id: number }");

    assert_eq!(
        env_a.type_declaration_id("Box"),
        env_b.type_declaration_id("Box")
    );
    assert_eq!(
        env_a.type_declaration_id("User"),
        env_b.type_declaration_id("User")
    );
    assert_eq!(
        env_a.type_symbols["Box"].primary().declaration_id,
        env_b.type_symbols["Box"].primary().declaration_id
    );
    assert_eq!(
        env_a.type_symbols["User"].primary().declaration_id,
        env_b.type_symbols["User"].primary().declaration_id
    );
    assert_ne!(env_a.type_symbols["Box"].primary().declaration_id, 0);
    assert_ne!(env_a.type_symbols["User"].primary().declaration_id, 0);
}

#[test]
fn parse_and_build_env_assigns_stable_value_declaration_ids_for_unchanged_source() {
    let env_a =
        parse_and_build_env("const count: number = 1\nfunction greet(): string { return '' }");
    let env_b =
        parse_and_build_env("const count: number = 1\nfunction greet(): string { return '' }");

    assert_eq!(
        env_a.value_declaration_id("count"),
        env_b.value_declaration_id("count")
    );
    assert_eq!(
        env_a.value_declaration_id("greet"),
        env_b.value_declaration_id("greet")
    );
    assert_eq!(
        env_a.value_symbols["count"].primary().declaration_id,
        env_b.value_symbols["count"].primary().declaration_id
    );
    assert_eq!(
        env_a.value_symbols["greet"].primary().declaration_id,
        env_b.value_symbols["greet"].primary().declaration_id
    );
    assert_ne!(env_a.value_symbols["count"].primary().declaration_id, 0);
    assert_ne!(env_a.value_symbols["greet"].primary().declaration_id, 0);
}

// =============================================================================
// Interface extraction
// =============================================================================

#[test]
fn extracts_interface() {
    let source = "interface User { id: number; name: string; email?: string }";
    let env = parse_and_build_env(source);
    assert!(env.type_symbols.contains_key("User"));
    let decl = env.type_symbols["User"].primary();
    assert_eq!(decl.kind, TypeDeclKind::Interface);

    // STORED facts: the direct member-header inventory carries every member's
    // header flags (the `email` optionality survives narrowing).
    let headers = &decl.direct_member_headers;
    assert_eq!(headers.len(), 3);
    let email = headers
        .iter()
        .find(|h| h.string_name().expect("string-key fixture") == "email")
        .expect("email header fact");
    assert!(email.optional);
    assert!(email.method_kind.is_none());

    // TRANSIENT lowering: the object body the header facts derive from.
    let parts = lowered(source);
    let body = &parts.type_decl("User").expect("lowered User").body;
    match body {
        TypeExpr::Object(obj) => {
            assert_eq!(obj.properties.len(), 3);
            let email = obj.properties.iter().find_map(|m| match m {
                ObjectMember::Property(p)
                    if p.string_name().expect("string-key fixture") == "email" =>
                {
                    Some(p)
                }
                _ => None,
            });
            assert!(email.is_some());
            assert!(email.unwrap().optional);
        }
        _ => panic!("expected object, got {body:?}"),
    }
}

#[test]
fn extracts_interface_with_extends() {
    let parts = lowered(
        r#"
        interface Base { id: number }
        interface User extends Base { name: string }
        "#,
    );
    assert!(parts.type_decl("Base").is_some());

    let user = parts.type_decl("User").expect("lowered User");
    // Should be intersection of Base & { name: string }
    match &user.body {
        TypeExpr::Intersection(intersection_parts) => {
            assert_eq!(intersection_parts.len(), 2);
            assert_eq!(intersection_parts[0], TypeExpr::named("Base"));
            assert!(matches!(&intersection_parts[1], TypeExpr::Object(_)));
        }
        _ => panic!("expected intersection, got {:?}", user.body),
    }
}

#[test]
fn extracts_interface_with_methods() {
    let source = "interface Logger { log(msg: string): void; warn(msg: string): void }";
    let parts = lowered(source);
    let decl = parts.type_decl("Logger").expect("lowered Logger");
    match &decl.body {
        TypeExpr::Object(obj) => {
            assert_eq!(obj.properties.len(), 2);
            for member in &obj.properties {
                assert!(matches!(member, ObjectMember::Method(_)));
            }
        }
        _ => panic!("expected object, got {:?}", decl.body),
    }

    // The stored header facts classify both members as METHODS.
    let env = parse_and_build_env(source);
    let headers = &env.type_symbols["Logger"].primary().direct_member_headers;
    assert_eq!(headers.len(), 2);
    assert!(headers.iter().all(|h| h.method_kind.is_some()));

    // An overload adds no second header: each key keeps its first header,
    // in member order.
    let env = parse_and_build_env(
        "interface Logger { log(msg: string): void; warn(msg: string): void; \
         log(msg: string, level: number): void }",
    );
    let keys: Vec<_> = env.type_symbols["Logger"]
        .primary()
        .direct_member_headers
        .iter()
        .map(|header| header.key.as_string().map(str::to_owned))
        .collect();
    assert_eq!(keys, [Some("log".to_owned()), Some("warn".to_owned())]);
}

// =============================================================================
// Merged-group body carrier: per-contributor slots
// =============================================================================

#[test]
fn merged_interface_group_body_mints_per_contributor_slots() {
    // Two same-name interfaces fold to the `Merged` carrier whose
    // per-contributor slots address each ordered contributor
    // (`[MergedContributor { ordinal }]`); an alias-bearing group keeps the
    // last-wins `Single` whole-body slot. A producer that collapsed the merged
    // carrier to one slot (or minted wrong ordinals) fails here.
    let env = parse_and_build_env(
        "interface Config { a: string }\ninterface Config { b: number }\ntype Alias = string",
    );
    let merged = env.type_symbols["Config"].merged_body();
    assert!(merged.is_merged());
    let TypeDeclBody::Merged(body) = &merged else {
        panic!("expected merged carrier");
    };
    assert_eq!(body.contributors.len(), 2);
    assert_eq!(
        body.kinds,
        vec![TypeDeclKind::Interface, TypeDeclKind::Interface]
    );
    for (ordinal, slot) in body.contributors.iter().enumerate() {
        assert_eq!(&*slot.anchor.symbol, "Config");
        assert_eq!(
            &*slot.path,
            &[TypeBodyPathStep::MergedContributor {
                ordinal: ordinal as u32
            }],
        );
    }

    // Single-contributor group: the whole-body slot, no contributor path.
    let single = env.type_symbols["Alias"].merged_body();
    assert!(!single.is_merged());
    assert!(single.primary().path.is_empty());
}

#[test]
fn merged_enum_group_body_mints_per_contributor_slots_under_dual_space_hint() {
    // Same-name `enum` declarations merge in TypeScript, but the enum's
    // type-space contributor registers as the structural `Alias` — invisible
    // to the kind-based mergeable predicate. The dual-space caller (which
    // derives the enum's projected-type union from the VALUE sibling) passes
    // `is_enum = true` and gets EVERY contributor slot with the ordered
    // `MergedContributor` path; the plain `merged_body()` read (no dual-space
    // knowledge) stays last-wins `Single`.
    let env = parse_and_build_env("enum E { A = 1, B = 2 }\nenum E { C = 3, D = 4 }\n");
    let group = &env.type_symbols["E"];

    let merged = group.merged_body_dual_space(true);
    let TypeDeclBody::Merged(body) = &merged else {
        panic!("dual-space enum group must fold to the Merged carrier, got {merged:?}");
    };
    assert_eq!(body.contributors.len(), 2);
    assert_eq!(body.kinds, vec![TypeDeclKind::Alias, TypeDeclKind::Alias]);
    for (ordinal, slot) in body.contributors.iter().enumerate() {
        assert_eq!(&*slot.anchor.symbol, "E");
        assert_eq!(
            &*slot.path,
            &[TypeBodyPathStep::MergedContributor {
                ordinal: ordinal as u32
            }],
        );
    }

    // Without the dual-space hint the same group keeps last-wins Single —
    // authored same-name aliases are a TS duplicate-identifier error, never
    // a merge.
    assert!(!group.merged_body().is_merged());
}

// =============================================================================
// Class member visibility — the class lowering RECORDS non-public class
// members with their declared accessibility on the shared IR surface, instead
// of dropping them. Static members and the constructor are NOT surface
// members. Interface members are always Public.
// =============================================================================

/// Find a property member by name in a `TypeExpr::Object` body.
fn class_property<'a>(body: &'a TypeExpr, name: &str) -> Option<&'a ObjectProperty> {
    let TypeExpr::Object(obj) = body else {
        return None;
    };
    obj.properties.iter().find_map(|m| match m {
        ObjectMember::Property(p) if p.string_name().expect("string-key fixture") == name => {
            Some(p)
        }
        _ => None,
    })
}

/// Find a method member by name in a `TypeExpr::Object` body.
fn class_method<'a>(body: &'a TypeExpr, name: &str) -> Option<&'a MethodSignature> {
    let TypeExpr::Object(obj) = body else {
        return None;
    };
    obj.properties.iter().find_map(|m| match m {
        ObjectMember::Method(mm) if mm.string_name().expect("string-key fixture") == name => {
            Some(mm)
        }
        _ => None,
    })
}

#[test]
fn extract_class_records_non_public_members_with_visibility() {
    // The producer-level discriminator: a lowering that DROPS `b`/`c` (only
    // `a` surviving, all Public) fails; the class lowering RECORDS all three
    // instance members with their declared accessibility. Static members and
    // the constructor are excluded from the surface entirely.
    let source = r#"
        class C {
            public a: string = "";
            protected b: number = 0;
            private c: boolean = false;
            static s: string = "";
            constructor() {}
        }
        "#;
    let parts = lowered(source);
    let body = &parts.type_decl("C").expect("lowered C").body;

    let a = class_property(body, "a").expect("public field `a` must be recorded");
    assert_eq!(a.visibility, MemberVisibility::Public);

    let b = class_property(body, "b").expect("protected field `b` must be RECORDED (not dropped)");
    assert_eq!(b.visibility, MemberVisibility::Protected);

    let c = class_property(body, "c").expect("private field `c` must be RECORDED (not dropped)");
    assert_eq!(c.visibility, MemberVisibility::Private);

    // Static member is NOT a surface member.
    assert!(
        class_property(body, "s").is_none(),
        "static field `s` must be excluded from the instance surface"
    );
    // The constructor is NOT a surface member (no `constructor` property/method).
    assert!(
        class_property(body, "constructor").is_none()
            && class_method(body, "constructor").is_none(),
        "the constructor must not appear as a surface member"
    );

    // The stored header FACTS carry the same visibility flags.
    let env = parse_and_build_env(source);
    let headers = &env.type_symbols["C"].primary().direct_member_headers;
    let header = |name: &str| {
        headers
            .iter()
            .find(|h| h.string_name().expect("string-key fixture") == name)
            .unwrap_or_else(|| panic!("{name} header"))
    };
    assert_eq!(header("a").visibility, MemberVisibility::Public);
    assert_eq!(header("b").visibility, MemberVisibility::Protected);
    assert_eq!(header("c").visibility, MemberVisibility::Private);
    assert!(!headers
        .iter()
        .any(|h| h.string_name().expect("string-key fixture") == "s"));
}

#[test]
fn extract_class_default_accessibility_is_public() {
    // A field with no accessibility modifier is Public (mirrors
    // `None | Some(Public) => Public`).
    let parts = lowered(r#"class C { a: string = ""; }"#);
    let body = &parts.type_decl("C").expect("lowered C").body;
    let a = class_property(body, "a").expect("field `a` must be recorded");
    assert_eq!(a.visibility, MemberVisibility::Public);
}

#[test]
fn extract_class_records_non_public_methods_with_visibility() {
    let parts = lowered(
        r#"
        class C {
            public pub(): void {}
            protected prot(): void {}
            private priv(): void {}
            static stat(): void {}
        }
        "#,
    );
    let body = &parts.type_decl("C").expect("lowered C").body;

    assert_eq!(
        class_method(body, "pub")
            .expect("public method recorded")
            .visibility,
        MemberVisibility::Public
    );
    assert_eq!(
        class_method(body, "prot")
            .expect("protected method must be RECORDED (not dropped)")
            .visibility,
        MemberVisibility::Protected
    );
    assert_eq!(
        class_method(body, "priv")
            .expect("private method must be RECORDED (not dropped)")
            .visibility,
        MemberVisibility::Private
    );
    assert!(
        class_method(body, "stat").is_none(),
        "static method must be excluded from the instance surface"
    );
}

#[test]
fn extract_class_interface_members_stay_public() {
    // Interface members have no accessibility — always Public.
    let parts = lowered("interface I { a: string; m(): void }");
    let body = &parts.type_decl("I").expect("lowered I").body;
    assert_eq!(
        class_property(body, "a")
            .expect("interface field")
            .visibility,
        MemberVisibility::Public
    );
    assert_eq!(
        class_method(body, "m")
            .expect("interface method")
            .visibility,
        MemberVisibility::Public
    );
}

#[test]
fn extract_class_with_heritage_records_non_public_own_members() {
    // `class C extends Base { protected own }` folds to `Base & { own }`; the
    // own-body Object arm records `own` with its accessibility.
    let parts = lowered(
        r#"
        class Base { x: number = 0; }
        class C extends Base {
            public a: string = "";
            private secret: number = 0;
        }
        "#,
    );
    let body = &parts.type_decl("C").expect("lowered C").body;
    let TypeExpr::Intersection(intersection) = body else {
        panic!("expected intersection (heritage fold), got {body:?}");
    };
    assert_eq!(intersection[0], TypeExpr::named("Base"));
    let own = &intersection[1];
    assert_eq!(
        class_property(own, "a")
            .expect("public own field")
            .visibility,
        MemberVisibility::Public
    );
    assert_eq!(
        class_property(own, "secret")
            .expect("private own field must be RECORDED")
            .visibility,
        MemberVisibility::Private
    );
}

// =============================================================================
// Class STATIC members ride INSIDE the value-side constructor-shape ObjectExpr
// (the `typeof C` constructor-object model). Own static props/methods are
// recorded as ObjectMember::Property / ObjectMember::Method WITH their declared
// visibility alongside the ConstructSignature. The instance surface stays
// unchanged (statics excluded there); accessors still drop; `#private` statics
// never appear; decorated classes lower normally.
// =============================================================================

/// Find a property member by name in an `ObjectExpr`.
fn shape_property<'a>(shape: &'a ObjectExpr, name: &str) -> Option<&'a ObjectProperty> {
    shape.properties.iter().find_map(|m| match m {
        ObjectMember::Property(p) if p.string_name().expect("string-key fixture") == name => {
            Some(p)
        }
        _ => None,
    })
}

/// Find a method member by name in an `ObjectExpr`.
fn shape_method<'a>(shape: &'a ObjectExpr, name: &str) -> Option<&'a MethodSignature> {
    shape.properties.iter().find_map(|m| match m {
        ObjectMember::Method(mm) if mm.string_name().expect("string-key fixture") == name => {
            Some(mm)
        }
        _ => None,
    })
}

#[test]
fn extract_class_folds_static_members_into_constructor_shape() {
    let source = r#"
        class C {
            a: string = "";
            static initial: string = "0";
            static describe(): string { return "c"; }
            protected static hidden: number = 0;
            private static secret: boolean = false;
            constructor(id: string) {}
        }
        "#;
    let parts = lowered(source);
    let value = parts.value_decl("C").expect("lowered class value");
    let shape = value
        .object_shape
        .as_ref()
        .expect("class value must carry the constructor-object shape");

    // The construct signature is still present (the `new C(...)` half).
    assert!(
        shape
            .properties
            .iter()
            .any(|m| matches!(m, ObjectMember::ConstructSignature(_))),
        "constructor shape must keep its ConstructSignature"
    );

    // Own static field with declared type and visibility.
    let initial = shape_property(shape, "initial").expect("static field `initial` must be folded");
    assert_eq!(initial.ty, TypeExpr::Primitive(PrimitiveName::String));
    assert_eq!(initial.visibility, MemberVisibility::Public);

    // Own static method with its signature.
    let describe =
        shape_method(shape, "describe").expect("static method `describe` must be folded");
    assert_eq!(describe.visibility, MemberVisibility::Public);
    assert_eq!(
        describe.function.return_type.as_deref(),
        Some(&TypeExpr::Primitive(PrimitiveName::String))
    );

    // Non-public statics are RECORDED with their declared visibility.
    assert_eq!(
        shape_property(shape, "hidden")
            .expect("protected static must be recorded")
            .visibility,
        MemberVisibility::Protected
    );
    assert_eq!(
        shape_property(shape, "secret")
            .expect("private static must be recorded")
            .visibility,
        MemberVisibility::Private
    );

    // NEGATIVE: instance members never leak into the constructor shape.
    assert!(
        shape_property(shape, "a").is_none(),
        "instance field `a` must NOT appear on the constructor shape"
    );
    // NEGATIVE: the constructor itself is not a named member.
    assert!(
        shape_property(shape, "constructor").is_none()
            && shape_method(shape, "constructor").is_none(),
        "the constructor must not appear as a named member of the shape"
    );

    // NEGATIVE: the instance surface still excludes statics.
    let body = &parts.type_decl("C").expect("lowered C").body;
    assert!(
        class_property(body, "initial").is_none() && class_method(body, "describe").is_none(),
        "static members must stay excluded from the instance surface"
    );

    // STORED form: the minted shape FACT mirrors the transient shape — the
    // same member set (construct signature + the four statics) with member
    // value locators addressing each member's own shape ordinal.
    let env = parse_and_build_env(source);
    let stored = env.value_symbols["C"]
        .primary()
        .object_shape
        .as_ref()
        .expect("stored constructor-shape fact");
    assert_eq!(stored.members.len(), shape.properties.len());
    assert!(matches!(
        stored.members[0],
        verter_type_expr::facts::ObjectMemberFact::ConstructSignature(_)
    ));
    let stored_initial = stored
        .members
        .iter()
        .find_map(|m| match m {
            verter_type_expr::facts::ObjectMemberFact::Property(p)
                if p.string_name().expect("string-key fixture") == "initial" =>
            {
                Some(p)
            }
            _ => None,
        })
        .expect("stored `initial` member fact");
    assert_eq!(stored_initial.visibility, MemberVisibility::Public);
    assert_eq!(&*stored_initial.ty.anchor.symbol, "C");
    assert_eq!(stored_initial.ty.anchor.space, LocatorSymbolSpace::Value);
    assert_eq!(
        &*stored_initial.ty.path,
        &[
            TypeBodyPathStep::Member { ordinal: 1 },
            TypeBodyPathStep::MemberValue,
        ],
        "the member value locator addresses the member's own shape ordinal"
    );
}

#[test]
fn extract_class_folds_accessor_fields_and_excludes_static_private_hash() {
    // `static #tag` has a PrivateIdentifier key (no public name) and never
    // folds into the constructor shape. An `accessor` field is one mutable
    // property of its declared type on its surface: the static one on the
    // constructor shape, the instance one on the instance body.
    let parts = lowered(
        r#"
        class C {
            static #tag: number = 0;
            static accessor sv: string = "";
            accessor v: string = "";
            static visible: string = "";
        }
        "#,
    );
    let value = parts.value_decl("C").expect("lowered class value");
    let shape = value.object_shape.as_ref().expect("constructor shape");

    assert!(
        shape_property(shape, "visible").is_some(),
        "plain static still folds (control)"
    );
    assert!(
        shape_property(shape, "#tag").is_none() && shape_property(shape, "tag").is_none(),
        "static #private field must not be folded"
    );
    let static_accessor = shape_property(shape, "sv").expect("static accessor folds");
    assert_eq!(
        static_accessor.ty,
        TypeExpr::Primitive(PrimitiveName::String)
    );
    assert!(!static_accessor.readonly && !static_accessor.optional);
    let body = &parts.type_decl("C").expect("lowered C").body;
    let instance_accessor = class_property(body, "v").expect("instance accessor folds");
    assert_eq!(
        instance_accessor.ty,
        TypeExpr::Primitive(PrimitiveName::String)
    );
    assert!(!instance_accessor.readonly && !instance_accessor.optional);
}

#[test]
fn extract_class_static_only_class_keeps_synthesized_construct_signature() {
    // A class with no explicit constructor still synthesizes the implicit
    // `new () => C` construct signature next to its folded statics.
    let parts = lowered(
        r#"
        class GenericStatic {
            static make(value: string): { wrapped: string } { return { wrapped: value }; }
        }
        "#,
    );
    let value = parts.value_decl("GenericStatic").expect("lowered value");
    let shape = value.object_shape.as_ref().expect("constructor shape");
    assert!(
        shape
            .properties
            .iter()
            .any(|m| matches!(m, ObjectMember::ConstructSignature(_))),
        "implicit constructor must still synthesize a ConstructSignature"
    );
    let make = shape_method(shape, "make").expect("static method `make` folded");
    assert!(
        matches!(
            make.function.return_type.as_deref(),
            Some(TypeExpr::Object(_))
        ),
        "static method return type must be lowered"
    );
}

#[test]
fn extract_class_decorated_class_lowers_normally() {
    // Decorator-capture checkpoint: a decorated class flows through the class
    // lowering exactly like an undecorated one — surfaces are
    // decorator-invariant; decorators are ignored, never a lowering failure.
    let source = r#"
        function logged(ctor: any, ctx: any) { return ctor; }
        @logged
        class LoggedItem {
            id: string = "";
            static version: string = "1";
            label(): string { return "label"; }
        }
        "#;
    let env = parse_and_build_env(source);
    assert!(
        env.type_symbols.contains_key("LoggedItem"),
        "decorated class must register a type symbol"
    );
    let parts = lowered(source);
    let body = &parts.type_decl("LoggedItem").expect("lowered").body;
    assert!(
        class_property(body, "id").is_some() && class_method(body, "label").is_some(),
        "decorated class instance members must lower normally"
    );
    let value = parts.value_decl("LoggedItem").expect("lowered value");
    let shape = value.object_shape.as_ref().expect("constructor shape");
    assert!(
        shape_property(shape, "version").is_some(),
        "decorated class static members must fold normally"
    );
}

#[test]
fn extracts_namespace_qualified_interfaces() {
    let source = r#"
        interface NativeElements {
          div: { id?: string }
        }

        declare namespace JSX {
          interface IntrinsicElements extends NativeElements {}
          interface ElementChildrenAttribute {
            children: {}
          }
        }
        "#;
    let env = parse_and_build_env(source);

    assert!(
        env.type_symbols.contains_key("JSX.IntrinsicElements"),
        "namespace interfaces should be registered under their qualified name"
    );
    assert!(
        env.type_symbols
            .contains_key("JSX.ElementChildrenAttribute"),
        "nested namespace members should remain addressable from the eval env"
    );

    let parts = lowered(source);
    let decl = parts
        .type_decl("JSX.IntrinsicElements")
        .expect("lowered qualified interface");
    match &decl.body {
        TypeExpr::Intersection(intersection) => {
            assert_eq!(
                intersection[0],
                TypeExpr::named("NativeElements"),
                "namespace interfaces should preserve their extends clauses"
            );
            assert!(
                matches!(intersection[1], TypeExpr::Object(_)),
                "qualified namespace interfaces should still lower their local members structurally"
            );
        }
        other => panic!("expected namespace interface intersection, got {other:?}"),
    }
}

#[test]
fn extracts_declare_global_namespace_jsx_into_global_augmentation_scope() {
    // `declare global { namespace JSX { interface IntrinsicElements {...} } }`
    // registers the inner interfaces under their QUALIFIED `JSX.X` names in the
    // GLOBAL augmentation scope — never file-scope `type_symbols` — so a later
    // `JSX.IntrinsicElements["div"]` / `JSX.Element` lookup resolves through the
    // global-augmentation fallback. Discriminating: were the nested namespace not
    // registered under its qualified name, the `(Global, "JSX.IntrinsicElements")`
    // key would be absent and this assertion would fail.
    let source = r#"
        export {};
        declare global {
          namespace JSX {
            interface IntrinsicElements {
              div: { id?: string; className?: string };
              span: { title?: string };
            }
            interface Element {
              __element_brand__: true;
            }
          }
        }
        "#;
    let env = parse_and_build_env(source);

    let key_intrinsic = (
        AugmentationScopeKind::Global,
        DeclBindingKey::new(TopLevelOwnerId::ordinary_file(), "JSX.IntrinsicElements"),
    );
    let key_element = (
        AugmentationScopeKind::Global,
        DeclBindingKey::new(TopLevelOwnerId::ordinary_file(), "JSX.Element"),
    );

    assert!(
        env.augmentation_scopes.contains_key(&key_intrinsic),
        "nested `namespace JSX` interfaces must register under their qualified \
         name in the global augmentation scope"
    );
    assert!(
        env.augmentation_scopes.contains_key(&key_element),
        "`JSX.Element` must register under the global augmentation scope"
    );

    // The members are global-augmentation declarations, NOT file-surface
    // symbols — they must not leak into file-scope `type_symbols`.
    assert!(
        !env.type_symbols.contains_key("JSX.IntrinsicElements"),
        "declare-global namespace members must NOT enter file-scope type_symbols"
    );
    assert!(
        !env.type_symbols.contains_key("JSX.Element"),
        "declare-global namespace members must NOT enter file-scope type_symbols"
    );

    // A single block contributes exactly one decl whose body lowers the two
    // intrinsic members structurally.
    let group = &env.augmentation_scopes[&key_intrinsic];
    assert_eq!(
        group.contributors.len(),
        1,
        "a single declare-global block contributes one decl"
    );
    // The stored header FACTS carry both members.
    let header_names: Vec<&str> = group
        .primary()
        .direct_member_headers
        .iter()
        .map(|h| h.string_name().expect("string-key fixture"))
        .collect();
    assert!(
        header_names.contains(&"div"),
        "div header, got {header_names:?}"
    );
    assert!(
        header_names.contains(&"span"),
        "span header, got {header_names:?}"
    );

    // The TRANSIENT lowering carries the structural members.
    let parts = lowered(source);
    let aug = parts
        .aug_type_decl(&AugmentationScopeKind::Global, "JSX.IntrinsicElements")
        .expect("lowered global-augmentation interface");
    match &aug.body {
        TypeExpr::Object(obj) => {
            let names: Vec<&str> = obj
                .properties
                .iter()
                .filter_map(|m| match m {
                    ObjectMember::Property(p) => Some(p.string_name().expect("string-key fixture")),
                    _ => None,
                })
                .collect();
            assert!(names.contains(&"div"), "div member present, got {names:?}");
            assert!(
                names.contains(&"span"),
                "span member present, got {names:?}"
            );
        }
        other => panic!("expected object body for JSX.IntrinsicElements, got {other:?}"),
    }
}

#[test]
fn merges_repeated_declare_global_namespace_jsx_intrinsic_elements() {
    // Two `declare global { namespace JSX { interface IntrinsicElements {...} } }`
    // declarations fold into ONE ordered group under the same `(Global,
    // "JSX.IntrinsicElements")` key, so the existing `MergedDecl` peer-merge
    // unions the `div` member from the first declaration with the `customCard`
    // member from the second downstream. Discriminating: a walk that drops the
    // nested namespace would leave the key absent entirely (zero contributors).
    let source = r#"
        export {};
        declare global {
          namespace JSX {
            interface IntrinsicElements {
              div: { id?: string };
            }
          }
        }
        declare global {
          namespace JSX {
            interface IntrinsicElements {
              customCard: { variant?: "primary" | "secondary" };
            }
          }
        }
        "#;
    let env = parse_and_build_env(source);

    let key = (
        AugmentationScopeKind::Global,
        DeclBindingKey::new(TopLevelOwnerId::ordinary_file(), "JSX.IntrinsicElements"),
    );
    let group = &env.augmentation_scopes[&key];
    assert_eq!(
        group.contributors.len(),
        2,
        "two declare-global blocks targeting JSX.IntrinsicElements must append \
         to ONE ordered group (got {})",
        group.contributors.len()
    );

    // The ordered group must carry BOTH blocks' members so the downstream
    // `MergedDecl` peer-merge can union them: the first block's `div` and the
    // second block's `customCard`. Asserting only `len() == 2` would pass even
    // if both contributors carried identical (or empty) header sets — union the
    // per-contributor header FACTS and require the union surface.
    let union_members: Vec<&str> = group
        .contributors
        .iter()
        .flat_map(|decl| {
            decl.direct_member_headers
                .iter()
                .map(|h| h.string_name().expect("string-key fixture"))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(
        union_members.contains(&"div"),
        "the first block's `div` member must be retained in the ordered group, \
         got {union_members:?}"
    );
    assert!(
        union_members.contains(&"customCard"),
        "the second block's `customCard` member must be retained in the ordered \
         group, got {union_members:?}"
    );

    // The TRANSIENT lowering retains both contributor bodies structurally.
    let parts = lowered(source);
    let contributors =
        parts.aug_type_contributors(&AugmentationScopeKind::Global, "JSX.IntrinsicElements");
    assert_eq!(contributors.len(), 2);
    let lowered_union: Vec<&str> = contributors
        .iter()
        .flat_map(|decl| match &decl.body {
            TypeExpr::Object(obj) => obj
                .properties
                .iter()
                .filter_map(|m| match m {
                    ObjectMember::Property(p) => Some(p.string_name().expect("string-key fixture")),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect();
    assert!(lowered_union.contains(&"div"));
    assert!(lowered_union.contains(&"customCard"));
}

/// Build the shallow declaration-header index for `source` (mirrors the
/// private `index_for` in `decl_headers_tests`), so a body-builder test can
/// assert header↔body parity on the VALUE-augmentation table without reaching
/// into a sibling test module.
fn header_index_for(
    source: &str,
) -> verter_session_query::declarations::header_index::DeclHeaderIndex {
    use oxc_allocator::Allocator;
    use oxc_span::SourceType;
    use verter_parser::oxc_parse::Parser;

    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, source, SourceType::ts()).parse();
    assert!(!ret.fatal_error, "fixture must parse");
    crate::analysis::decl_headers::build_decl_header_index(&ret.program, source)
}

#[test]
fn extracts_declare_global_namespace_jsx_value_into_global_value_augmentation_scope() {
    // `declare global { namespace JSX { export const VERSION: string } }`
    // registers the inner EXPORTED value member under its QUALIFIED `JSX.VERSION`
    // name in the GLOBAL value-augmentation scope — never file-scope
    // `value_symbols` — mirroring the type-side interface/alias path. The JSX
    // typeinfo fixture is interface-only, so this is the discriminating cover for
    // the VALUE arm (`ExportNamedDeclaration` → `VariableDeclaration` in
    // `collect_namespaced_declaration_into_augmentation`, plus its header-index
    // mirror): were that arm removed, `(Global, "JSX.VERSION")` would be absent
    // and these assertions would fail.
    let source = r#"
        export {};
        declare global {
          namespace JSX {
            export const VERSION: string;
          }
        }
        "#;
    let env = parse_and_build_env(source);

    let key = (
        AugmentationScopeKind::Global,
        DeclBindingKey::new(TopLevelOwnerId::ordinary_file(), "JSX.VERSION"),
    );

    // (a) registers in the global VALUE-augmentation scope, with the const's
    //     authored annotation classified + carried as its decl-body source.
    let group = env.augmentation_value_scopes.get(&key).expect(
        "declare-global namespace exported VALUE member must register under its \
         qualified name in the global value-augmentation scope",
    );
    let decl = group.primary();
    assert_eq!(decl.kind, ValueDeclKind::Const);
    assert_eq!(
        decl.type_annotation.classification,
        ValueAnnotationClass::Direct,
        "the augmented const carries its authored annotation classification"
    );
    match &decl.type_annotation.annotation {
        Some(SemanticTypeSource::Authored(AuthoredBodyLocator::DeclBody(slot))) => {
            assert_eq!(&*slot.anchor.symbol, "JSX.VERSION");
            assert_eq!(slot.anchor.space, LocatorSymbolSpace::Value);
        }
        other => panic!("authored annotation must carry its decl-body source, got {other:?}"),
    }

    // The TRANSIENT lowering retains the declared `string` body.
    let parts = lowered(source);
    let aug_value = parts
        .aug_value_decl(&AugmentationScopeKind::Global, "JSX.VERSION")
        .expect("lowered global-augmentation value");
    assert_eq!(
        aug_value.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::String)),
        "the augmented const must retain its declared `string` body"
    );

    // (b) does NOT leak into the file-scope value surface (neither the
    //     qualified nor the bare member name).
    assert!(
        !env.value_symbols.contains_key("JSX.VERSION"),
        "declare-global namespace VALUE members must NOT enter file-scope value_symbols"
    );
    assert!(
        !env.value_symbols.contains_key("VERSION"),
        "the unqualified member name must NOT enter file-scope value_symbols either"
    );

    // (c) header↔body parity on the VALUE side: the shallow header index
    //     inventories EXACTLY the same value-augmentation name the whole-env walk
    //     registers — non-trivially (the singleton `JSX.VERSION`, not an empty
    //     set). Mirrors `assert_name_parity`'s augmentation-VALUE table and
    //     discriminates the header-index value mirror independently of the body
    //     builder.
    let index = header_index_for(source);
    let mut env_value_aug: Vec<(String, &str)> = env
        .augmentation_value_scopes
        .keys()
        .map(|(scope, key)| (format!("{scope:?}"), key.name.as_ref()))
        .collect();
    let mut index_value_aug: Vec<(String, &str)> = index
        .augmentation_value_headers
        .iter()
        .flat_map(|(scope, names)| {
            names
                .keys()
                .map(move |key| (format!("{scope:?}"), key.name.as_ref()))
        })
        .collect();
    env_value_aug.sort();
    index_value_aug.sort();
    assert_eq!(
        env_value_aug,
        vec![("Global".to_string(), "JSX.VERSION")],
        "the value-augmentation env walk must be exactly the JSX.VERSION singleton"
    );
    assert_eq!(
        env_value_aug, index_value_aug,
        "augmentation VALUE names must match between the env walk and the header index"
    );
}

// =============================================================================
// Function extraction
// =============================================================================

#[test]
fn extracts_function_declaration() {
    let source = "function greet(name: string, age?: number): string { return name }";
    let env = parse_and_build_env(source);
    assert!(env.value_symbols.contains_key("greet"));
    let decl = env.value_symbols["greet"].primary();
    assert_eq!(decl.kind, ValueDeclKind::Function);
    assert!(!decl.signatures.is_empty());

    // TRANSIENT lowering: the typed parameter/return forms.
    let parts = lowered(source);
    let sig = parts
        .value_decl("greet")
        .expect("lowered greet")
        .signatures
        .first()
        .expect("one signature")
        .clone();
    assert_eq!(sig.parameters.len(), 2);
    assert_eq!(sig.parameters[0].name.as_deref(), Some("name"));
    assert_eq!(
        sig.parameters[0].ty,
        TypeExpr::Primitive(PrimitiveName::String)
    );
    assert!(!sig.parameters[0].optional);
    assert!(sig.parameters[1].optional);
    assert_eq!(
        sig.return_type,
        Some(TypeExpr::Primitive(PrimitiveName::String))
    );

    // STORED fact: parameter/return locators address the signature's authored
    // positions (`[ValueSignature{0}, FunctionParam{j} / FunctionReturn]`),
    // and the authored return annotation mints a return slot.
    let fact = &decl.signatures[0];
    assert_eq!(fact.parameters.len(), 2);
    assert_eq!(fact.parameters[0].name.as_deref(), Some("name"));
    assert!(fact.parameters[1].optional);
    let param_ty = fact.parameters[0]
        .ty
        .as_ref()
        .expect("authored positional annotation mints a slot");
    assert_eq!(
        &*param_ty.path,
        &[
            TypeBodyPathStep::ValueSignature { ordinal: 0 },
            TypeBodyPathStep::FunctionParam { ordinal: 0 },
        ],
    );
    let FunctionReturnSource::Declared(FunctionReturnLocator::Authored(return_ty)) =
        &fact.return_source
    else {
        panic!("authored return slot, got {:?}", fact.return_source);
    };
    assert_eq!(
        &*return_ty.path,
        &[
            TypeBodyPathStep::ValueSignature { ordinal: 0 },
            TypeBodyPathStep::FunctionReturn,
        ],
    );
    assert_eq!(&*return_ty.anchor.symbol, "greet");
    assert_eq!(return_ty.anchor.space, LocatorSymbolSpace::Value);
}

#[test]
fn inferred_return_names_its_served_position_without_an_authored_span() {
    // `function inferred() { return "" }` has NO authored return annotation:
    // the transient lowering still INFERS the return type and the stored fact
    // names the served function position the whole-function producer answers.
    // Span recovery remains independent, so no authored return-type source
    // site is fabricated.
    let source = r#"function inferred(name: string) { return name }"#;
    let parts = lowered(source);
    let sig = &parts.value_decl("inferred").expect("lowered").signatures[0];
    assert_eq!(
        sig.return_type, None,
        "a block-bodied return carries no authored carrier"
    );
    assert!(!sig.has_authored_return);

    let env = parse_and_build_env(source);
    let fact = &env.value_symbols["inferred"].primary().signatures[0];
    let FunctionReturnSource::Flow(identity) = &fact.return_source else {
        panic!(
            "a body-derived return names its served function position, got {:?}",
            fact.return_source
        );
    };
    assert!(matches!(
        identity.function_part,
        FunctionPartIdentity::DeclarationBody
    ));
    assert_eq!(identity.overload_ordinal, 0);
    assert_eq!(&*identity.anchor.symbol, "inferred");
    // The authored parameter still mints its slot.
    assert_eq!(fact.parameters.len(), 1);
    assert!(fact.parameters[0].has_ts_annotation);
}

#[test]
fn empty_implementation_carries_no_authored_return_slot() {
    // An unannotated empty body has no authored return carrier; the
    // whole-function producer supplies the `void` fallthrough seed.
    let source = "export function focus() {}";
    let parts = lowered(source);
    let signature = &parts.value_decl("focus").expect("lowered focus").signatures[0];
    assert_eq!(signature.return_type, None);
    assert!(!signature.has_authored_return);

    let env = parse_and_build_env(source);
    let stored = &env.value_symbols["focus"].primary().signatures[0];
    assert!(
        matches!(stored.return_source, FunctionReturnSource::Flow(_)),
        "the inferred void result is served by the whole-function producer"
    );
}

#[test]
fn body_derived_function_carries_no_authored_return_carrier() {
    // An unannotated function's return is body-derived: the transient
    // signature carries NO return carrier and the stored fact names the
    // served function position the whole-function producer answers.
    let source = "function choose(flag: boolean, value: string) { if (flag) return value; }";
    let parts = lowered(source);
    let signature = &parts
        .value_decl("choose")
        .expect("lowered choose")
        .signatures[0];
    assert_eq!(signature.return_type, None, "no authored return carrier");
    assert!(!signature.has_authored_return);
    assert!(signature.has_implementation_body);

    let env = parse_and_build_env(source);
    let fact = &env.value_symbols["choose"].primary().signatures[0];
    assert!(
        matches!(fact.return_source, FunctionReturnSource::Flow(_)),
        "a body-derived return names its served position"
    );
}

#[test]
fn control_flow_heavy_bodies_still_name_their_served_position() {
    // A switch / return-bearing loop / try body is not modeled by the
    // whole-function producer — but the transient signature and the stored
    // fact still name the exact served position; the producer degrades it,
    // never narrows.
    for source in [
        "function choose(value: number) { switch (value) { case 1: return 'a'; default: return 'b'; } }",
        "function choose() { while (true) { return 'a'; } }",
        "function choose() { try { return 'a'; } finally {} }",
    ] {
        let parts = lowered(source);
        let signature = &parts
            .value_decl("choose")
            .expect("lowered function")
            .signatures[0];
        assert_eq!(signature.return_type, None, "no authored return carrier");

        let env = parse_and_build_env(source);
        let fact = &env.value_symbols["choose"].primary().signatures[0];
        assert!(
            matches!(fact.return_source, FunctionReturnSource::Flow(_)),
            "the body names its served position"
        );
    }
}

fn static_class_method_fact<'a>(
    env: &'a EvalEnv,
    class_name: &str,
    method_name: &str,
) -> &'a FunctionSignatureFact {
    let shape = env.value_symbols[class_name]
        .primary()
        .object_shape
        .as_ref()
        .expect("class constructor shape");
    shape
        .members
        .iter()
        .find_map(|member| match member {
            ObjectMemberFact::Method(method)
                if method.string_name().expect("string-key fixture") == method_name =>
            {
                Some(&method.function)
            }
            _ => None,
        })
        .expect("static method fact")
}

#[test]
fn static_class_method_return_inference_normal_control_is_exact() {
    let env = parse_and_build_env(
        "class Service { static choose(flag: boolean, value: string) { if (flag) return value; } }",
    );
    let fact = static_class_method_fact(&env, "Service", "choose");

    let FunctionReturnSource::Flow(identity) = &fact.return_source else {
        panic!(
            "a body-derived static method names its served position, got {:?}",
            fact.return_source
        );
    };
    assert_eq!(
        identity.function_part,
        FunctionPartIdentity::Member {
            member_path: verter_type_expr::OwnedSlice::from(vec![0].into_boxed_slice()),
        },
        "the served member path is the raw ClassBody ordinal"
    );
    assert_eq!(identity.overload_ordinal, 0);
    assert_eq!(&*identity.anchor.symbol, "Service");
    assert_eq!(
        fact.spans_origin,
        verter_type_expr::span_origins::FunctionSpansOrigin::Member {
            anchor: verter_type_expr::span_origins::DeclContributorAnchor {
                contributor_index: 0,
                owner: TopLevelOwnerId::ordinary_file(),
                owner_local_ordinal: 0,
            },
            member_path: From::from(vec![1]),
        }
    );
}

#[test]
fn static_class_method_return_of_a_deep_body_is_its_served_position() {
    let expression = nested_object_expression(72);
    let env = parse_and_build_env(&format!(
        "class Service {{ static deep() {{ return {expression}; }} }}"
    ));
    let fact = static_class_method_fact(&env, "Service", "deep");

    assert!(
        matches!(fact.return_source, FunctionReturnSource::Flow(_)),
        "a deep body names its served position"
    );
}

#[test]
fn static_class_method_return_inference_unsupported_is_exact() {
    let env = parse_and_build_env(
        "class Service { static unsupported() { while (true) { return 1; } } }",
    );
    let fact = static_class_method_fact(&env, "Service", "unsupported");

    assert!(
        matches!(fact.return_source, FunctionReturnSource::Flow(_)),
        "an unsupported body still names its served position"
    );
}

#[test]
fn static_class_method_return_inference_same_name_instance_collision_stays_surface_exact() {
    use std::hash::{Hash, Hasher};

    let env = parse_and_build_env(
        "class Collision { pad = 0; collide() { while (true) { return 1; } } static collide() { return 1; } }",
    );
    let shared_origin = verter_type_expr::span_origins::FunctionSpansOrigin::Member {
        anchor: verter_type_expr::span_origins::DeclContributorAnchor {
            contributor_index: 0,
            owner: TopLevelOwnerId::ordinary_file(),
            owner_local_ordinal: 0,
        },
        member_path: From::from(vec![1]),
    };

    let static_fact = static_class_method_fact(&env, "Collision", "collide");
    assert_eq!(static_fact.spans_origin, shared_origin);
    let FunctionReturnSource::Flow(identity) = &static_fact.return_source else {
        panic!(
            "the value-side static served position must not name-rematch, got {:?}",
            static_fact.return_source
        );
    };
    // The instance `collide` (raw ClassBody ordinal 1) and the static
    // `collide` (raw ClassBody ordinal 2) are DISTINCT served positions
    // even though they share a name.
    assert_eq!(
        identity.function_part,
        FunctionPartIdentity::Member {
            member_path: verter_type_expr::OwnedSlice::from(vec![2].into_boxed_slice()),
        }
    );
    assert_eq!(identity.overload_ordinal, 0);

    let shape = env.value_symbols["Collision"]
        .primary()
        .object_shape
        .as_ref()
        .expect("static shape");
    let encoded = serde_json::to_vec(shape).expect("serialize exact static shape");
    let decoded: ObjectShapeFact =
        serde_json::from_slice(&encoded).expect("deserialize exact static shape");
    assert_eq!(&decoded, shape);

    let mut changed = shape.clone();
    let ObjectMemberFact::Method(method) = verter_type_expr::OwnedSlice::make_mut(&mut changed.members)
        .iter_mut()
        .find(
            |member| matches!(member, ObjectMemberFact::Method(method) if method.string_name().expect("string-key fixture") == "collide"),
        )
        .expect("static collision method")
    else {
        unreachable!("matched method")
    };
    method.function.return_source = FunctionReturnSource::Absent;
    assert_ne!(serde_json::to_vec(&changed).unwrap(), encoded);

    let fingerprint = |shape: &ObjectShapeFact| {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        shape.hash(&mut hasher);
        hasher.finish()
    };
    assert_ne!(fingerprint(&changed), fingerprint(shape));
}

fn nested_object_expression(depth: usize) -> String {
    let mut expression = "1".to_string();
    for index in 0..depth {
        expression = format!("{{ level_{index}: {expression} }}");
    }
    expression
}

fn nested_array_expression(depth: usize) -> String {
    let mut expression = "1".to_string();
    for _ in 0..depth {
        expression = format!("[{expression}]");
    }
    expression
}

fn nested_arrow_expression(depth: usize) -> String {
    let mut expression = "1".to_string();
    for _ in 0..depth {
        expression = format!("() => ({expression})");
    }
    expression
}

/// Initializers nested a thousand levels deep, which a native level per nesting level would
/// overflow a 1 MiB thread at: the shallow inference infers every nest from
/// its explicit stacks. TypeScript 7.0.2 infers
/// the same module-level nests (72 levels of objects, arrays and arrows, and
/// a 70-term `&&` chain) in all four strictNullChecks × noImplicitAny
/// settings.
const DEEP_INITIALIZER: usize = 1_000;

/// `source`'s value declaration `name`, lowered on a 1 MiB thread: its
/// inferred type and its unavailable-inference reason.
fn initializer_on_a_small_stack(
    source: String,
    name: &'static str,
) -> (Option<TypeExpr>, Option<InferenceUnavailableReason>) {
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            let parts = lowered(&source);
            let declaration = parts.value_decl(name).expect("lowered value");
            (
                declaration.type_annotation.clone(),
                declaration.inference_unavailable,
            )
        })
        .expect("spawn the lowering thread")
        .join()
        .expect("the lowering returns")
}

/// How many single-member objects, arrays and function results `ty` nests,
/// and the type innermost — read from a loop.
fn nesting_of(ty: &TypeExpr) -> (usize, &TypeExpr) {
    let mut levels = 0;
    let mut current = ty;
    loop {
        current = match current {
            TypeExpr::Object(object) => match object.properties.as_slice() {
                [ObjectMember::Property(property)] => &property.ty,
                _ => break,
            },
            TypeExpr::Array { element, .. } => element,
            TypeExpr::Function(function) => match function.return_type.as_deref() {
                Some(return_type) => return_type,
                None => break,
            },
            _ => break,
        };
        levels += 1;
    }
    (levels, current)
}

#[test]
fn deep_object_initializers_infer() {
    let expression = nested_object_expression(DEEP_INITIALIZER);
    let (ty, unavailable) =
        initializer_on_a_small_stack(format!("const deep = {expression};"), "deep");
    assert_eq!(unavailable, None);
    let ty = ty.expect("the initializer's type");
    assert_eq!(
        nesting_of(&ty),
        (
            DEEP_INITIALIZER,
            &TypeExpr::Primitive(PrimitiveName::Number)
        )
    );
}

#[test]
fn deep_array_initializers_infer() {
    let expression = nested_array_expression(DEEP_INITIALIZER);
    let (ty, unavailable) =
        initializer_on_a_small_stack(format!("const deep = {expression};"), "deep");
    assert_eq!(unavailable, None);
    let ty = ty.expect("the initializer's type");
    assert_eq!(
        nesting_of(&ty),
        (
            DEEP_INITIALIZER,
            &TypeExpr::Primitive(PrimitiveName::Number)
        )
    );
}

#[test]
fn deep_function_initializers_infer() {
    let expression = nested_arrow_expression(DEEP_INITIALIZER);
    let (ty, unavailable) =
        initializer_on_a_small_stack(format!("const deep = {expression};"), "deep");
    assert_eq!(unavailable, None);
    let ty = ty.expect("the initializer's type");
    assert_eq!(nesting_of(&ty).0, DEEP_INITIALIZER);
}

#[test]
fn long_logical_chain_initializers_infer() {
    let chain = vec!["x === 1"; DEEP_INITIALIZER].join(" && ");
    let (ty, unavailable) = initializer_on_a_small_stack(
        format!("declare const x: number;\nconst chain = {chain};"),
        "chain",
    );
    assert_eq!(unavailable, None);
    assert_eq!(ty, Some(TypeExpr::Primitive(PrimitiveName::Boolean)));
}

#[test]
fn semantic_inference_deep_return_expression_stays_a_served_position() {
    // The extraction carries no return carrier for an unannotated body —
    // the whole-function producer evaluates a deeply nested return
    // expression, not signature extraction.
    let expression = nested_object_expression(72);
    let source = format!("function deep() {{ return {expression}; }}");
    let parts = lowered(&source);
    let signature = &parts
        .value_decl("deep")
        .expect("lowered function")
        .signatures[0];
    assert_eq!(signature.return_type, None);
}

/// A finite literal is inferred whole however wide it is: there is no work
/// cap that turns a 5,000-element array into unfinished inference.
#[test]
fn semantic_inference_infers_a_wide_literal_whole() {
    let expression = vec!["0"; 5_000].join(",");
    let source = format!("const wide = [{expression}];");
    let parts = lowered(&source);
    let declaration = parts.value_decl("wide").expect("lowered wide value");
    assert_eq!(declaration.inference_unavailable, None);
    let number = TypeExpr::Primitive(PrimitiveName::Number);
    let Some(TypeExpr::Array { element, .. }) = &declaration.type_annotation else {
        panic!("a wide array literal lowers to an array type");
    };
    let elements = match element.as_ref() {
        TypeExpr::Union(arms) => arms.to_vec(),
        other => vec![other.clone()],
    };
    assert_eq!(elements.len(), 5_000, "every element is inferred");
    assert!(elements.iter().all(|arm| *arm == number));
}

#[test]
fn semantic_inference_budget_preserves_normal_depth_control() {
    let expression = nested_object_expression(8);
    let source = format!("const normal = {expression};");
    let parts = lowered(&source);
    let declaration = parts.value_decl("normal").expect("lowered normal value");
    assert!(matches!(
        declaration.type_annotation,
        Some(TypeExpr::Object(_))
    ));
    assert_eq!(declaration.inference_unavailable, None);
}

#[test]
fn unannotated_parameter_mints_no_type_slot() {
    // `function f(x) {}` — `x` has NO authored TS annotation, so there is no
    // authored `TSType` position for a `FunctionParam` locator to address.
    // A producer that minted a slot for every parameter would store a
    // fabricated position whose deref is a guaranteed miss — the fact must
    // carry the typed miss (`ty: None`) instead.
    let env = parse_and_build_env("function f(x) {}");
    let fact = &env.value_symbols["f"].primary().signatures[0];
    assert_eq!(fact.parameters.len(), 1);
    assert!(!fact.parameters[0].has_ts_annotation);
    assert!(
        fact.parameters[0].ty.is_none(),
        "unannotated parameter must not mint a type slot"
    );
}

#[test]
fn annotated_positional_parameter_mints_its_slot() {
    // `function f(x: string) {}` — the authored positional annotation is the
    // exact position `[ValueSignature{0}, FunctionParam{0}]` derefs
    // (`params.items[0].type_annotation`), so the slot mints.
    let env = parse_and_build_env("function f(x: string) {}");
    let fact = &env.value_symbols["f"].primary().signatures[0];
    assert_eq!(fact.parameters.len(), 1);
    assert!(fact.parameters[0].has_ts_annotation);
    let ty = fact.parameters[0]
        .ty
        .as_ref()
        .expect("authored positional annotation mints a slot");
    assert_eq!(&*ty.anchor.symbol, "f");
    assert_eq!(ty.anchor.space, LocatorSymbolSpace::Value);
    assert_eq!(
        &*ty.path,
        &[
            TypeBodyPathStep::ValueSignature { ordinal: 0 },
            TypeBodyPathStep::FunctionParam { ordinal: 0 },
        ],
    );
}

#[test]
fn rest_parameter_mints_no_type_slot_even_when_annotated() {
    // `function f(...xs: string[]) {}` — the rest parameter lives PAST
    // `params.items` (the one list the `FunctionParam` step derefs), so even
    // its authored annotation has no addressable positional slot; the
    // annotation is recovered whole-signature. The fact stores the typed miss
    // while keeping the honest `rest` + `has_ts_annotation` header facts.
    let env = parse_and_build_env("function f(...xs: string[]) {}");
    let fact = &env.value_symbols["f"].primary().signatures[0];
    assert_eq!(fact.parameters.len(), 1);
    assert!(fact.parameters[0].rest);
    assert!(fact.parameters[0].has_ts_annotation);
    assert!(
        fact.parameters[0].ty.is_none(),
        "rest parameter must not mint a positional type slot"
    );
}

#[test]
fn signature_scoped_type_param_bounds_store_the_typed_miss() {
    // `function f<T extends Foo = Bar>() {}` — `TypeParamBound` is a
    // type-space DECL-HEADER first-step-only position, so a SIGNATURE-scoped
    // type parameter's authored bounds have no addressable slot. The stored
    // fact records the intentional typed miss (`constraint: None` /
    // `default: None`; the bounds are recovered whole-signature on demand) —
    // a producer that minted decl-header bound slots for a signature-scoped
    // parameter would fabricate positions and fail below.
    let source = "function f<T extends Foo = Bar>() {}";

    // The transient lowering DID capture both bounds — the miss is a
    // deliberate narrowing decision, not a parse gap.
    let parts = lowered(source);
    let transient = &parts.value_decl("f").expect("lowered f").signatures[0].type_parameters[0];
    assert_eq!(transient.name, "T");
    assert!(
        transient.constraint.is_some(),
        "transient constraint lowered"
    );
    assert!(transient.default.is_some(), "transient default lowered");

    let env = parse_and_build_env(source);
    let fact = &env.value_symbols["f"].primary().signatures[0];
    assert_eq!(fact.type_parameters.len(), 1);
    assert_eq!(fact.type_parameters[0].name, "T");
    assert_eq!(fact.type_parameters[0].ordinal, 0);
    assert!(
        fact.type_parameters[0].constraint.is_none(),
        "signature-scoped constraint bound stores the typed miss"
    );
    assert!(
        fact.type_parameters[0].default.is_none(),
        "signature-scoped default bound stores the typed miss"
    );
}

#[test]
fn overload_group_signature_locators_take_group_ordinals() {
    // Three same-name function contributors form ONE overload group; each
    // stored signature fact's leading `ValueSignature` locator ordinal is its
    // GROUP position (0/1/2), maintained at registration time — a producer
    // that kept contributor-local ordinals would store `0` on every fact and
    // fail below.
    //
    // Every contributor carries an AUTHORED reference return (`Ref<A|B|C>`), so
    // the group rebase must repoint THREE locator families: the parameter slot,
    // the return slot, and the authored return HEAD's argument locators. The
    // head's locator is a `TypeArgLocator`, not a `TypeBodySlot`, so a rebase
    // typed only to the slot position leaves every head reporting ordinal 0.
    let env = parse_and_build_env(
        "function f(a: string): Ref<A>;\nfunction f(a: number): Ref<B>;\nfunction f(a: unknown): Ref<C> {}",
    );
    let merged = env.value_symbols["f"].merged_signatures();
    assert_eq!(merged.len(), 3);
    for (expected_ordinal, fact) in merged.iter().enumerate() {
        let ordinal = expected_ordinal as u32;
        let param_ty = fact.parameters[0]
            .ty
            .as_ref()
            .expect("authored positional annotation mints a slot");
        assert_eq!(
            &*param_ty.path,
            &[
                TypeBodyPathStep::ValueSignature { ordinal },
                TypeBodyPathStep::FunctionParam { ordinal: 0 },
            ],
            "signature {expected_ordinal} must carry its group ordinal"
        );
        let FunctionReturnSource::Declared(FunctionReturnLocator::Authored(return_ty)) =
            &fact.return_source
        else {
            panic!("authored return annotation mints a slot");
        };
        assert_eq!(
            &*return_ty.path,
            &[
                TypeBodyPathStep::ValueSignature { ordinal },
                TypeBodyPathStep::FunctionReturn,
            ],
            "signature {expected_ordinal} return slot must carry its group ordinal"
        );
        let AuthoredReferenceHeadFact::Bare { local_name, args } = &fact.return_reference_head
        else {
            panic!(
                "an authored `Ref<…>` return must mint a bare head, got {:?}",
                fact.return_reference_head
            );
        };
        assert_eq!(local_name.as_ref(), "Ref");
        assert_eq!(args.len(), 1, "one authored type argument");
        let AuthoredReferenceArgLocator::Value(arg) = &args[0] else {
            panic!("a value-space signature return head carries a value arg locator");
        };
        assert_eq!(
            &*arg.path,
            &[
                TypeBodyPathStep::ValueSignature { ordinal },
                TypeBodyPathStep::FunctionReturn,
            ],
            "signature {expected_ordinal} return HEAD argument locator must be rebased \
             to its group ordinal — an unrebased head addresses the wrong overload"
        );
        assert_eq!(arg.arg_index, 0);
        assert_eq!(arg.anchor.symbol.as_ref(), "f");
        assert_eq!(arg.anchor.space, LocatorSymbolSpace::Value);
    }
    // The trailing implementation carries the visibility flag; the bodiless
    // overloads do not.
    assert!(!merged[0].has_implementation_body);
    assert!(!merged[1].has_implementation_body);
    assert!(merged[2].has_implementation_body);
}

#[test]
fn inferred_return_mints_unavailable_not_a_fabricated_head() {
    // The mint GATE. `return_ty` mints a replay locator whenever the lowering
    // produced a return carrier — INCLUDING an inferred return — so a head
    // minted from that carrier without consulting `has_authored_return` would
    // publish authored route evidence for a return the author never wrote.
    //
    // `return maybe as Ref<number>` infers the asserted type, so the inferred
    // carrier is literally `Ref<number>`: the ungated mint produces
    // `Bare { local_name: "Ref" }` and this test REDs.
    let inferred = parse_and_build_env("function getRef() { return maybe as Ref<number>; }");
    let inferred_fact = &inferred.value_symbols["getRef"].merged_signatures()[0];
    assert!(
        !matches!(inferred_fact.return_source, FunctionReturnSource::Absent),
        "the inferred return still mints its replay locator — the trap this gate closes"
    );
    assert_eq!(
        inferred_fact.return_reference_head,
        AuthoredReferenceHeadFact::Unavailable,
        "an INFERRED return must publish `Unavailable`, never a fabricated authored head"
    );

    // Authored control: the same shape WITH the annotation mints the head.
    let authored =
        parse_and_build_env("function getRef(): Ref<number> { return maybe as Ref<number>; }");
    let authored_fact = &authored.value_symbols["getRef"].merged_signatures()[0];
    let AuthoredReferenceHeadFact::Bare { local_name, args } = &authored_fact.return_reference_head
    else {
        panic!(
            "an authored `Ref<number>` return must mint a bare head, got {:?}",
            authored_fact.return_reference_head
        );
    };
    assert_eq!(local_name.as_ref(), "Ref");
    assert_eq!(args.len(), 1);

    // An authored NON-reference return is `NotReference` — distinguishable from
    // both the inferred (`Unavailable`) and the reference (`Bare`) states.
    let primitive = parse_and_build_env("function plain(): string { return ''; }");
    assert_eq!(
        primitive.value_symbols["plain"].merged_signatures()[0].return_reference_head,
        AuthoredReferenceHeadFact::NotReference,
        "an authored non-reference return is a complete non-reference fact"
    );

    // An OBJECT-MEMBER method's return head is `Unavailable` by the same gate
    // (`member_signature_fact` passes `has_authored_return: false`) — the
    // structural T-A6/T-A7 boundary, not a special case.
    let member = parse_and_build_env(
        "class Service { static getRef(): Ref<number> { return maybe as Ref<number>; } }",
    );
    let member_fact = static_class_method_fact(&member, "Service", "getRef");
    assert_eq!(
        member_fact.return_reference_head,
        AuthoredReferenceHeadFact::Unavailable,
        "an object-member method return position mints NO authored head in this unit"
    );
}

#[test]
fn extracts_async_function() {
    let env = parse_and_build_env("async function fetchData(): Promise<string> { return '' }");
    let decl = env.value_symbols["fetchData"].primary();
    assert_eq!(decl.kind, ValueDeclKind::AsyncFunction);
}

// =============================================================================
// Variable extraction
// =============================================================================

#[test]
fn extracts_const_with_type_annotation() {
    let source = "const MAX_SIZE: number = 100";
    let env = parse_and_build_env(source);
    assert!(env.value_symbols.contains_key("MAX_SIZE"));
    let decl = env.value_symbols["MAX_SIZE"].primary();
    assert_eq!(decl.kind, ValueDeclKind::Const);

    // TRANSIENT lowering: the authored annotation typed IR.
    let parts = lowered(source);
    assert_eq!(
        parts
            .value_decl("MAX_SIZE")
            .expect("lowered")
            .type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::Number))
    );

    // STORED fact: an AUTHORED annotation classifies Direct and carries its
    // decl-body source (the value-space whole-decl slot).
    assert_eq!(
        decl.type_annotation.classification,
        ValueAnnotationClass::Direct
    );
    match &decl.type_annotation.annotation {
        Some(SemanticTypeSource::Authored(AuthoredBodyLocator::DeclBody(slot))) => {
            assert_eq!(&*slot.anchor.canonical_id, FIXTURE_CANONICAL);
            assert_eq!(&*slot.anchor.symbol, "MAX_SIZE");
            assert_eq!(slot.anchor.space, LocatorSymbolSpace::Value);
            assert!(slot.path.is_empty());
        }
        other => panic!("authored annotation must carry the decl-body source, got {other:?}"),
    }
}

#[test]
fn extracts_const_arrow_function() {
    let parts = lowered("const add = (a: number, b: number): number => a + b");
    let decl = parts.value_decl("add").expect("lowered add");
    assert!(!decl.signatures.is_empty());
    let sig = decl.signatures.first().unwrap();
    assert_eq!(sig.parameters.len(), 2);
    assert_eq!(
        sig.return_type,
        Some(TypeExpr::Primitive(PrimitiveName::Number))
    );
}

#[test]
fn extracts_const_object_literal() {
    let source = r#"const defaults = { theme: "dark", debug: false }"#;
    let parts = lowered(source);
    let decl = parts.value_decl("defaults").expect("lowered defaults");
    assert!(decl.object_shape.is_some());
    let shape = decl.object_shape.as_ref().unwrap();
    assert_eq!(shape.properties.len(), 2);

    // STORED fact: the object-shape fact mirrors the two members; each member
    // value locator addresses its own shape ordinal under the value anchor.
    let env = parse_and_build_env(source);
    let stored = env.value_symbols["defaults"]
        .primary()
        .object_shape
        .as_ref()
        .expect("stored shape fact");
    assert_eq!(stored.members.len(), 2);
    let theme = match &stored.members[0] {
        verter_type_expr::facts::ObjectMemberFact::Property(p) => p,
        other => panic!("expected property fact, got {other:?}"),
    };
    assert_eq!(theme.string_name().expect("string-key fixture"), "theme");
    assert_eq!(&*theme.ty.anchor.symbol, "defaults");
    assert_eq!(
        &*theme.ty.path,
        &[
            TypeBodyPathStep::Member { ordinal: 0 },
            TypeBodyPathStep::MemberValue,
        ],
    );
}

#[test]
fn extracts_const_asserted_object_literal_without_degrading_to_unknown_const() {
    let parts = lowered(r#"const theme = { color: { primary: "" } } as const"#);
    let decl = parts.value_decl("theme").expect("lowered theme");

    assert!(
        decl.object_shape.is_some(),
        "const assertions should preserve the underlying object literal shape"
    );
    assert!(
        matches!(decl.type_annotation, Some(TypeExpr::Object(_))),
        "const assertions should infer the object literal type instead of an opaque const marker, got {:?}",
        decl.type_annotation
    );
}

#[test]
fn extracts_let_variable() {
    let env = parse_and_build_env("let count: number = 0");
    let decl = env.value_symbols["count"].primary();
    assert_eq!(decl.kind, ValueDeclKind::Let);
}

#[test]
fn infers_non_empty_array_element_types() {
    let parts = lowered("const items = [1, 2, 3]");
    let decl = parts.value_decl("items").expect("lowered items");
    let Some(TypeExpr::Array { element, .. }) = decl.type_annotation.as_ref() else {
        panic!(
            "expected inferred array type, got {:?}",
            decl.type_annotation
        );
    };

    assert!(
        !matches!(element.as_ref(), TypeExpr::Primitive(PrimitiveName::Any)),
        "non-empty arrays should not infer Array<any>"
    );
    match element.as_ref() {
        TypeExpr::Primitive(PrimitiveName::Number) => {}
        TypeExpr::Literal(LiteralValue::Number(_)) => {}
        TypeExpr::Union(members) => {
            assert!(
                members.iter().all(|member| matches!(
                    member,
                    TypeExpr::Literal(LiteralValue::Number(_))
                        | TypeExpr::Primitive(PrimitiveName::Number)
                )),
                "array element union should stay numeric, got {members:?}"
            );
        }
        other => panic!("expected numeric element type, got {other:?}"),
    }
}

#[test]
fn infers_mixed_array_element_union() {
    let parts = lowered(r#"const mixed = [1, "hello", true]"#);
    let decl = parts.value_decl("mixed").expect("lowered mixed");
    let Some(TypeExpr::Array { element, .. }) = decl.type_annotation.as_ref() else {
        panic!(
            "expected inferred array type, got {:?}",
            decl.type_annotation
        );
    };

    let TypeExpr::Union(members) = element.as_ref() else {
        panic!("mixed arrays should infer a union element type, got {element:?}");
    };
    assert!(
        members.iter().any(|member| matches!(
            member,
            TypeExpr::Literal(LiteralValue::Number(_)) | TypeExpr::Primitive(PrimitiveName::Number)
        )),
        "mixed array should include a numeric branch"
    );
    assert!(
        members.iter().any(|member| matches!(
            member,
            TypeExpr::Literal(LiteralValue::String(value)) if value == "hello"
        ) || matches!(
            member,
            TypeExpr::Primitive(PrimitiveName::String)
        )),
        "mixed array should include a string branch"
    );
    assert!(
        members.iter().any(|member| matches!(
            member,
            TypeExpr::Literal(LiteralValue::Boolean(true))
                | TypeExpr::Primitive(PrimitiveName::Boolean)
        )),
        "mixed array should include a boolean branch"
    );
    assert!(
        !members
            .iter()
            .any(|member| matches!(member, TypeExpr::Primitive(PrimitiveName::Any))),
        "mixed arrays should not keep any once element types are known"
    );
}

#[test]
fn infers_array_spread_literal_element_types() {
    let parts = lowered(r#"const mixed = [...[1, 2], "hello"]"#);
    let decl = parts.value_decl("mixed").expect("lowered mixed");
    let Some(TypeExpr::Array { element, .. }) = decl.type_annotation.as_ref() else {
        panic!(
            "expected inferred array type, got {:?}",
            decl.type_annotation
        );
    };

    let TypeExpr::Union(members) = element.as_ref() else {
        panic!("array spread literal should infer a union element type, got {element:?}");
    };
    assert!(
        members.iter().any(|member| matches!(
            member,
            TypeExpr::Literal(LiteralValue::Number(_)) | TypeExpr::Primitive(PrimitiveName::Number)
        )),
        "spread literal array should contribute numeric element types"
    );
    assert!(
        members.iter().any(|member| matches!(
            member,
            TypeExpr::Literal(LiteralValue::String(value)) if value == "hello"
        ) || matches!(
            member,
            TypeExpr::Primitive(PrimitiveName::String)
        )),
        "array literal should retain the non-spread string branch"
    );
}

#[test]
fn empty_array_stays_any_array() {
    let parts = lowered("const empty = []");
    let decl = parts.value_decl("empty").expect("lowered empty");

    assert_eq!(
        decl.type_annotation,
        Some(TypeExpr::Array {
            element: Arc::new(TypeExpr::Primitive(PrimitiveName::Any)),
            readonly: false,
        })
    );
}

#[test]
fn infers_template_literal_with_expressions_as_string() {
    let parts = lowered(r#"const name = "world"; const label = `hello ${name}`"#);
    let decl = parts.value_decl("label").expect("lowered label");

    assert_eq!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::String))
    );
    assert_ne!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::Any)),
        "template literals with expressions should not fall back to any"
    );
}

#[test]
fn const_preserves_literal_initializer_type() {
    let source = r#"const greeting = "hello""#;
    let parts = lowered(source);
    let decl = parts.value_decl("greeting").expect("lowered greeting");

    assert_eq!(
        decl.type_annotation,
        Some(TypeExpr::string_literal("hello"))
    );
    assert_ne!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::String)),
        "const literal initializers should remain literal types"
    );

    // STORED fact: an INFERRED trivially-closed literal is carried as the
    // closed leaf source (never a fabricated authored locator).
    let env = parse_and_build_env(source);
    let fact = &env.value_symbols["greeting"].primary().type_annotation;
    assert_eq!(fact.classification, ValueAnnotationClass::Direct);
    assert_eq!(
        fact.annotation,
        Some(SemanticTypeSource::Closed(ClosedTypeFact::Leaf(
            LeafTypeFact::StringLiteral("hello".to_string())
        ))),
    );
}

#[test]
fn let_widens_string_literal_initializer() {
    let parts = lowered(r#"let greeting = "hello""#);
    let decl = parts.value_decl("greeting").expect("lowered greeting");

    assert_eq!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::String))
    );
    assert_ne!(
        decl.type_annotation,
        Some(TypeExpr::string_literal("hello")),
        "let string initializers should widen away from literal types"
    );
}

#[test]
fn let_widens_number_literal_initializer() {
    let parts = lowered("let count = 42");
    let decl = parts.value_decl("count").expect("lowered count");

    assert_eq!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::Number))
    );
    assert_ne!(
        decl.type_annotation,
        Some(TypeExpr::number_literal(42.0)),
        "let number initializers should widen away from literal types"
    );
}

#[test]
fn let_widens_boolean_literal_initializer() {
    let parts = lowered("let enabled = true");
    let decl = parts.value_decl("enabled").expect("lowered enabled");

    assert_eq!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::Boolean))
    );
    assert_ne!(
        decl.type_annotation,
        Some(TypeExpr::boolean_literal(true)),
        "let boolean initializers should widen away from literal types"
    );
}

#[test]
fn var_widens_string_literal_initializer() {
    let parts = lowered(r#"var greeting = "hello""#);
    let decl = parts.value_decl("greeting").expect("lowered greeting");

    assert_eq!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::String))
    );
    assert_ne!(
        decl.type_annotation,
        Some(TypeExpr::string_literal("hello")),
        "var string initializers should widen away from literal types"
    );
}

/// A `let` whose initializer is a constructor-type assertion
/// (`value as new () => { kind: "x" }`) is typed as the asserted type: a
/// literal written in a type is regular, so the constructor's return keeps
/// its `"x"` member as the checker does (`new () => { kind: "x"; }`), and
/// the node stays a `ConstructorType` (never flattened to `Function`).
#[test]
fn let_keeps_asserted_constructor_type_return_literal_members() {
    let parts = lowered(r#"let C = value as new () => { kind: "x" }"#);
    let decl = parts.value_decl("C").expect("lowered C");

    let Some(TypeExpr::ConstructorType(function)) = decl.type_annotation.as_ref() else {
        panic!(
            "constructor-type assertion must preserve the ConstructorType variant (never flatten to Function), got {:?}",
            decl.type_annotation
        );
    };
    let Some(return_type) = function.return_type.as_ref() else {
        panic!("constructor type must carry a return type");
    };
    let TypeExpr::Object(obj) = return_type.as_ref() else {
        panic!(
            "constructor return type must remain an object, got {:?}",
            return_type
        );
    };
    let kind_ty = obj.properties.iter().find_map(|member| match member {
        ObjectMember::Property(prop)
            if prop.string_name().expect("string-key fixture") == "kind" =>
        {
            Some(&prop.ty)
        }
        _ => None,
    });
    assert_eq!(
        kind_ty,
        Some(&TypeExpr::string_literal("x")),
        "an asserted constructor-return literal member is regular and keeps its literal"
    );
}

/// The FUNCTION-type equivalent of
/// `let_keeps_asserted_constructor_type_return_literal_members`: an
/// asserted function type keeps its return's literal member
/// (`() => { kind: "x"; }`).
#[test]
fn let_keeps_asserted_function_type_return_literal_members() {
    let parts = lowered(r#"let F = value as () => { kind: "x" }"#);
    let decl = parts.value_decl("F").expect("lowered F");

    let Some(TypeExpr::Function(function)) = decl.type_annotation.as_ref() else {
        panic!(
            "function-type assertion must remain a Function, got {:?}",
            decl.type_annotation
        );
    };
    let return_type = function.return_type.as_ref().expect("function return type");
    let TypeExpr::Object(obj) = return_type.as_ref() else {
        panic!("function return type must remain an object, got {return_type:?}");
    };
    let kind_ty = obj.properties.iter().find_map(|member| match member {
        ObjectMember::Property(prop)
            if prop.string_name().expect("string-key fixture") == "kind" =>
        {
            Some(&prop.ty)
        }
        _ => None,
    });
    assert_eq!(
        kind_ty,
        Some(&TypeExpr::string_literal("x")),
        "an asserted function-return literal member is regular and keeps its literal"
    );
}

#[test]
fn let_widens_nested_object_literal_properties() {
    let parts = lowered(r#"let settings = { mode: "dark", nested: { count: 1 } }"#);
    let decl = parts.value_decl("settings").expect("lowered settings");
    let Some(TypeExpr::Object(obj)) = decl.type_annotation.as_ref() else {
        panic!(
            "expected object type for let object initializer, got {:?}",
            decl.type_annotation
        );
    };

    let mode_ty = obj.properties.iter().find_map(|member| match member {
        ObjectMember::Property(prop)
            if prop.string_name().expect("string-key fixture") == "mode" =>
        {
            Some(&prop.ty)
        }
        _ => None,
    });
    assert_eq!(mode_ty, Some(&TypeExpr::Primitive(PrimitiveName::String)));

    let nested_ty = obj.properties.iter().find_map(|member| match member {
        ObjectMember::Property(prop)
            if prop.string_name().expect("string-key fixture") == "nested" =>
        {
            Some(&prop.ty)
        }
        _ => None,
    });
    let Some(TypeExpr::Object(nested)) = nested_ty else {
        panic!("expected nested object property, got {nested_ty:?}");
    };
    let count_ty = nested.properties.iter().find_map(|member| match member {
        ObjectMember::Property(prop)
            if prop.string_name().expect("string-key fixture") == "count" =>
        {
            Some(&prop.ty)
        }
        _ => None,
    });
    assert_eq!(count_ty, Some(&TypeExpr::Primitive(PrimitiveName::Number)));
}

#[test]
fn let_widens_array_element_literals() {
    let parts = lowered("let flags = [true, false]");
    let decl = parts.value_decl("flags").expect("lowered flags");
    let Some(TypeExpr::Array { element, .. }) = decl.type_annotation.as_ref() else {
        panic!(
            "expected array type for let array initializer, got {:?}",
            decl.type_annotation
        );
    };

    assert_eq!(
        element.as_ref(),
        &TypeExpr::Primitive(PrimitiveName::Boolean)
    );
}

// =============================================================================
// satisfies expression inference
// =============================================================================

/// A `satisfies` object literal is contextually typed by its `satisfies`
/// type, which decides the literals its members keep (`{ x: 1 } satisfies
/// { x: number }` is `{ x: number }`, `satisfies { x: 1 }` keeps `1`):
/// the declaration stores no syntactic type and is served as its
/// evaluated initializer, as an initializer whose methods need the
/// context is.
#[test]
fn satisfies_object_initializer_is_served_as_its_evaluated_value() {
    let source = r#"const config = { x: 1, y: "hello" } satisfies { x: number; y: string }"#;
    let parts = lowered(source);
    let decl = parts.value_decl("config").expect("lowered config");
    assert_eq!(decl.type_annotation, None);
    assert_eq!(
        decl.expression_source_offset,
        source.find('{').map(|offset| offset as u32)
    );
}

#[test]
fn satisfies_does_not_use_annotation_type() {
    // When using satisfies, the expression type should win, not the annotation
    let parts = lowered(r#"const label = "hello" satisfies string"#);
    let decl = parts.value_decl("label").expect("lowered label");

    // Should be the literal "hello", not widened string
    assert_eq!(
        decl.type_annotation,
        Some(TypeExpr::string_literal("hello")),
        "satisfies should preserve the value's literal type"
    );
    assert_ne!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::String)),
        "satisfies should not widen to the annotation type"
    );
}

// =============================================================================
// Object spread in extract_object_literal
// =============================================================================

#[test]
fn object_spread_identifier_keeps_operand_as_ordered_entry() {
    let parts = lowered(r#"const extended = { ...base, extra: true }"#);
    let decl = parts.value_decl("extended").expect("lowered extended");

    // The spread source is never lost: it rides an ordered `Spread` entry
    // holding `typeof base`, BEFORE the direct member `extra`.
    let Some(TypeExpr::Object(obj)) = decl.type_annotation.as_ref() else {
        panic!(
            "expected the ordered spread-bearing Object IR, got {:?}",
            decl.type_annotation
        );
    };
    assert_eq!(obj.properties.len(), 2);
    assert!(
        matches!(&obj.properties[0], ObjectMember::Spread(s) if matches!(&s.ty, TypeExpr::TypeOf(_))),
        "entry 0 must carry the spread operand as `typeof base`, got {:?}",
        obj.properties[0]
    );
    assert!(
        matches!(&obj.properties[1], ObjectMember::Property(p) if p.string_name().expect("string-key fixture") == "extra"),
        "entry 1 must be the direct member `extra`, got {:?}",
        obj.properties[1]
    );
}

#[test]
fn object_spread_inline_literal_stays_a_pre_fold_entry() {
    let parts = lowered(r#"const merged = { ...{ a: 1, b: 2 }, c: 3 }"#);
    let decl = parts.value_decl("merged").expect("lowered merged");

    // The producer does NOT fold: the inline operand's members stay on the
    // operand's own object inside the ordered `Spread` entry (the shared
    // spread materializer merges at graph-lowering time).
    let Some(TypeExpr::Object(obj)) = decl.type_annotation.as_ref() else {
        panic!(
            "expected the ordered spread-bearing Object IR, got {:?}",
            decl.type_annotation
        );
    };
    assert_eq!(obj.properties.len(), 2, "spread entry + direct member `c`");
    let ObjectMember::Spread(spread) = &obj.properties[0] else {
        panic!(
            "entry 0 must be the inline spread, got {:?}",
            obj.properties[0]
        );
    };
    let TypeExpr::Object(operand) = &spread.ty else {
        panic!("operand keeps its own object type, got {:?}", spread.ty);
    };
    let operand_names: Vec<&str> = operand
        .properties
        .iter()
        .filter_map(|m| match m {
            ObjectMember::Property(p) => Some(p.string_name().expect("string-key fixture")),
            _ => None,
        })
        .collect();
    assert_eq!(
        operand_names,
        ["a", "b"],
        "operand members preserved on the operand"
    );
    assert!(
        matches!(&obj.properties[1], ObjectMember::Property(p) if p.string_name().expect("string-key fixture") == "c"),
        "the direct member `c` follows the spread in source order"
    );
}

#[test]
fn object_spread_later_property_overrides_spread_property() {
    let parts = lowered(r#"const merged = { ...{ a: 1 }, a: "override" }"#);
    let decl = parts.value_decl("merged").expect("lowered merged");

    let Some(TypeExpr::Object(obj)) = decl.type_annotation.as_ref() else {
        panic!(
            "expected object type for merged spread override, got {:?}",
            decl.type_annotation
        );
    };

    let props: Vec<_> = obj
        .properties
        .iter()
        .filter_map(|member| match member {
            ObjectMember::Property(prop)
                if prop.string_name().expect("string-key fixture") == "a" =>
            {
                Some(&prop.ty)
            }
            _ => None,
        })
        .collect();

    assert_eq!(
        props.len(),
        1,
        "later explicit properties should replace earlier spread properties"
    );
    // The later explicit `a: "override"` wins (a STRING, not the spread's
    // number `a: 1`) and — as a fresh object-literal property with no
    // `as const` — widens to its primitive `string` (TS object-literal
    // widening). The string-vs-number discrimination still proves override
    // precedence.
    assert_eq!(props[0], &TypeExpr::Primitive(PrimitiveName::String));
}

#[test]
fn object_spread_later_spread_override_is_the_folds_decision() {
    let parts = lowered(r#"const merged = { a: 1, ...{ a: "override" } }"#);
    let decl = parts.value_decl("merged").expect("lowered merged");

    // The producer preserves BOTH sides in source order — the direct `a`
    // BEFORE the overriding spread — so the fold (not the producer) applies
    // the required-spread-wins rule with the operand's `string`.
    let Some(TypeExpr::Object(obj)) = decl.type_annotation.as_ref() else {
        panic!(
            "expected the ordered spread-bearing Object IR, got {:?}",
            decl.type_annotation
        );
    };
    assert_eq!(obj.properties.len(), 2);
    assert!(
        matches!(&obj.properties[0], ObjectMember::Property(p) if p.string_name().expect("string-key fixture") == "a"
            && p.ty == TypeExpr::Primitive(PrimitiveName::Number)),
        "entry 0 is the direct `a: number`, got {:?}",
        obj.properties[0]
    );
    let ObjectMember::Spread(spread) = &obj.properties[1] else {
        panic!(
            "entry 1 must be the overriding spread, got {:?}",
            obj.properties[1]
        );
    };
    let TypeExpr::Object(operand) = &spread.ty else {
        panic!("operand keeps its own object type, got {:?}", spread.ty);
    };
    assert!(
        matches!(&operand.properties[0], ObjectMember::Property(p) if p.string_name().expect("string-key fixture") == "a"
            && p.ty == TypeExpr::Primitive(PrimitiveName::String)),
        "the operand's `a: string` is preserved for the fold to apply"
    );
}

// =============================================================================
// MemberExpression inference
// =============================================================================

#[test]
fn static_member_expression_infers_typeof_path() {
    let source = r#"const value = obj.foo"#;
    let parts = lowered(source);
    let decl = parts.value_decl("value").expect("lowered value");

    match decl.type_annotation.as_ref() {
        Some(TypeExpr::TypeOf(vr)) => {
            assert_eq!(
                vr.path,
                vec!["obj".to_string(), "foo".to_string()],
                "static member expression should produce typeof with dotted path"
            );
        }
        other => panic!("expected TypeOf with path [obj, foo], got {other:?}"),
    }
    assert_ne!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::Any)),
        "member expression should not degrade to any"
    );

    // STORED fact: a MULTI-HOP `typeof obj.foo` is a member projection, not a
    // value-alias peel — no peel target is stored (the B5 termination-parity
    // seam).
    let env = parse_and_build_env(source);
    let fact = &env.value_symbols["value"].primary().type_annotation;
    assert_eq!(fact.classification, ValueAnnotationClass::Direct);
    assert_eq!(fact.typeof_alias_target, None);
}

#[test]
fn single_hop_value_alias_stores_typeof_peel_target() {
    // `const alias = source` infers `typeof source` — a SINGLE-HOP non-self
    // value peel. The stored annotation fact must carry the precomputed peel
    // target (`typeof_alias_target = Some(source @ producing canonical)`) and
    // classify `TypeOfAlias` — the exact three-condition rule the shared
    // `value_type_annotation_fact` producer owns. Discriminators: the multi-hop
    // case above stores None; the SELF-hop case below breaks the peel.
    let env = parse_and_build_env("const alias = source");
    let fact = &env.value_symbols["alias"].primary().type_annotation;
    assert_eq!(fact.classification, ValueAnnotationClass::TypeOfAlias);
    let target = fact
        .typeof_alias_target
        .as_ref()
        .expect("single-hop non-self typeof stores the peel target");
    assert_eq!(&*target.canonical_id, FIXTURE_CANONICAL);
    assert_eq!(&*target.symbol, "source");
    assert!(target.member_path.is_empty());

    // SELF-REFERENCE BREAK: `const own: typeof own` must NOT produce a follow
    // edge — the Some/None decision IS the termination guard.
    let env = parse_and_build_env("const own: typeof own = x");
    let fact = &env.value_symbols["own"].primary().type_annotation;
    assert_eq!(fact.classification, ValueAnnotationClass::Direct);
    assert_eq!(fact.typeof_alias_target, None, "self-peel must break");
}

#[test]
fn nested_member_expression_infers_deep_typeof_path() {
    let parts = lowered(r#"const value = a.b.c"#);
    let decl = parts.value_decl("value").expect("lowered value");

    match decl.type_annotation.as_ref() {
        Some(TypeExpr::TypeOf(vr)) => {
            assert_eq!(
                vr.path,
                vec!["a".to_string(), "b".to_string(), "c".to_string()],
                "nested member expression should produce typeof with full path"
            );
        }
        other => panic!("expected TypeOf with path [a, b, c], got {other:?}"),
    }
}

#[test]
fn member_on_call_expression_degrades_to_any() {
    // fn().prop — the root is a CallExpression, not an Identifier, so we can't build a simple path
    let parts = lowered(r#"const value = getObj().prop"#);
    let decl = parts.value_decl("value").expect("lowered value");

    // Should not produce a broken partial path like ["prop"] without the root
    // Any or None is acceptable — the key assertion is no broken partial path.
    if let Some(TypeExpr::TypeOf(vr)) = decl.type_annotation.as_ref() {
        panic!(
            "call-rooted member path should not produce TypeOf, got path {:?}",
            vr.path
        );
    }
}

// =============================================================================
// CallExpression inference
// =============================================================================

#[test]
fn call_bearing_initializer_uses_an_indexed_semantic_expression_source() {
    let parts = lowered(r#"const result = someFunction()"#);
    let decl = parts.value_decl("result").expect("lowered result");
    assert_eq!(decl.type_annotation, None);
    assert_eq!(
        decl.expression_source_offset,
        Some(15),
        "the initializer root is the indexed program identity"
    );

    let env = parse_and_build_env(r#"const result = someFunction()"#);
    let fact = &env.value_symbols["result"].primary().type_annotation;
    assert!(matches!(
        fact.expression_source,
        Some(SemanticExpressionSource::ProgramExpression(ref point))
            if point.canonical_id.as_ref() == FIXTURE_CANONICAL && point.offset == 15
    ));
    assert_eq!(fact.annotation, None);
}

#[test]
fn indexed_call_ir_preserves_nested_calls_and_rebases_program_points() {
    let source = "make(id())";
    let allocator = oxc_allocator::Allocator::default();
    let expression =
        verter_parser::oxc_parse::Parser::new(&allocator, source, oxc_span::SourceType::ts())
            .parse_expression()
            .expect("fixture expression");
    let mut indexed =
        crate::analysis::type_eval_build::lower_indexed_value_expression(&expression, source);
    crate::analysis::type_eval_build::offset_indexed_value_expression(&mut indexed, 40);
    let crate::analysis::type_eval_build::IndexedValueExpression::Call(call) = indexed else {
        panic!("direct call must stay explicit indexed call IR");
    };
    assert_eq!(call.point, 40);
    assert_eq!(call.args[0].point, 45);
    assert!(matches!(
        &call.args[0].expression,
        crate::analysis::type_eval_build::IndexedValueExpression::Call(nested)
            if nested.point == 45
    ));
}

/// An angle-bracket const assertion (`<const>"a"`) pins the literal it
/// asserts exactly as `"a" as const` does: a call argument's nested
/// position records the asserted literal as a regular contributor, never
/// the lowered `const` type name.
#[test]
fn angle_bracket_const_assertion_pins_an_argument_literal_like_as_const() {
    fn provenance(source: &str) -> Option<Arc<verter_type_expr::IndexedLiteralProvenance>> {
        let allocator = oxc_allocator::Allocator::default();
        let expression =
            verter_parser::oxc_parse::Parser::new(&allocator, source, oxc_span::SourceType::ts())
                .parse_expression()
                .expect("fixture expression");
        let crate::analysis::type_eval_build::IndexedValueExpression::Call(call) =
            crate::analysis::type_eval_build::lower_indexed_value_expression(&expression, source)
        else {
            panic!("a direct call lowers to indexed call IR");
        };
        call.args[0].literal_provenance.clone()
    }
    let angle = provenance(r#"f({ v: c ? <const>"a" : "a" })"#);
    let as_const = provenance(r#"f({ v: c ? "a" as const : "a" })"#);
    assert_eq!(angle, as_const);
    let angle = angle.expect("the member records its regular contributor");
    assert!(matches!(
        angle.positions[0].arms[0].regular.as_ref(),
        [verter_type_expr::IndexedRegularLiteralSource::Pinned(TypeExpr::Literal(
            verter_type_expr::LiteralValue::String(value)
        ))] if &**value == "a"
    ));
}

/// A member call on a call's result lowers its callee as a member read off
/// the call before it, which is also its receiver, so the call keeps no
/// separate receiver record: `b.m().m()` is `Call { callee: Member {
/// object: Call(b.m), name: "m" } }`.
#[test]
fn a_member_call_on_a_call_result_reads_its_callee_off_the_call() {
    let source = "b.m().m()";
    let allocator = oxc_allocator::Allocator::default();
    let expression =
        verter_parser::oxc_parse::Parser::new(&allocator, source, oxc_span::SourceType::ts())
            .parse_expression()
            .expect("fixture expression");
    let indexed =
        crate::analysis::type_eval_build::lower_indexed_value_expression(&expression, source);
    let crate::analysis::type_eval_build::IndexedValueExpression::Call(call) = indexed else {
        panic!("the outer call is a call record");
    };
    assert!(
        call.receiver.is_none(),
        "the callee's object is the receiver"
    );
    let crate::analysis::type_eval_build::IndexedValueExpression::Member { object, name } =
        call.callee.as_ref()
    else {
        panic!(
            "the callee is a member read off the inner call: {:?}",
            call.callee
        );
    };
    assert_eq!(name.as_ref(), "m");
    assert!(matches!(
        object.as_ref(),
        crate::analysis::type_eval_build::IndexedValueExpression::Call(inner) if inner.point == 0
    ));
}

/// A receiver chain 10,000 links long lowers, rebases and drops on a 1 MiB
/// thread: each is a walk of an explicit stack, never a native level per
/// link.
#[test]
fn a_receiver_chain_10000_links_long_lowers_rebases_and_drops_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            let source = format!("b{}", ".m()".repeat(10_000));
            let allocator = oxc_allocator::Allocator::default();
            let expression = verter_parser::oxc_parse::Parser::new(
                &allocator,
                &source,
                oxc_span::SourceType::ts(),
            )
            .parse_expression()
            .expect("fixture expression");
            let mut indexed = crate::analysis::type_eval_build::lower_indexed_value_expression(
                &expression,
                &source,
            );
            crate::analysis::type_eval_build::offset_indexed_value_expression(&mut indexed, 7);
            let crate::analysis::type_eval_build::IndexedValueExpression::Call(call) = &indexed
            else {
                panic!("the outer call is a call record");
            };
            assert_eq!(call.point, 7);
            drop(indexed);
        })
        .expect("spawn the lowering thread")
        .join()
        .expect("the chain lowers, rebases and drops");
}

fn indexed_call_with_observed_roots(
    source: &str,
) -> (
    IndexedValueCall,
    Vec<(
        super::type_eval_build::IndexedCallReadSite,
        verter_session_query::analysis::indexed_value::IndexedValueReadRoot,
    )>,
) {
    use super::type_eval_build::{
        lower_indexed_call_expression, lower_indexed_call_expression_with_read_roots,
    };
    let allocator = oxc_allocator::Allocator::default();
    let expression =
        verter_parser::oxc_parse::Parser::new(&allocator, source, oxc_span::SourceType::ts())
            .parse_expression()
            .expect("fixture expression");
    let oxc_ast::ast::Expression::CallExpression(call) = expression else {
        panic!("fixture must be a direct call");
    };
    let ordinary = lower_indexed_call_expression(&call, source);
    let mut roots = Vec::new();
    let observed = lower_indexed_call_expression_with_read_roots(
        &call,
        source,
        &mut |site, root| roots.push((site, root)),
        &[],
    );
    assert_eq!(
        observed, ordinary,
        "observing roots must preserve all IR: {source}"
    );
    (observed, roots)
}

#[test]
fn indexed_call_read_roots_follow_the_actual_value_inference_branch() {
    use super::type_eval_build::IndexedCallReadSite;
    use verter_session_query::analysis::indexed_value::IndexedValueReadRoot;
    for source in [
        "accept(x)",
        "accept(((x)))",
        "accept(x!)",
        "accept(x satisfies unknown)",
        "accept(x as const)",
        "accept(<const>x)",
        "accept(<const>((x as const) satisfies unknown))",
        // Keep the existing indexed unwrap policy: satisfies around an
        // assertion reaches the identifier, unlike a direct assertion.
        "accept((x as string) satisfies unknown)",
    ] {
        let (call, roots) = indexed_call_with_observed_roots(source);
        let start = source.find('x').unwrap() as u32;
        assert_eq!(
            roots,
            vec![(
                IndexedCallReadSite::Argument(0),
                IndexedValueReadRoot::Identifier(verter_span::Span::new(start, start + 1))
            )],
            "{source}"
        );
        assert!(
            matches!(&call.args[0].expression, IndexedValueExpression::Value(TypeExpr::TypeOf(value)) if value.path == ["x"]),
            "{source}"
        );
    }

    for (source, primitive) in [
        ("accept(x as string)", PrimitiveName::String),
        ("accept(<string>x)", PrimitiveName::String),
        ("accept(undefined)", PrimitiveName::Undefined),
    ] {
        let (call, roots) = indexed_call_with_observed_roots(source);
        assert_eq!(
            roots,
            vec![(
                IndexedCallReadSite::Argument(0),
                IndexedValueReadRoot::NonBinding
            )],
            "{source}"
        );
        assert_eq!(
            call.args[0].expression,
            IndexedValueExpression::Value(TypeExpr::Primitive(primitive)),
            "{source}"
        );
    }

    for source in [
        "accept(x.value)",
        "accept({ value: x })",
        "accept(x ? x : x)",
        "accept(other(x))",
        "accept(x + 1)",
    ] {
        let (_, roots) = indexed_call_with_observed_roots(source);
        assert_eq!(
            roots,
            vec![(
                IndexedCallReadSite::Argument(0),
                IndexedValueReadRoot::NonBinding
            )],
            "nested/composite roots must not escape: {source}"
        );
    }
    let (conditional, _) = indexed_call_with_observed_roots("accept(x ? x : x)");
    assert!(matches!(
        &conditional.args[0].expression,
        IndexedValueExpression::Value(TypeExpr::Union(arms))
            if arms.len() == 2 && arms.iter().all(|arm| matches!(arm, TypeExpr::TypeOf(value) if value.path == ["x"]))
    ), "conditional inference retains both existing arms without manufacturing an identifier origin");
}

#[test]
fn indexed_call_source_type_query_is_distinct_from_the_operand() {
    use super::type_eval_build::IndexedCallReadSite;
    use verter_session_query::analysis::indexed_value::IndexedValueReadRoot;
    for source in [
        "accept(other as typeof queried)",
        "accept(((other as typeof queried)))",
        "accept(<typeof queried>other)",
        "accept(<const>(other as typeof queried))",
        "accept(<const>((other as typeof queried) satisfies unknown))",
        "accept(...(other as typeof queried))",
    ] {
        let (call, roots) = indexed_call_with_observed_roots(source);
        let start = source.find("queried").unwrap() as u32;
        assert_eq!(
            roots,
            vec![(
                IndexedCallReadSite::Argument(0),
                IndexedValueReadRoot::SourceTypeQuery(verter_span::Span::new(start, start + 7))
            )],
            "{source}"
        );
        assert!(
            matches!(&call.args[0].expression, IndexedValueExpression::Value(TypeExpr::TypeOf(query)) if query.path == ["queried"] && query.type_args.is_empty()),
            "{source}"
        );
    }
    for source in [
        "accept((other as typeof queried) satisfies unknown)",
        "accept((other as typeof queried) as const)",
    ] {
        let (_, roots) = indexed_call_with_observed_roots(source);
        let start = source.find("other").unwrap() as u32;
        assert_eq!(
            roots,
            vec![(
                IndexedCallReadSite::Argument(0),
                IndexedValueReadRoot::Identifier(verter_span::Span::new(start, start + 5))
            )],
            "existing indexed unwrap precedence: {source}"
        );
    }
    for source in [
        "accept(other as string)",
        "accept(other as (typeof queried))",
        "accept(other as typeof queried.member)",
        "accept(other as typeof queried<string>)",
        "accept(other as { value: typeof queried })",
        "accept(other as typeof queried | number)",
    ] {
        let (_, roots) = indexed_call_with_observed_roots(source);
        assert_eq!(
            roots,
            vec![(
                IndexedCallReadSite::Argument(0),
                IndexedValueReadRoot::NonBinding
            )],
            "whole-query boundary: {source}"
        );
    }
    let source = "(other as typeof queried).method()";
    let (_, roots) = indexed_call_with_observed_roots(source);
    let start = source.find("queried").unwrap() as u32;
    assert_eq!(
        roots,
        vec![(
            IndexedCallReadSite::Receiver,
            IndexedValueReadRoot::SourceTypeQuery(verter_span::Span::new(start, start + 7))
        )]
    );
}

#[test]
fn indexed_call_read_roots_preserve_each_occurrence_and_spread_ordinal() {
    use super::type_eval_build::IndexedCallReadSite;
    use verter_session_query::analysis::indexed_value::IndexedValueReadRoot;
    let source = "accept(x, (x satisfies unknown), undefined, ...x)";
    let (call, roots) = indexed_call_with_observed_roots(source);
    let spans: Vec<_> = source
        .match_indices('x')
        .map(|(start, _)| verter_span::Span::new(start as u32, start as u32 + 1))
        .collect();
    assert_eq!(
        roots,
        vec![
            (
                IndexedCallReadSite::Argument(0),
                IndexedValueReadRoot::Identifier(spans[0])
            ),
            (
                IndexedCallReadSite::Argument(1),
                IndexedValueReadRoot::Identifier(spans[1])
            ),
            (
                IndexedCallReadSite::Argument(2),
                IndexedValueReadRoot::NonBinding
            ),
            (
                IndexedCallReadSite::Argument(3),
                IndexedValueReadRoot::Identifier(spans[2])
            ),
        ]
    );
    assert!(call.args[3].spread);
}

#[test]
fn indexed_call_read_roots_observe_the_actual_member_receiver_once() {
    use super::type_eval_build::IndexedCallReadSite;
    use verter_session_query::analysis::indexed_value::IndexedValueReadRoot;
    for source in [
        "(x satisfies unknown).method(other(x))",
        "(<const>x)[key](other(x))",
    ] {
        let (call, roots) = indexed_call_with_observed_roots(source);
        let start = source.find('x').unwrap() as u32;
        assert!(call.receiver.is_some());
        assert_eq!(
            roots,
            vec![
                (
                    IndexedCallReadSite::Receiver,
                    IndexedValueReadRoot::Identifier(verter_span::Span::new(start, start + 1))
                ),
                (
                    IndexedCallReadSite::Argument(0),
                    IndexedValueReadRoot::NonBinding
                ),
            ],
            "{source}"
        );
    }
    for source in [
        "(x as string).method()",
        "x.value.method()",
        "undefined.method()",
    ] {
        let (call, roots) = indexed_call_with_observed_roots(source);
        assert!(call.receiver.is_some());
        assert_eq!(
            roots,
            vec![(
                IndexedCallReadSite::Receiver,
                IndexedValueReadRoot::NonBinding
            )],
            "{source}"
        );
    }
    let (call, roots) = indexed_call_with_observed_roots("accept()");
    assert!(call.receiver.is_none());
    assert!(roots.is_empty());
}

/// Value-expression inference never FABRICATES a call's answer: a bare
/// call and a call nested inside a compound produce only the honest
/// `ReturnType<typeof …>` carrier (re-resolved later through the shared
/// engine, and refused closed by the flow content's carrier reader) —
/// never a guessed concrete type. An indexed record is how a call reaches
/// the resolver with its arguments intact.
#[test]
fn value_expression_inference_carries_calls_as_the_honest_carrier() {
    fn inferred(source: &str) -> TypeExpr {
        let allocator = oxc_allocator::Allocator::default();
        let expression =
            verter_parser::oxc_parse::Parser::new(&allocator, source, oxc_span::SourceType::ts())
                .parse_expression()
                .expect("fixture expression");
        crate::analysis::type_eval_build::infer_declaration_expression_type(
            &expression,
            source,
            crate::analysis::type_eval_build::TopLevelLiteralPolicy::Preserve,
        )
        .expect("inference stays within budget")
    }

    fn mentions_ref(ty: &TypeExpr, name: &str) -> bool {
        match ty {
            TypeExpr::Ref {
                name: candidate,
                type_arguments,
            } => {
                candidate.as_ref() == name
                    || type_arguments.iter().any(|arg| mentions_ref(arg, name))
            }
            TypeExpr::Union(arms) | TypeExpr::Intersection(arms) => {
                arms.iter().any(|arm| mentions_ref(arm, name))
            }
            TypeExpr::Array { element, .. } => mentions_ref(element, name),
            TypeExpr::Object(object) => object.properties.iter().any(|member| match member {
                ObjectMember::Property(property) => mentions_ref(&property.ty, name),
                _ => false,
            }),
            _ => false,
        }
    }

    // A bare call is the carrier, never a fabricated `any` and never a
    // guessed concrete return type.
    let bare = inferred("fn()");
    assert_eq!(
        bare,
        TypeExpr::Ref {
            name: std::sync::Arc::from("ReturnType"),
            type_arguments: std::sync::Arc::from(vec![TypeExpr::TypeOf(
                verter_type_expr::ValueRef {
                    path: vec!["fn".to_string()],
                    type_args: Vec::new(),
                },
            )]),
        }
    );

    // A call in any nested value position — object member, array element,
    // conditional arm — embeds the same honest carrier and nothing else:
    // the carrier is the ONLY call content, so a consumer that cannot
    // resolve it fails closed instead of publishing a fabricated value.
    for source in ["{ a: fn() }", "[fn()]", "flag ? fn() : other()"] {
        let ty = inferred(source);
        assert!(
            mentions_ref(&ty, "ReturnType"),
            "`{source}` must carry the honest ReturnType carrier, got {ty:?}"
        );
    }

    // The indexed lowering is where a call goes: a direct call is an explicit
    // record, and a call-bearing compound is a TYPED unsupported carrier —
    // never a fabricated value.
    let allocator = oxc_allocator::Allocator::default();
    let compound = verter_parser::oxc_parse::Parser::new(
        &allocator,
        "{ a: fn() }",
        oxc_span::SourceType::ts(),
    )
    .parse_expression()
    .expect("fixture expression");
    assert!(matches!(
        crate::analysis::type_eval_build::lower_indexed_value_expression(&compound, "{ a: fn() }"),
        crate::analysis::type_eval_build::IndexedValueExpression::UnsupportedCall { .. }
    ));
}

#[test]
fn call_result_assertion_remains_authoritative() {
    let parts = lowered("const result = someFunction() as string");
    let decl = parts.value_decl("result").expect("lowered result");
    assert_eq!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::String))
    );
    assert_eq!(decl.expression_source_offset, None);
}

#[test]
fn svelte_runes_state_initializer_preserves_argument_type() {
    let parts = svelte_runes_statement("let count = $state(0)");
    let decl = parts
        .value_decls
        .iter()
        .find(|decl| decl.name == "count")
        .expect("lowered count");
    assert_eq!(
        decl.type_annotation,
        Some(TypeExpr::Primitive(PrimitiveName::Number)),
        "a mutable state binding is the widened type of its initial value"
    );
}

#[test]
fn svelte_runes_explicit_state_type_argument_is_authoritative() {
    let parts = svelte_runes_statement("let item = $state<{ id: string }>({ id: 'x' })");
    let decl = parts
        .value_decls
        .iter()
        .find(|decl| decl.name == "item")
        .expect("lowered item");
    let TypeExpr::Object(object) = decl.type_annotation.as_ref().expect("inferred annotation")
    else {
        panic!(
            "expected the explicit object type, got {:?}",
            decl.type_annotation
        );
    };
    let id = object
        .properties
        .iter()
        .find_map(|member| match member {
            ObjectMember::Property(property)
                if property.string_name().expect("string-key fixture") == "id" =>
            {
                Some(property)
            }
            _ => None,
        })
        .expect("id property");
    assert_eq!(id.ty, TypeExpr::Primitive(PrimitiveName::String));
}

#[test]
fn svelte_rune_nested_call_keeps_the_indexed_initializer_source() {
    let source = "let item = $state(load())";
    let parts = svelte_runes_statement(source);
    let decl = parts
        .value_decls
        .iter()
        .find(|decl| decl.name == "item")
        .expect("lowered item");
    assert_eq!(decl.type_annotation, None);
    assert_eq!(
        decl.expression_source_offset,
        source.find("$state").map(|offset| offset as u32)
    );
}

#[test]
fn ordinary_call_named_state_still_uses_the_indexed_call_source() {
    let parts = lowered("declare function $state<T>(value: T): boolean; let value = $state(0)");
    let decl = parts.value_decl("value").expect("lowered value");
    assert_eq!(decl.type_annotation, None);
    assert!(decl.expression_source_offset.is_some());
}

#[test]
fn svelte_runes_derived_by_uses_the_indexed_callback_return_source() {
    let source = "let doubled = $derived.by(() => id(2))";
    let parts = svelte_runes_statement(source);
    let decl = parts
        .value_decls
        .iter()
        .find(|decl| decl.name == "doubled")
        .expect("lowered doubled");
    assert_eq!(decl.type_annotation, None);
    assert_eq!(
        decl.expression_source_offset,
        source.find("() =>").map(|offset| offset as u32),
        "$derived.by consumes the callback position, not a direct return projection"
    );
}

#[test]
fn method_call_initializer_uses_the_indexed_semantic_expression_source() {
    let source = r#"const result = obj.create()"#;
    let parts = lowered(source);
    let decl = parts.value_decl("result").expect("lowered result");

    assert_eq!(decl.type_annotation, None);
    assert_eq!(decl.expression_source_offset, Some(15));

    // STORED fact: a non-leaf inferred annotation stays classification-only
    // (Direct, no source) — never a fabricated authored locator for a type
    // with no authored `TSType` node; the declaration itself is the demand
    // route.
    let env = parse_and_build_env(source);
    let fact = &env.value_symbols["result"].primary().type_annotation;
    assert_eq!(fact.classification, ValueAnnotationClass::Direct);
    assert_eq!(fact.annotation, None);
    assert!(matches!(
        fact.expression_source,
        Some(SemanticExpressionSource::ProgramExpression(ref point)) if point.offset == 15
    ));
}

// =============================================================================
// Class extraction
// =============================================================================

#[test]
fn extracts_class_as_type_and_value() {
    let source = r#"
        class Widget {
            readonly id: number;
            name?: string;
            constructor(id: number) {}
            render(): void {}
        }
        "#;
    let env = parse_and_build_env(source);
    // Should be in both type and value symbols
    assert!(env.type_symbols.contains_key("Widget"));
    assert!(env.value_symbols.contains_key("Widget"));

    let type_decl = env.type_symbols["Widget"].primary();
    assert_eq!(type_decl.kind, TypeDeclKind::Class);

    let parts = lowered(source);
    let body = &parts.type_decl("Widget").expect("lowered Widget").body;
    match body {
        TypeExpr::Object(obj) => {
            // id, name, render (constructor is not a member)
            assert_eq!(obj.properties.len(), 3);
            let id_prop = obj.properties.iter().find_map(|m| match m {
                ObjectMember::Property(p)
                    if p.string_name().expect("string-key fixture") == "id" =>
                {
                    Some(p)
                }
                _ => None,
            });
            assert!(id_prop.unwrap().readonly);
        }
        _ => panic!("expected object, got {body:?}"),
    }

    let value_decl = env.value_symbols["Widget"].primary();
    assert_eq!(value_decl.kind, ValueDeclKind::Class);
    assert!(!value_decl.signatures.is_empty()); // constructor
}

// =============================================================================
// Export declarations
// =============================================================================

#[test]
fn extracts_exported_types() {
    let env = parse_and_build_env("export type Status = \"active\" | \"inactive\"");
    assert!(env.type_symbols.contains_key("Status"));
}

#[test]
fn extracts_exported_functions() {
    let env = parse_and_build_env("export function helper(): void {}");
    assert!(env.value_symbols.contains_key("helper"));
}

#[test]
fn extracts_exported_interfaces() {
    let env = parse_and_build_env("export interface Config { debug: boolean }");
    assert!(env.type_symbols.contains_key("Config"));
}

#[test]
fn extracts_export_default_object_expression_as_default_value() {
    let source = r#"
        export default {
            item: "item",
            body: "body",
        }
        "#;
    let env = parse_and_build_env(source);
    assert!(
        env.value_symbols.contains_key("default"),
        "export default object should register a synthetic default value"
    );

    let parts = lowered(source);
    let decl = parts.value_decl("default").expect("lowered default value");
    let ty = decl
        .type_annotation
        .as_ref()
        .expect("default export should preserve a lowered type annotation");
    let TypeExpr::Object(obj) = ty else {
        panic!("expected default export type to be an object, got {ty:?}");
    };

    let names: Vec<&str> = obj
        .properties
        .iter()
        .filter_map(|member| match member {
            ObjectMember::Property(prop) => Some(prop.string_name().expect("string-key fixture")),
            _ => None,
        })
        .collect();
    assert!(names.contains(&"item"));
    assert!(names.contains(&"body"));
}

// =============================================================================
// Negative tests
// =============================================================================

#[test]
fn no_type_symbols_for_plain_variables() {
    let env = parse_and_build_env("const x = 42");
    assert!(!env.type_symbols.contains_key("x"));
    assert!(env.value_symbols.contains_key("x"));
}

#[test]
fn no_value_symbols_for_type_aliases() {
    let env = parse_and_build_env("type Foo = string");
    assert!(env.type_symbols.contains_key("Foo"));
    assert!(!env.value_symbols.contains_key("Foo"));
}

#[test]
fn parse_and_build_env_preserves_union_type_aliases_with_local_interface_refs() {
    let source = r#"
export interface St { path: string }
export interface vt { name: string }
type RouteLocationRaw = string | St | vt
export { RouteLocationRaw as Lt, St, vt }
"#;
    let env = parse_and_build_env(source);
    assert!(
        env.type_symbols.contains_key("RouteLocationRaw"),
        "RouteLocationRaw alias should be registered"
    );

    let parts = lowered(source);
    let route = parts
        .type_decl("RouteLocationRaw")
        .expect("lowered RouteLocationRaw");
    let TypeExpr::Union(types) = &route.body else {
        panic!(
            "RouteLocationRaw should stay a union before evaluation, got {:?}",
            route.body
        );
    };
    assert!(
        types
            .iter()
            .any(|ty| matches!(ty, TypeExpr::Primitive(PrimitiveName::String))),
        "RouteLocationRaw should preserve its string branch, got {:?}",
        route.body
    );
    assert!(
        types.iter().any(|ty| {
            matches!(ty, TypeExpr::Ref { name, .. } if name.as_ref() == "St")
                || matches!(
                    ty,
                    TypeExpr::Object(shape)
                        if shape.properties.iter().any(|member| matches!(member, ObjectMember::Property(property) if property.string_name().expect("string-key fixture") == "path"))
                )
        }),
        "RouteLocationRaw should preserve its path-like branch, got {:?}",
        route.body
    );
    assert!(
        types.iter().any(|ty| {
            matches!(ty, TypeExpr::Ref { name, .. } if name.as_ref() == "vt")
                || matches!(
                    ty,
                    TypeExpr::Object(shape)
                        if shape.properties.iter().any(|member| matches!(member, ObjectMember::Property(property) if property.string_name().expect("string-key fixture") == "name"))
                )
        }),
        "RouteLocationRaw should preserve its name-like branch, got {:?}",
        route.body
    );
}

// ───────────────────────────────────────────────────────────────────────────
// Discriminating invariant: `expand_macro_types_impl_with_expander` hands the
// closure each field's AUTHORED payload locator (never a lowered body) and
// stamps the same position onto `ExpandedField.shallow_source`. The closure is
// the dispatch seam: this suite's stand-in returns the authored source, so a
// producer regression that stops threading the locator (or fabricates one)
// fails the position assertions below.
// ───────────────────────────────────────────────────────────────────────────
fn passthrough_expander() -> impl FnMut(
    FieldExpansionContext,
    Option<&verter_type_expr::locators::MacroPayloadLocator>,
) -> ExpansionResult<ExpandedNormalizedExpr> {
    |_ctx, payload| {
        let expr = payload
            .map(|locator| {
                verter_type_expr::facts::SemanticTypeSource::Authored(
                    verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(locator.clone()),
                )
            })
            .unwrap_or_else(|| {
                verter_type_expr::facts::SemanticTypeSource::Closed(
                    verter_type_expr::facts::ClosedTypeFact::Leaf(
                        verter_type_expr::facts::LeafTypeFact::Ref("unresolved".to_string()),
                    ),
                )
            });
        ExpansionResult::exact(ExpandedNormalizedExpr { expr })
    }
}

fn synth_payload(field_index: u32) -> verter_type_expr::locators::MacroPayloadLocator {
    verter_type_expr::locators::MacroPayloadLocator {
        anchor: verter_type_expr::locators::AuthoredAnchor {
            canonical_id: OwnedStr::from(""),
            owner: verter_type_expr::TopLevelOwnerId::ordinary_file(),
            symbol: OwnedStr::from("default"),
            space: verter_type_expr::locators::LocatorSymbolSpace::Value,
        },
        macro_index: 0,
        payload: verter_type_expr::locators::MacroPayloadPosition::Field { field_index },
    }
}

fn make_synth_typed_prop(name: &str, field_index: u32) -> AnalyzedPropField {
    AnalyzedPropField {
        name: name.to_string(),
        is_optional: false,
        span: verter_span::Span::default(),
        // Display text never participates in the typed channel; the payload
        // POSITION is the producer's authored emission.
        type_annotation: Some("garbage<<<unparseable".to_string()),
        payload: Some(synth_payload(field_index)),
        type_expr_scope: Some(TypeExprScope::new("test:fixture")),
        description: None,
        tags: Vec::new(),
        resolution_source: TypeResolutionSource::Rust,
        resolution_error: None,
        declared_in_macro_type_arg: false,
        constructor_bindings: Vec::new(),
    }
}

fn make_synth_typed_emit(name: &str, field_index: u32) -> AnalyzedEmitField {
    AnalyzedEmitField {
        name: name.to_string(),
        span: verter_span::Span::default(),
        call_signature_span: None,
        payload_type: Some("garbage<<<unparseable".to_string()),
        payload: Some(synth_payload(field_index)),
        payload_expr_scope: Some(TypeExprScope::new("test:fixture")),
        description: None,
        tags: Vec::new(),
    }
}

fn make_synth_typed_slot(name: &str, binding_name: &str) -> AnalyzedSlotField {
    AnalyzedSlotField {
        props_anchor: Default::default(),
        name: name.to_string(),
        is_required: false,
        span: verter_span::Span::default(),
        bindings: vec![AnalyzedSlotFieldBinding {
            name: binding_name.to_string(),
            type_annotation: Some("garbage<<<unparseable".to_string()),
            span: verter_span::Span::default(),
            // A nested (slot, binding) position is not addressable by the
            // flat payload vocabulary — bindings carry no payload.
            payload: None,
            binding_expr_scope: None,
        }],
        return_type: None,
        description: None,
        tags: Vec::new(),
        payload: None,
        return_expr_scope: None,
    }
}

fn make_synth_macro(
    kind: AnalyzedMacroKind,
    props: Vec<AnalyzedPropField>,
    emits: Vec<AnalyzedEmitField>,
    slots: Vec<AnalyzedSlotField>,
) -> AnalyzedMacro {
    AnalyzedMacro {
        edit_anchors: Default::default(),
        kind,
        owner: TopLevelOwnerId::ordinary_file(),
        is_type_based: true,
        type_references: Vec::new(),
        binding_name: None,
        model_name: None,
        has_inherit_attrs_false: false,
        component_name: None,
        prop_fields: props,
        emit_fields: emits,
        slot_fields: slots,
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

#[test]
fn expand_macro_types_threads_prop_payload_locator_to_the_closure() {
    let macros = vec![make_synth_macro(
        AnalyzedMacroKind::DefineProps,
        vec![make_synth_typed_prop("foo", 3)],
        Vec::new(),
        Vec::new(),
    )];

    let result = expand_macro_types_impl_with_expander(
        &macros,
        None,
        &[],
        None,
        MacroExpansionScope::Full,
        passthrough_expander(),
    );

    assert_eq!(
        result.props.len(),
        1,
        "the prop field's payload position should drive expansion, got {result:?}"
    );
    // The closure received the field's OWN payload locator (position 3), not a
    // fabricated or renumbered one — the stand-in echoes it as the authored
    // source, so a threading regression shifts the position and fails here.
    assert_eq!(
        result.props[0].authority.source_position(),
        verter_type_expr::facts::SourcePosition::Present(
            verter_type_expr::facts::SemanticTypeSource::Authored(
                verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(synth_payload(3)),
            )
        ),
        "the closure must receive the producer-supplied payload position unchanged"
    );
    assert_eq!(
        result.props[0]
            .authored_evidence
            .as_ref()
            .map(|evidence| evidence.source().locator()),
        Some(&verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(synth_payload(3),)),
        "shallow_source must carry the same authored position"
    );
    assert_eq!(
        result.props[0]
            .authored_evidence
            .as_ref()
            .map(AuthoredTypeEvidence::text),
        Some("garbage<<<unparseable"),
        "raw_type passthrough should preserve the original annotation text"
    );
}

#[test]
fn expand_macro_types_threads_emit_payload_locator_to_the_closure() {
    let macros = vec![make_synth_macro(
        AnalyzedMacroKind::DefineEmits,
        Vec::new(),
        vec![make_synth_typed_emit("update", 1)],
        Vec::new(),
    )];

    let result = expand_macro_types_impl_with_expander(
        &macros,
        None,
        &[],
        None,
        MacroExpansionScope::Full,
        passthrough_expander(),
    );

    assert_eq!(result.emits.len(), 1, "emit should expand from its payload");
    assert_eq!(
        result.emits[0].authority.source_position(),
        verter_type_expr::facts::SourcePosition::Present(
            verter_type_expr::facts::SemanticTypeSource::Authored(
                verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(synth_payload(1)),
            )
        ),
    );
    assert_eq!(
        result.emits[0]
            .authored_evidence
            .as_ref()
            .map(|evidence| evidence.source().locator()),
        Some(&verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(synth_payload(1),)),
    );
}

#[test]
fn expand_macro_types_produces_no_slot_binding_entries_without_payload_positions() {
    // Nested (slot, binding) positions are not addressable by the flat
    // payload vocabulary, so analyzer slot bindings carry no payload and the
    // expander produces NO per-binding entries — the typed binding channel is
    // host-raised. A fabricated position here would be a producer defect.
    let macros = vec![make_synth_macro(
        AnalyzedMacroKind::DefineSlots,
        Vec::new(),
        Vec::new(),
        vec![make_synth_typed_slot("default", "item")],
    )];

    let result = expand_macro_types_impl_with_expander(
        &macros,
        None,
        &[],
        None,
        MacroExpansionScope::Full,
        passthrough_expander(),
    );

    assert!(
        result.slot_bindings.is_empty(),
        "no payload position -> no per-binding expansion entry, got {result:?}"
    );
}

#[test]
fn expand_macro_types_skips_field_when_typed_form_is_absent_or_unknown() {
    // Producer emitted no payload position — the function does NOT fall back
    // to reparsing `type_annotation` text. The expansion vector stays
    // empty.
    let macros = vec![make_synth_macro(
        AnalyzedMacroKind::DefineProps,
        vec![AnalyzedPropField {
            name: "foo".to_string(),
            is_optional: false,
            span: verter_span::Span::default(),
            type_annotation: Some("string".to_string()),
            payload: None,
            type_expr_scope: None,
            description: None,
            tags: Vec::new(),
            resolution_source: TypeResolutionSource::Rust,
            resolution_error: None,
            declared_in_macro_type_arg: false,
            constructor_bindings: Vec::new(),
        }],
        Vec::new(),
        Vec::new(),
    )];

    let result = expand_macro_types_impl_with_expander(
        &macros,
        None,
        &[],
        None,
        MacroExpansionScope::Full,
        passthrough_expander(),
    );

    assert!(
        result.props.is_empty(),
        "no typed form ⇒ no expansion (would have been non-empty if reparse fallback existed); got {result:?}"
    );
}

#[test]
fn expand_macro_types_threads_field_kind_and_path_through_closure() {
    let macros = vec![make_synth_macro(
        AnalyzedMacroKind::DefineProps,
        vec![make_synth_typed_prop("alpha", 0)],
        Vec::new(),
        Vec::new(),
    )];

    let mut captured: Vec<(FieldKind, Vec<String>)> = Vec::new();
    let _ = expand_macro_types_impl_with_expander(
        &macros,
        None,
        &[],
        None,
        MacroExpansionScope::Full,
        |ctx, payload| {
            let path: Vec<String> = ctx
                .output_path
                .iter()
                .map(|seg| match seg {
                    PathSegment::Member(name) => name.to_string(),
                })
                .collect();
            captured.push((ctx.kind, path));
            let expr = payload
                .map(|locator| {
                    verter_type_expr::facts::SemanticTypeSource::Authored(
                        verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(
                            locator.clone(),
                        ),
                    )
                })
                .expect("prop fields carry payload positions");
            ExpansionResult::exact(ExpandedNormalizedExpr { expr })
        },
    );

    assert_eq!(captured, vec![(FieldKind::Prop, vec!["alpha".to_string()])]);
}

// ── `ExpandedField.shallow_source` carries the analyzer-side authored
//    payload position through the expander ──

#[test]
fn expand_macro_types_props_publish_shallow_source_from_prop_payload_position() {
    let macros = vec![make_synth_macro(
        AnalyzedMacroKind::DefineProps,
        vec![make_synth_typed_prop("foo", 2)],
        Vec::new(),
        Vec::new(),
    )];

    let result = expand_macro_types_impl_with_expander(
        &macros,
        None,
        &[],
        None,
        MacroExpansionScope::Full,
        passthrough_expander(),
    );

    assert_eq!(result.props.len(), 1);
    assert_eq!(
        result.props[0]
            .authored_evidence
            .as_ref()
            .map(|evidence| evidence.source().locator()),
        Some(&verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(synth_payload(2),)),
        "shallow_source must surface the analyzer-side authored payload position"
    );
}

#[test]
fn expand_macro_types_emits_publish_shallow_source_from_emit_payload_position() {
    let macros = vec![make_synth_macro(
        AnalyzedMacroKind::DefineEmits,
        Vec::new(),
        vec![make_synth_typed_emit("update", 4)],
        Vec::new(),
    )];

    let result = expand_macro_types_impl_with_expander(
        &macros,
        None,
        &[],
        None,
        MacroExpansionScope::Full,
        passthrough_expander(),
    );

    assert_eq!(result.emits.len(), 1);
    assert_eq!(
        result.emits[0]
            .authored_evidence
            .as_ref()
            .map(|evidence| evidence.source().locator()),
        Some(&verter_type_expr::locators::AuthoredBodyLocator::MacroPayload(synth_payload(4),)),
        "shallow_source must surface the authored payload position for emits"
    );
}

/// R21-F1 c3 discriminating test for the
/// `expand_macro_types_impl_with_expander` propagation step
/// (`AnalyzedPropField → ExpandedField`).
///
/// Constructs an `AnalyzedMacro` with two `AnalyzedPropField` entries:
/// one with `declared_in_macro_type_arg = true` (the parser-side
/// fact for an own-body member of the macro T) and one with `false`
/// (a member reached via heritage from outside the macro T body).
///
/// Asserts the resulting `ExpandedField` entries carry the SAME
/// per-field fact through the expander. If the prop-field push site
/// in `expand_macro_types_impl_with_expander` is reverted to
/// hardcode `declared_in_macro_type_arg: false`, the own-body field's
/// flag collapses to `false` and the assertion FAILS — the test
/// discriminates the c3 fix.
#[test]
fn r21_c3_expand_macro_types_propagates_declared_in_macro_type_arg_per_field() {
    // Build two AnalyzedPropFields differing only in the structural
    // own-body flag.
    let mut own_body = make_synth_typed_prop("own_body", 0);
    own_body.declared_in_macro_type_arg = true;

    let mut heritage = make_synth_typed_prop("heritage", 1);
    heritage.declared_in_macro_type_arg = false;

    let macros = vec![make_synth_macro(
        AnalyzedMacroKind::DefineProps,
        vec![own_body, heritage],
        Vec::new(),
        Vec::new(),
    )];

    let result = expand_macro_types_impl_with_expander(
        &macros,
        None,
        &[],
        None,
        MacroExpansionScope::Full,
        passthrough_expander(),
    );

    assert_eq!(
        result.props.len(),
        2,
        "both AnalyzedPropField inputs must reach the ExpandedField output"
    );
    let own_body_field = result
        .props
        .iter()
        .find(|f| f.name == "own_body")
        .expect("own_body ExpandedField present");
    let heritage_field = result
        .props
        .iter()
        .find(|f| f.name == "heritage")
        .expect("heritage ExpandedField present");

    assert!(
        own_body_field.declared_in_macro_type_arg,
        "own_body's declared_in_macro_type_arg=true MUST propagate from \
         AnalyzedPropField to ExpandedField. Discriminator: reverting the \
         prop push in expand_macro_types_impl_with_expander to hardcode \
         `false` flips this to false."
    );
    assert!(
        !heritage_field.declared_in_macro_type_arg,
        "heritage's declared_in_macro_type_arg=false MUST propagate \
         unchanged — the expander must not synthesize true for fields the \
         analyzer marked as heritage."
    );
}

// =============================================================================
// Enum extraction (dual-space: value-side member name→scalar pairs + type-side
// scalar-arm union)
// =============================================================================

/// The folded [`EnumScalar`] of one enum member. The member inventory carries
/// the NAME for every member plus a scalar (`Number`/`String` = a statically
/// folded literal, `Primitive` = deferred/degraded); this helper asserts the
/// member has a FOLDABLE value, so it unwraps through
/// [`EnumMemberValue::folded_literal`].
fn enum_member_value(env: &EvalEnv, enum_name: &str, member: &str) -> EnumScalar {
    let value = env.value_symbols[enum_name].primary();
    assert_eq!(
        value.kind,
        ValueDeclKind::Enum,
        "value decl must be an enum"
    );
    value
        .enum_members
        .as_ref()
        .expect("enum value decl carries the ordered member inventory")
        .members
        .iter()
        .find(|entry| entry.name == member)
        .and_then(|entry| {
            EnumMemberValue::from_scalar(&entry.value)
                .folded_literal()
                .cloned()
        })
        .unwrap_or_else(|| panic!("enum {enum_name} has no foldable member {member}"))
}

/// The FOLDABLE member NAMES of an enum, in source order — the names whose
/// value Verter statically folded (`EnumMemberValue::Folded`). A member whose
/// value is deferred is OMITTED here, so this is the authority for which members
/// survived value folding. (The FULL member-NAME set — including deferred-value
/// members — is the presence rail; see `merged_enum_member_names_fact`.)
fn enum_member_names(env: &EvalEnv, enum_name: &str) -> Vec<String> {
    env.value_symbols[enum_name]
        .primary()
        .enum_members
        .as_ref()
        .expect("enum value decl carries the ordered member inventory")
        .members
        .iter()
        .filter(|entry| {
            EnumMemberValue::from_scalar(&entry.value)
                .folded_literal()
                .is_some()
        })
        .map(|entry| entry.name.clone())
        .collect()
}

fn number_scalar(repr: &str) -> EnumScalar {
    EnumScalar::Number(repr.to_string())
}

fn string_scalar(value: &str) -> EnumScalar {
    EnumScalar::String(value.to_string())
}

#[test]
fn extracts_numeric_enum_member_map_with_auto_increment() {
    let env = parse_and_build_env("export enum Color { Red, Green, Blue }");
    assert!(
        env.value_symbols.contains_key("Color"),
        "enum registers a VALUE symbol (the eval-env enum arm is the producer)"
    );
    let members = &env.value_symbols["Color"]
        .primary()
        .enum_members
        .as_ref()
        .expect("numeric enum carries enum_members")
        .members;
    assert_eq!(members.len(), 3);
    assert_eq!(enum_member_value(&env, "Color", "Red"), number_scalar("0"));
    assert_eq!(
        enum_member_value(&env, "Color", "Green"),
        number_scalar("1")
    );
    assert_eq!(enum_member_value(&env, "Color", "Blue"), number_scalar("2"));
}

#[test]
fn extracts_string_enum_member_map() {
    let env = parse_and_build_env(
        "export enum Status { Idle = \"idle\", Active = \"active\", Done = \"done\" }",
    );
    assert_eq!(
        enum_member_value(&env, "Status", "Idle"),
        string_scalar("idle")
    );
    assert_eq!(
        enum_member_value(&env, "Status", "Active"),
        string_scalar("active")
    );
    assert_eq!(
        enum_member_value(&env, "Status", "Done"),
        string_scalar("done")
    );
}

#[test]
fn const_enum_members_lower_identically_to_a_regular_enum() {
    let env = parse_and_build_env("export const enum Direction { Up = \"UP\", Down = \"DOWN\" }");
    // The `const` modifier does NOT change the type-level value.
    assert_eq!(
        enum_member_value(&env, "Direction", "Up"),
        string_scalar("UP")
    );
    assert_eq!(
        enum_member_value(&env, "Direction", "Down"),
        string_scalar("DOWN")
    );
}

#[test]
fn numeric_enum_resumes_auto_increment_after_explicit_value() {
    // TS rule: a bare member is `previous numeric + 1`; an explicit numeric
    // reseeds the counter. So A=5, B=6, C=10, D=11.
    let env = parse_and_build_env("export enum E { A = 5, B, C = 10, D }");
    assert_eq!(enum_member_value(&env, "E", "A"), number_scalar("5"));
    assert_eq!(enum_member_value(&env, "E", "B"), number_scalar("6"));
    assert_eq!(enum_member_value(&env, "E", "C"), number_scalar("10"));
    assert_eq!(enum_member_value(&env, "E", "D"), number_scalar("11"));
}

#[test]
fn enum_type_space_is_union_of_member_value_literals() {
    let env = parse_and_build_env("export enum Color { Red, Green, Blue }");
    // An enum is dual-space: it still registers a TYPE symbol (kind Alias) so
    // it resolves through the shared type demand path.
    assert!(
        env.type_symbols.contains_key("Color"),
        "enum registers a TYPE symbol"
    );
    let decl = env.type_symbols["Color"].primary();
    assert_eq!(decl.kind, TypeDeclKind::Alias);
    // The stored type-space binding carries only its declaration LOCATOR (the
    // union is not eagerly stored anywhere): a per-declaration walk cannot see
    // same-name merged contributors, so the union is derived ONCE from the
    // value members by `ValueDeclGroup::enum_type_union` (the single source of
    // truth) and served on demand. The binding's body slot addresses the enum
    // declaration itself and it carries NO member headers (member NAMES live
    // on the value decl's names fact).
    assert_eq!(&*decl.body.anchor.symbol, "Color");
    assert!(decl.body.path.is_empty());
    assert!(decl.direct_member_headers.is_empty());

    // The PRODUCTION type-space derivation (the arm set the body service
    // serves): the union of the member value scalars, from the SAME merged
    // value-space member set.
    let union = env.value_symbols["Color"]
        .enum_type_union()
        .expect("enum value group derives a type union");
    assert_eq!(
        union,
        vec![number_scalar("0"), number_scalar("1"), number_scalar("2")],
    );
    // Negative assertion: the union is the member VALUES, NOT the member NAMES
    // (a value-from-name confusion would put "Red" here).
    assert!(!union.contains(&string_scalar("Red")));
}

#[test]
fn string_enum_type_space_is_union_of_string_value_literals() {
    let env = parse_and_build_env(
        "export enum Status { Idle = \"idle\", Active = \"active\", Done = \"done\" }",
    );
    let union = env.value_symbols["Status"]
        .enum_type_union()
        .expect("enum value group derives a type union");
    assert_eq!(
        union,
        vec![
            string_scalar("idle"),
            string_scalar("active"),
            string_scalar("done")
        ],
    );
}

#[test]
fn negative_numeric_enum_initializer_folds_signed_literal_and_reseeds_auto_increment() {
    // TS represents `A = -1` as a unary `-` over a numeric literal. The
    // member must fold to the signed literal (NOT be skipped), and the
    // auto-increment must continue from the signed value: after `B = -3`, a
    // bare `C` is `-3 + 1 = -2`.
    let env = parse_and_build_env("export enum E { A = -1, B = -3, C }");
    assert_eq!(
        enum_member_value(&env, "E", "A"),
        number_scalar("-1"),
        "negative initializer must fold to the signed literal, not be skipped"
    );
    assert_eq!(enum_member_value(&env, "E", "B"), number_scalar("-3"));
    assert_eq!(
        enum_member_value(&env, "E", "C"),
        number_scalar("-2"),
        "auto-increment resumes from the previous (negative) numeric"
    );
    // A leading unary `+` is also a numeric initializer.
    let env_plus = parse_and_build_env("export enum P { A = +5, B }");
    assert_eq!(enum_member_value(&env_plus, "P", "A"), number_scalar("5"));
    assert_eq!(enum_member_value(&env_plus, "P", "B"), number_scalar("6"));
}

#[test]
fn enum_members_preserve_source_declaration_order() {
    // TS enum members are ordered. A non-alphabetical declaration order must
    // be preserved verbatim (the value-space `enum_members` fact is a
    // source-order sequence, not a hash-ordered map) so `typeof Enum` surfaces
    // members in declaration order and auto-increment positions stay correct.
    let env = parse_and_build_env("export enum E { Zed, Alpha, Mid }");
    let members = &env.value_symbols["E"]
        .primary()
        .enum_members
        .as_ref()
        .expect("enum carries enum_members")
        .members;
    let order: Vec<&str> = members.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(
        order,
        vec!["Zed", "Alpha", "Mid"],
        "enum members must be in source declaration order, not sorted/hashed"
    );
}

#[test]
fn merged_same_name_enum_unions_all_contributor_members_in_both_spaces() {
    // TS declaration merging: two same-name `enum E` bodies contribute to one
    // enum. The resolver-visible member set MUST be the UNION of all
    // contributors — using only the last (last-wins `primary()`) contributor
    // would drop the earlier declaration's members (`A`, `B`).
    let env = parse_and_build_env("export enum E { A = 1, B = 2 }\nexport enum E { C = 3, D = 4 }");

    // Discriminator: `primary()` (the last contributor) sees ONLY its own
    // members — the merge is exactly what recovers `A`, `B` from the earlier
    // declaration.
    let primary_only: Vec<&str> = env.value_symbols["E"]
        .primary()
        .enum_members
        .as_ref()
        .expect("enum")
        .members
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(
        primary_only,
        vec!["C", "D"],
        "primary() alone is last-contributor-only — the merge is what unions all four"
    );

    // Value space: the merged member set is the union, in source order.
    let merged = env.value_symbols["E"]
        .merged_enum_members()
        .expect("merged enum members");
    let merged_names: Vec<&str> = merged.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        merged_names,
        vec!["A", "B", "C", "D"],
        "merged value-space enum_members must contain ALL contributors' members in source order"
    );
    assert_eq!(merged[0].1, number_scalar("1"));
    assert_eq!(merged[3].1, number_scalar("4"));

    // Type space: assert on the PRODUCTION derivation — `enum_type_union`, the
    // single source of truth the demand-served body derives from — NOT a union
    // rebuilt from `merged` inside the test, which would be tautological. The
    // derived union must carry every contributor's value literal, never just
    // the last declaration's.
    let type_union = env.value_symbols["E"]
        .enum_type_union()
        .expect("merged enum value group derives a type union");
    assert_eq!(
        type_union,
        vec![
            number_scalar("1"),
            number_scalar("2"),
            number_scalar("3"),
            number_scalar("4")
        ],
        "type union must carry all 4 member literals"
    );
}

#[test]
fn a_constant_initializer_seeds_auto_increment_and_a_computed_one_stops_it() {
    // A member value is the checker's constant evaluation: `1 << 2` is the
    // constant `4`, so the bare `B` that follows is `5`, and `C = 5`, `D = 6`.
    // TypeScript 7.0.2 prints `A = 4, B = 5, C = 5, D = 6`.
    let env = parse_and_build_env("export enum E { A = 1 << 2, B, C = 5, D }");
    assert_eq!(enum_member_names(&env, "E"), vec!["A", "B", "C", "D"]);
    assert_eq!(enum_member_value(&env, "E", "A"), number_scalar("4"));
    assert_eq!(enum_member_value(&env, "E", "B"), number_scalar("5"));
    assert_eq!(enum_member_value(&env, "E", "C"), number_scalar("5"));
    assert_eq!(enum_member_value(&env, "E", "D"), number_scalar("6"));
    // A member with no constant value is computed, and a bare member after it
    // has no value either — never one fabricated off a stale counter.
    let env = parse_and_build_env("export enum G { A = someFn(), B, C = 5, D }");
    assert_eq!(
        enum_member_names(&env, "G"),
        vec!["C", "D"],
        "A (a call) and B (bare after a computed member) are computed, not folded"
    );
    assert_eq!(enum_member_value(&env, "G", "D"), number_scalar("6"));
}

#[test]
fn a_bitwise_not_initializer_is_a_constant_the_next_member_increments() {
    // `~1` is the constant `-2`, so the bare `C` that follows is `-1`.
    // TypeScript 7.0.2 prints `A = 0, B = -2, C = -1`.
    let env = parse_and_build_env("export enum F { A = 0, B = ~1, C }");
    assert_eq!(enum_member_names(&env, "F"), vec!["A", "B", "C"]);
    assert_eq!(enum_member_value(&env, "F", "A"), number_scalar("0"));
    assert_eq!(enum_member_value(&env, "F", "B"), number_scalar("-2"));
    assert_eq!(enum_member_value(&env, "F", "C"), number_scalar("-1"));
}

#[test]
fn computed_string_enum_member_names_resolve_via_static_name_and_fold_values() {
    // A computed STRING member name (`["A"]`) carries a STATIC identity,
    // resolved through the SAME `static_name` helper the production
    // `index_enum` header walk uses (name resolution is SHARED, not forked, so
    // the two construction paths can never disagree on the member-NAME set).
    // With a foldable value it projects `E.A == 1` / `E.B == 2` — a computed
    // name is recorded, never dropped, so the eval-env walk and `index_enum`
    // agree on the member-NAME set.
    let env = parse_and_build_env("export enum E { [\"A\"] = 1, [\"B\"] = 2 }");
    let names = enum_member_names(&env, "E");
    assert_eq!(
        names,
        vec!["A", "B"],
        "computed-string member names resolve to their static identity (NOT dropped)"
    );
    assert_eq!(enum_member_value(&env, "E", "A"), number_scalar("1"));
    assert_eq!(enum_member_value(&env, "E", "B"), number_scalar("2"));
}

#[test]
fn computed_template_enum_member_name_resolves_to_static_single_quasi() {
    // Template-name variant: a computed TEMPLATE member name with a single
    // no-substitution quasi (`` [`X`] ``) ALSO carries a static identity via
    // `static_name`, so it folds `T.X == 7` exactly as `index_enum` records it.
    let env = parse_and_build_env("export enum T { [`X`] = 7 }");
    assert_eq!(enum_member_names(&env, "T"), vec!["X"]);
    assert_eq!(enum_member_value(&env, "T", "X"), number_scalar("7"));
}

#[test]
fn enum_member_inventory_records_all_static_names_folding_or_degrading_each_value() {
    // The member inventory carries the NAME of EVERY statically-named member —
    // including one whose value is computed — so the name rail is the SUPERSET
    // the foldable rail filters. For `enum E { A = someFn(), B, C = 5, D }`:
    // all four NAMES are recorded; `A` (a call) and `B` (bare after a computed
    // member) are computed and carry the `number` domain; `C = 5` and `D = 6`
    // fold.
    let env = parse_and_build_env("export enum E { A = someFn(), B, C = 5, D }");
    let inventory = &env.value_symbols["E"]
        .primary()
        .enum_members
        .as_ref()
        .expect("enum carries the member inventory")
        .members;
    let all_names: Vec<&str> = inventory.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(
        all_names,
        vec!["A", "B", "C", "D"],
        "every statically-named member is recorded, even with a computed value"
    );
    assert_eq!(
        inventory[0].value,
        EnumScalar::Primitive(EnumPrimitiveDomain::Number),
        "A is computed and carries the `number` domain"
    );
    assert_eq!(
        inventory[1].value,
        EnumScalar::Primitive(EnumPrimitiveDomain::Number),
        "B (bare after a computed member) is computed"
    );
    assert_eq!(inventory[2].value, number_scalar("5"));
    assert_eq!(inventory[3].value, number_scalar("6"));

    // The rail-explicit view over the stored scalar: a `Primitive` scalar
    // classifies back to `Deferred`, a literal to `Folded`.
    assert_eq!(
        EnumMemberValue::from_scalar(&inventory[0].value),
        EnumMemberValue::Deferred(EnumPrimitiveDomain::Number),
    );
    assert_eq!(
        EnumMemberValue::from_scalar(&inventory[2].value),
        EnumMemberValue::Folded(number_scalar("5")),
    );

    // The rails derive consistently from this single inventory: the FOLDABLE
    // rail (`merged_enum_members`) is the `Folded` subset, the NAME rail the
    // full superset.
    let value_rail = env.value_symbols["E"]
        .merged_enum_members()
        .expect("foldable rail");
    let value_names: Vec<&str> = value_rail.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        value_names,
        vec!["C", "D"],
        "the foldable rail filters out computed members"
    );
    let presence_names = env.value_symbols["E"]
        .merged_enum_member_names_fact()
        .expect("name rail");
    assert_eq!(
        presence_names.names.as_ref(),
        ["A", "B", "C", "D"],
        "the name-rail fact is the full member-name superset"
    );
}

#[test]
fn constant_initializers_fold_and_computed_members_keep_a_number_arm() {
    // `enum Flags { A = 1 << 0, B = 1 << 1 }` — both initializers are
    // constants (TypeScript 7.0.2 prints `A = 1, B = 2`), so the enum's arm
    // set is the two literals; an enum whose members are all computed keeps
    // one `number` arm, never the empty (`never`) arm set.
    let env = parse_and_build_env("export enum Flags { A = 1 << 0, B = 1 << 1 }");
    let union = env.value_symbols["Flags"]
        .enum_type_union()
        .expect("enum value group derives a type union");
    assert_eq!(union, vec![number_scalar("1"), number_scalar("2")]);
    let env = parse_and_build_env("export enum C { A = f(), B = g() }");
    assert_eq!(
        env.value_symbols["C"]
            .enum_type_union()
            .expect("enum value group derives a type union"),
        vec![EnumScalar::Primitive(EnumPrimitiveDomain::Number)],
        "two computed members degrade to one `number` arm, not the empty set"
    );
}

#[test]
fn a_computed_member_keeps_a_number_arm_beside_a_folded_literal() {
    // `enum P { A = "x", B = someFn() }` — `A` folds to `"x"`, `B` is a
    // computed member (TypeScript 7.0.2 prints `A = "x", B`). The arm set
    // carries the folded `"x"` PLUS the computed member's `number` arm.
    let env = parse_and_build_env("export enum P { A = \"x\", B = someFn() }");
    let union = env.value_symbols["P"]
        .enum_type_union()
        .expect("enum value group derives a type union");
    assert_eq!(
        union,
        vec![
            string_scalar("x"),
            EnumScalar::Primitive(EnumPrimitiveDomain::Number)
        ],
        "the computed `B` contributes a `number` arm, never vanishes"
    );
}

#[test]
fn deferred_members_degrade_into_enum_type_union_alongside_folded_literals() {
    // `enum E { A = f(), B, C = 5, D }` — `A` (a call) and `B` (bare after a
    // computed member) are computed; `C = 5`, `D = 6` fold. The arm set
    // carries `5`, `6` AND a `number` arm for the computed members.
    let env = parse_and_build_env("export enum E { A = f(), B, C = 5, D }");
    let union = env.value_symbols["E"]
        .enum_type_union()
        .expect("enum value group derives a type union");
    assert!(union.contains(&number_scalar("5")), "{union:?}");
    assert!(union.contains(&number_scalar("6")), "{union:?}");
    assert!(
        union.contains(&EnumScalar::Primitive(EnumPrimitiveDomain::Number)),
        "the computed `A`/`B` members contribute a `number` arm: {union:?}"
    );
}

#[test]
fn a_tagged_template_member_is_computed_and_a_plain_template_is_constant() {
    // A TAGGED template is a call, so the member is computed (`number`
    // domain); a PLAIN template literal is a constant. TypeScript 7.0.2
    // prints `A, B = "y"`.
    let env = parse_and_build_env("export enum E { A = tag`x`, B = `y` }");
    let inventory = &env.value_symbols["E"]
        .primary()
        .enum_members
        .as_ref()
        .expect("enum carries the member inventory")
        .members;
    assert_eq!(
        inventory[0].value,
        EnumScalar::Primitive(EnumPrimitiveDomain::Number),
        "a tagged template is a computed member"
    );
    assert_eq!(
        inventory[1].value,
        string_scalar("y"),
        "a plain template is the constant string"
    );
}

#[test]
fn a_member_naming_values_outside_the_enum_carries_its_initializer() {
    // `A = x + y` over two values the enum does not declare is left for the
    // session to evaluate: the member stores the computed `number` domain and
    // carries its initializer program. TypeScript 7.0.2 prints `A` (over two
    // `declare const x: number, y: number`, which are no constants).
    let env = parse_and_build_env("export enum E { A = x + y }");
    let inventory = &env.value_symbols["E"]
        .primary()
        .enum_members
        .as_ref()
        .expect("enum carries the member inventory")
        .members;
    assert_eq!(
        inventory[0].value,
        EnumScalar::Primitive(EnumPrimitiveDomain::Number),
    );
    assert!(
        inventory[0].initializer.is_some(),
        "a member naming values outside the enum carries its initializer"
    );
}

/// Const-assertion recognition runs on the TYPED
/// [`UnknownValue::is_const_assertion_syntax`] accessor (never a raw
/// `raw == "const"` string scan), and the `as const` behaviour it gates
/// (literal preservation + readonly) is unchanged.
#[test]
fn const_assertion_recognition_is_typed_and_behavior_preserving() {
    // The accessor: exactly `const`, provenance-independent, no trimming.
    assert!(UnknownValue::unsupported_syntax("const").is_const_assertion_syntax());
    assert!(UnknownValue::jsdoc_parse_fallback("const").is_const_assertion_syntax());
    assert!(UnknownValue::compatibility_projection("const").is_const_assertion_syntax());
    assert!(!UnknownValue::unsupported_syntax("const ").is_const_assertion_syntax());
    assert!(!UnknownValue::unsupported_syntax("constant").is_const_assertion_syntax());
    assert!(!UnknownValue::missing_output().is_const_assertion_syntax());

    // Behaviour: `{ tag: "x" } as const` keeps the literal + readonly…
    let const_parts = lowered(r#"const obj = { tag: "x" } as const"#);
    let const_decl = const_parts.value_decl("obj").expect("lowered const obj");
    let Some(TypeExpr::Object(obj)) = const_decl.type_annotation.as_ref() else {
        panic!(
            "as const must keep the object shape, got {:?}",
            const_decl.type_annotation
        );
    };
    let Some(ObjectMember::Property(prop)) = obj.properties.first() else {
        panic!("the const object keeps its property");
    };
    assert_eq!(prop.ty, TypeExpr::string_literal("x"));
    assert!(prop.readonly, "as const marks the property readonly");

    // … while the same literal WITHOUT `as const` widens (the gate is not
    // vacuously on).
    let plain_parts = lowered(r#"const obj = { tag: "x" }"#);
    let plain_decl = plain_parts.value_decl("obj").expect("lowered plain obj");
    let Some(TypeExpr::Object(obj)) = plain_decl.type_annotation.as_ref() else {
        panic!("plain object keeps its shape");
    };
    let Some(ObjectMember::Property(prop)) = obj.properties.first() else {
        panic!("the plain object keeps its property");
    };
    assert_eq!(prop.ty, TypeExpr::Primitive(PrimitiveName::String));
    assert!(!prop.readonly);
}

// =============================================================================
// Ordered object-literal spread IR (the pre-fold producer contract)
// =============================================================================

/// `{ a: 1, ...base, b: "x" }` — the producer emits the ORDERED pre-fold IR:
/// every direct member and every spread entry survives in source order, direct
/// members are minted `FreshOwn`, and the spread operand rides an
/// `ObjectMember::Spread` entry (never an intersection synthesis, never an
/// inline flatten).
#[test]
fn object_literal_producer_emits_ordered_spread_ir_with_fresh_own_members() {
    let parts = lowered(r#"const mixed = { a: 1, ...base, b: "x" }"#);
    let decl = parts.value_decl("mixed").expect("lowered mixed");

    let Some(TypeExpr::Object(obj)) = decl.type_annotation.as_ref() else {
        panic!(
            "expected the ordered spread-bearing Object IR, got {:?}",
            decl.type_annotation
        );
    };
    assert_eq!(
        obj.properties.len(),
        3,
        "every direct member and the spread entry survive in source order"
    );
    match &obj.properties[0] {
        ObjectMember::Property(p) => {
            assert_eq!(p.string_name().expect("string-key fixture"), "a");
            assert_eq!(
                p.excess_origin,
                ExcessPropertyOrigin::FreshOwn,
                "a direct literal member is FreshOwn"
            );
        }
        other => panic!("entry 0 must be the direct member `a`, got {other:?}"),
    }
    match &obj.properties[1] {
        ObjectMember::Spread(s) => assert!(
            matches!(&s.ty, TypeExpr::TypeOf(_)),
            "the spread operand rides the entry as `typeof base`, got {:?}",
            s.ty
        ),
        other => panic!("entry 1 must be the spread of `base` BETWEEN the members, got {other:?}"),
    }
    match &obj.properties[2] {
        ObjectMember::Property(p) => {
            assert_eq!(p.string_name().expect("string-key fixture"), "b");
            assert_eq!(p.excess_origin, ExcessPropertyOrigin::FreshOwn);
        }
        other => panic!("entry 2 must be the direct member `b` AFTER the spread, got {other:?}"),
    }
}

/// An inline-literal spread operand stays an ENTRY holding the operand's own
/// object type (whose members are that literal's `FreshOwn` — the fold, not
/// the producer, decides taint), and nested literal VALUES of direct members
/// are recursively `FreshOwn`.
#[test]
fn object_literal_producer_keeps_inline_spread_operands_and_nested_freshness() {
    let parts = lowered(r#"const merged = { ...{ a: 1, b: 2 }, c: { d: 3 } }"#);
    let decl = parts.value_decl("merged").expect("lowered merged");

    let Some(TypeExpr::Object(obj)) = decl.type_annotation.as_ref() else {
        panic!(
            "expected the ordered spread-bearing Object IR, got {:?}",
            decl.type_annotation
        );
    };
    assert_eq!(obj.properties.len(), 2, "spread entry + direct member `c`");
    match &obj.properties[0] {
        ObjectMember::Spread(s) => {
            let TypeExpr::Object(operand) = &s.ty else {
                panic!("inline operand keeps its object type, got {:?}", s.ty);
            };
            assert_eq!(operand.properties.len(), 2);
            for member in operand.properties.iter() {
                let ObjectMember::Property(p) = member else {
                    panic!("operand member must be a property, got {member:?}");
                };
                assert_eq!(
                    p.excess_origin,
                    ExcessPropertyOrigin::FreshOwn,
                    "the operand literal's OWN members are its FreshOwn — taint \
                     is the FOLD's decision, not the producer's"
                );
            }
        }
        other => panic!("entry 0 must be the inline spread, got {other:?}"),
    }
    match &obj.properties[1] {
        ObjectMember::Property(p) => {
            assert_eq!(p.string_name().expect("string-key fixture"), "c");
            assert_eq!(p.excess_origin, ExcessPropertyOrigin::FreshOwn);
            let TypeExpr::Object(nested) = &p.ty else {
                panic!("nested literal value stays an object, got {:?}", p.ty);
            };
            let ObjectMember::Property(d) = &nested.properties[0] else {
                panic!("nested member must be a property");
            };
            assert_eq!(
                d.excess_origin,
                ExcessPropertyOrigin::FreshOwn,
                "an inline NESTED literal's members are FreshOwn (nested freshness)"
            );
        }
        other => panic!("entry 1 must be the direct member `c`, got {other:?}"),
    }
}

/// The transient `object_shape` of a spread-bearing initializer keeps the
/// spread entry in source order — never a silently spread-less shape.
#[test]
fn object_shape_preserves_spread_entries_in_order() {
    let parts = lowered(r#"const extended = { ...base, extra: true }"#);
    let decl = parts.value_decl("extended").expect("lowered extended");
    let shape = decl.object_shape.as_ref().expect("object shape recorded");
    assert_eq!(shape.properties.len(), 2);
    assert!(
        matches!(&shape.properties[0], ObjectMember::Spread(_)),
        "shape entry 0 must be the spread, got {:?}",
        shape.properties[0]
    );
    assert!(
        matches!(&shape.properties[1], ObjectMember::Property(p) if p.string_name().expect("string-key fixture") == "extra"),
        "shape entry 1 must be `extra`, got {:?}",
        shape.properties[1]
    );
}

/// Getter / setter / method / shorthand members of a literal are all direct
/// `FreshOwn` members in the ordered IR — every authored member form is an
/// excess candidate until a spread overlaps it. A literal holding an
/// accessor is typed by the flow evaluator, which reads each accessor as
/// its property, so its value is the indexed initializer, not this IR.
#[test]
fn object_literal_accessor_method_and_shorthand_members_are_fresh_own() {
    let parts = lowered(
        r#"const o = { m() { return 1 }, get g() { return 1 }, set s(v: number) {}, short }"#,
    );
    let decl = parts.value_decl("o").expect("lowered o");
    assert!(
        decl.type_annotation.is_none() && decl.expression_source_offset.is_some(),
        "a literal holding an accessor is the flow evaluator's, got {:?}",
        decl.type_annotation
    );
    let Some(obj) = decl.object_shape.as_ref() else {
        panic!("expected the object IR, got {:?}", decl.object_shape);
    };
    let mut names: Vec<&str> = Vec::new();
    for member in obj.properties.iter() {
        match member {
            ObjectMember::Property(p) => {
                assert_eq!(
                    p.excess_origin,
                    ExcessPropertyOrigin::FreshOwn,
                    "member `{}` must be FreshOwn",
                    p.string_name().expect("string-key fixture")
                );
                names.push(p.string_name().expect("string-key fixture"));
            }
            ObjectMember::Method(m) => {
                assert_eq!(
                    m.excess_origin,
                    ExcessPropertyOrigin::FreshOwn,
                    "method `{}` must be FreshOwn",
                    m.string_name().expect("string-key fixture")
                );
                names.push(m.string_name().expect("string-key fixture"));
            }
            other => panic!("unexpected member form {other:?}"),
        }
    }
    names.sort();
    assert_eq!(
        names,
        ["g", "m", "s", "short"],
        "method, getter, setter, and shorthand members all survive as direct members"
    );
}

#[test]
fn object_literal_preserves_accessor_kind_duplicates_and_spread_order() {
    let source = r#"const o = {
            get value() { return 1 },
            ...base,
            set value(next: number) {},
            value() { return 2 },
            value: 3
        }"#;
    let parts = lowered(source);
    let decl = parts.value_decl("o").expect("lowered o");
    let Some(object) = decl.object_shape.as_ref() else {
        panic!("expected object IR, got {:?}", decl.object_shape);
    };

    assert_eq!(object.properties.len(), 5);
    assert!(matches!(
        &object.properties[0],
        ObjectMember::Method(method)
            if method.string_name().expect("string-key fixture") == "value" && method.method_kind == ObjectMethodKind::Get
    ));
    assert!(matches!(&object.properties[1], ObjectMember::Spread(_)));
    assert!(matches!(
        &object.properties[2],
        ObjectMember::Method(method)
            if method.string_name().expect("string-key fixture") == "value" && method.method_kind == ObjectMethodKind::Set
    ));
    assert!(matches!(
        &object.properties[3],
        ObjectMember::Method(method)
            if method.string_name().expect("string-key fixture") == "value" && method.method_kind == ObjectMethodKind::Method
    ));
    assert!(matches!(
        &object.properties[4],
        ObjectMember::Property(property) if property.string_name().expect("string-key fixture") == "value"
    ));

    let env = parse_and_build_env(source);
    let facts = env.value_symbols["o"]
        .primary()
        .object_shape
        .as_ref()
        .expect("stored object-shape fact");
    assert!(matches!(
        &facts.members[0],
        ObjectMemberFact::Method(method)
            if method.method_kind == ObjectMethodKind::Get
                && method.function.has_implementation_body
    ));
    assert!(matches!(&facts.members[1], ObjectMemberFact::Spread(_)));
    assert!(matches!(
        &facts.members[2],
        ObjectMemberFact::Method(method)
            if method.method_kind == ObjectMethodKind::Set
                && method.function.has_implementation_body
    ));
    assert!(matches!(
        &facts.members[3],
        ObjectMemberFact::Method(method)
            if method.method_kind == ObjectMethodKind::Method
                && method.function.has_implementation_body
    ));
}

/// Calls nested 10,000 deep lower to indexed records, and drop, on a 1 MiB
/// thread: the nested records build from an explicit stack, and a record
/// drops the records nested in it from a loop.
#[test]
fn calls_nested_10000_deep_lower_to_indexed_records_on_a_small_stack() {
    use super::type_eval_build::{lower_indexed_call_expression, IndexedValueExpression};
    const DEPTH: usize = 10_000;
    let levels = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            let source = format!("{}1{}", "f(".repeat(DEPTH), ")".repeat(DEPTH));
            let allocator = oxc_allocator::Allocator::default();
            let expression = verter_parser::oxc_parse::Parser::new(
                &allocator,
                &source,
                oxc_span::SourceType::ts(),
            )
            .parse_expression()
            .expect("fixture expression");
            let oxc_ast::ast::Expression::CallExpression(call) = expression else {
                panic!("fixture must be a direct call");
            };
            let record = lower_indexed_call_expression(&call, &source);
            let mut levels = 1;
            let mut current = &record;
            while let IndexedValueExpression::Call(nested) = &current.args[0].expression {
                levels += 1;
                current = nested;
            }
            levels
        })
        .expect("spawn the lowering thread")
        .join()
        .expect("the lowering returns");
    assert_eq!(levels, DEPTH);
}

/// Whether a call's callback argument derives its value from a call is
/// answered without a containment scan of the callback: a function value
/// is its own frame, which the probe never enters. Scanning it read the
/// text of the whole nest below every level of a callback nest
/// (`a(() => a(() => …))`), the square of the nesting; the call's scans
/// read its one-byte callee `a` alone, whatever the depth.
#[test]
fn a_callback_nest_lowers_without_scanning_its_callbacks() {
    use super::type_eval_build::{
        call_probe_scanned_bytes_for_tests, lower_indexed_call_expression,
    };
    let scanned = |depth: usize| {
        let source = format!("{}1{}", "a(() => ".repeat(depth), ")".repeat(depth));
        let allocator = oxc_allocator::Allocator::default();
        let expression =
            verter_parser::oxc_parse::Parser::new(&allocator, &source, oxc_span::SourceType::ts())
                .parse_expression()
                .expect("fixture expression");
        let oxc_ast::ast::Expression::CallExpression(call) = expression else {
            panic!("fixture must be a direct call");
        };
        let before = call_probe_scanned_bytes_for_tests();
        let _ = lower_indexed_call_expression(&call, &source);
        call_probe_scanned_bytes_for_tests() - before
    };
    assert_eq!([1, 8, 64].map(scanned), [1, 1, 1]);
}
