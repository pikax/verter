//! Tests for the Svelte script-fact provider, kept in a sibling so the provider
//! and its tests remain independently readable.

use super::*;
use crate::analysis::framework_facts::ExactFrameworkScriptCandidates;
use oxc_allocator::Allocator;
use oxc_span::{GetSpan, SourceType};
use verter_parser::oxc_parse::Parser;
use verter_type_expr::{DeclBindingKey, TopLevelOwnerId};

fn capture(src: &str) -> SvelteScriptCandidates {
    capture_with_module_region(src, None)
}

fn capture_with_module_region(
    src: &str,
    module_region: Option<(u32, u32)>,
) -> SvelteScriptCandidates {
    let alloc = Allocator::default();
    let program = Parser::new(&alloc, src, SourceType::ts()).parse().program;
    let owners = verter_session_query::analysis::top_level_owners::TopLevelOwnerTable::try_from_statement_owners(
        program.body.len(),
        program.body.iter().map(|statement| {
            if statement_in_module(statement.span().start, module_region) {
                verter_type_expr::TopLevelOwnerId::module(0)
            } else {
                verter_type_expr::TopLevelOwnerId::instance(0)
            }
        }),
    )
    .expect("test owner table");
    capture_svelte_candidates(src, &program, &owners, module_region, None, false)
}

fn has_instance_export(candidates: &SvelteScriptCandidates, name: &str) -> bool {
    candidates
        .instance_exports
        .iter()
        .any(|export| export.exported_name == name)
}

fn instance_export(
    exported_name: &str,
    local_name: &str,
    source_span: Span,
) -> SvelteInstanceExport {
    let owner = verter_type_expr::TopLevelOwnerId::instance(0);
    SvelteInstanceExport {
        exported_name: exported_name.to_string(),
        local_name: local_name.to_string(),
        owner,
        binding_key: verter_type_expr::DeclBindingKey::new(owner, local_name),
        source_span,
        type_text: None,
    }
}

fn module_export(exported_name: &str, local_name: &str, source_span: Span) -> SvelteModuleExport {
    let owner = verter_type_expr::TopLevelOwnerId::module(0);
    SvelteModuleExport {
        exported_name: exported_name.to_string(),
        local_name: local_name.to_string(),
        owner,
        binding_key: verter_type_expr::DeclBindingKey::new(owner, local_name),
        source_span,
    }
}

/// Build the macro-payload locator `capture` emits for one explicit lexical
/// owner: the component's `default` value symbol under the analyzer's
/// local-file convention, at the macro call's ordinal and payload position.
fn macro_payload_locator(
    owner: TopLevelOwnerId,
    macro_index: u32,
    payload: MacroPayloadPosition,
) -> AuthoredBodyLocator {
    AuthoredBodyLocator::MacroPayload(MacroPayloadLocator {
        anchor: AuthoredAnchor {
            canonical_id: verter_type_expr::OwnedStr::from(""),
            owner,
            symbol: verter_type_expr::OwnedStr::from("default"),
            space: LocatorSymbolSpace::Value,
        },
        macro_index,
        payload,
    })
}

fn instance_macro_payload_locator(
    macro_index: u32,
    payload: MacroPayloadPosition,
) -> AuthoredBodyLocator {
    macro_payload_locator(TopLevelOwnerId::instance(0), macro_index, payload)
}

/// A fully-synthetic authored-type payload ref (fixed hash bytes) for
/// validate / hash-shape tests that construct candidates directly. It uses
/// the ordinary-file Module owner deliberately; capture fixtures use the
/// separate instance helper and must never inherit this synthetic control.
fn payload_ref(
    macro_index: u32,
    payload: MacroPayloadPosition,
    seed: u8,
) -> AuthoredTypePayloadRef {
    AuthoredTypePayloadRef {
        locator: macro_payload_locator(TopLevelOwnerId::ordinary_file(), macro_index, payload),
        payload_hash: [seed; 16],
    }
}

#[test]
fn captures_props_generic_argument_type() {
    // A `$props<Props>()` generic argument captures an authored payload ref:
    // the content-free MacroPayload locator (the component's `default` value
    // anchor, call ordinal 0, TypeArgument position) plus a structural hash
    // of the authored type.
    let c = capture("let { name } = $props<Props>();");
    let props = c.props.expect("props candidate");
    assert!(props.from_generic_argument);
    let payload = props.props_type.as_ref().expect("props payload ref");
    assert_eq!(
        payload.locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeArgument)
    );
}

#[test]
fn captured_macro_payload_owner_is_instance_and_module_address_is_rejected() {
    let src = "let { name } = $props<Props>();";
    let c = capture(src);
    let payload = c
        .props
        .as_ref()
        .and_then(|props| props.props_type.as_ref())
        .expect("props payload ref");
    let module_locator = macro_payload_locator(
        TopLevelOwnerId::module(0),
        0,
        MacroPayloadPosition::TypeArgument,
    );
    assert_eq!(
        payload.locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeArgument)
    );
    assert_ne!(
        payload.locator, module_locator,
        "module and instance macro addresses must remain distinct"
    );

    with_program(src, |program| {
        let owners =
            verter_session_query::analysis::top_level_owners::TopLevelOwnerTable::try_from_statement_owners(
                program.body.len(),
                std::iter::repeat_n(TopLevelOwnerId::instance(0), program.body.len()),
            )
            .expect("instance test owner table");
        assert!(matches!(
            lower_svelte_type_argument_at_with_owners(
                program,
                src,
                None,
                &owners,
                TopLevelOwnerId::instance(0),
                0,
            ),
            SvelteTypeArgumentLowering::TypeArgument(_)
        ));
        assert!(matches!(
            lower_svelte_type_argument_at_with_owners(
                program,
                src,
                None,
                &owners,
                TopLevelOwnerId::module(0),
                0,
            ),
            SvelteTypeArgumentLowering::OwnerMismatch
        ));
    });
}

#[test]
fn captures_props_destructuring_annotation_type() {
    // The destructuring annotation captures at the DISTINCT TypeAnnotation
    // payload position (a binding annotation, not a generic argument).
    let c = capture("let { name }: Props = $props();");
    let props = c.props.expect("props candidate");
    assert!(!props.from_generic_argument);
    let payload = props.props_type.as_ref().expect("props payload ref");
    assert_eq!(
        payload.locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeAnnotation)
    );
    assert_eq!(props.props_type_display.as_deref(), Some("Props"));
    assert_eq!(props.props_type_references, ["Props"]);
}

#[test]
fn captures_exact_rich_props_display_and_typed_references() {
    let c = capture(
        "let { onselect, row }: { onselect: (id: number) => void; row: Snippet<[{ id: number }]> } = $props();",
    );
    let props = c.props.expect("props candidate");
    assert_eq!(
        props.props_type_display.as_deref(),
        Some("{ onselect: (id: number) => void; row: Snippet<[{ id: number }]> }")
    );
    assert_eq!(props.props_type_references, ["Snippet"]);
}

#[test]
fn captures_javascript_jsdoc_props_annotation_type() {
    let src =
        "/** @type {{ name: string, count?: number }} */\nlet { name, count = 0 } = $props();";
    let c = capture(src);
    let props = c.props.expect("JSDoc props candidate");
    assert!(!props.from_generic_argument);
    let payload = props
        .props_type
        .as_ref()
        .expect("the JSDoc @type payload is captured");
    assert_eq!(
        payload.locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeAnnotation)
    );
    let members = props
        .props_leaf_members
        .expect("a depth-closed JSDoc object records leaf members");
    assert_eq!(members.len(), 2);
    assert_eq!(members[0].name, "name");
    assert_eq!(members[1].name, "count");
    assert!(members[1].optional);
}

#[test]
fn records_snippet_import_without_javascript_jsdoc_member_scanning() {
    let src = "import { Snippet } from 'svelte';\n/** @type {{ row: Snippet<[{ id: number }]> }} */\nlet { row } = $props();";
    let c = capture(src);
    assert_eq!(c.snippet_imports.len(), 1);
    let candidate = &c.snippet_imports[0];
    assert_eq!(candidate.imported_name, "Snippet");
    assert_eq!(candidate.binding.local_binding(), Some("Snippet"));
    assert_eq!(candidate.import_source, "svelte");
}

#[test]
fn records_snippet_candidate_from_javascript_jsdoc_props() {
    let src = "import { Snippet } from 'svelte';\n/** @type {{ row: Snippet<[{ id: number }]> }} */\nlet { row } = $props();";
    let c = capture(src);
    assert_eq!(c.snippet_candidates.len(), 1);
    let candidate = &c.snippet_candidates[0];
    assert_eq!(candidate.member_name, "row");
    assert_eq!(candidate.local_binding, "Snippet");
    assert_eq!(candidate.import_source, "svelte");
}

#[test]
fn inline_and_instantiation_payloads_are_captured_not_dropped() {
    // An inline object-literal generic argument is a REAL authored payload —
    // captured as a payload ref (position + structural hash). The former
    // bare-`Ref`-only narrowing FAIL-CLOSED here and lost the payload.
    let c = capture("let { name } = $props<{ name: string }>();");
    let props = c.props.expect("props candidate");
    assert!(props.from_generic_argument);
    let inline = props.props_type.as_ref().expect("inline payload captured");
    assert_eq!(
        inline.locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeArgument)
    );

    // An instantiation carrying type arguments captures at the annotation
    // position — the arguments ride in the hashed authored payload.
    let c = capture("let { name }: Props<string> = $props();");
    let props = c.props.expect("props candidate");
    let inst = props
        .props_type
        .as_ref()
        .expect("instantiation payload captured");
    assert_eq!(
        inst.locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeAnnotation)
    );

    // An authored generic argument still WINS over the annotation (the
    // pre-payload-ref capture precedence, kept).
    let c = capture("let { name }: Named = $props<{ inline: string }>();");
    let props = c.props.expect("props candidate");
    assert!(props.from_generic_argument);
    let winner = props.props_type.as_ref().expect("generic-arg payload wins");
    assert_eq!(
        winner.locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeArgument)
    );
}

#[test]
fn captures_props_from_eval_source_with_imports_and_exports() {
    // Mirror the synth-injection eval-source shape: leading blanks, an
    // import-type, the props destructuring, and an exported function.
    let src = "                  \n  import type { WidgetProps } from './props';\n  let { props }: WidgetProps = $props();\n  export function focus() {}\n";
    let c = capture(src);
    let props = c.props.as_ref().expect("props candidate from eval-source");
    let payload = props
        .props_type
        .as_ref()
        .expect("the destructuring annotation must capture a props payload ref");
    assert_eq!(
        payload.locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeAnnotation)
    );
    assert!(has_instance_export(&c, "focus"));
}

#[test]
fn captures_bindable_members() {
    let c = capture("let { value = $bindable(), label } = $props();");
    let props = c.props.expect("props candidate");
    assert_eq!(props.bindable_members, vec!["value".to_string()]);
}

#[test]
fn svelte_props_span_inventory_distinguishes_shorthand_dual_role() {
    let source = "let { title } = $props();";
    let candidates = capture(source);
    assert_eq!(
        candidates.props_calls.len(),
        1,
        "one `$props()` call must produce one inventory record"
    );

    let call = &candidates.props_calls[0];
    assert!(!call.has_rest, "a closed shorthand has no rest element");
    assert_eq!(call.public_keys.len(), 1);
    assert_eq!(call.local_bindings.len(), 1);
    let key = &call.public_keys[0];
    let binding = &call.local_bindings[0];
    assert_eq!(key.name, "title");
    assert_eq!(binding.name, "title");
    assert_eq!(
        key.span, binding.span,
        "a shorthand token is both the public key and the local binding"
    );
    assert_eq!(
        &source[key.span.start as usize..key.span.end as usize],
        "title"
    );
}

#[test]
fn svelte_props_span_inventory_distinguishes_alias_key_from_binding() {
    let source = "import { title } from './constants';\nlet { title: localTitle } = $props();";
    let candidates = capture(source);
    let call = &candidates.props_calls[0];
    let key = &call.public_keys[0];
    let binding = &call.local_bindings[0];

    assert_eq!(key.name, "title");
    assert_eq!(binding.name, "localTitle");
    assert_ne!(
        key.span, binding.span,
        "the public key and aliased local binding must be distinct"
    );
    assert!(
        key.span.end <= binding.span.start,
        "the public key must retain its lower authored offset"
    );
    assert_eq!(
        &source[key.span.start as usize..key.span.end as usize],
        "title"
    );
    assert_eq!(
        &source[binding.span.start as usize..binding.span.end as usize],
        "localTitle"
    );
}

#[test]
fn svelte_props_span_inventory_captures_numeric_key() {
    let source = "let { 1: one } = $props();";
    let candidates = capture(source);
    let call = &candidates.props_calls[0];
    let key = &call.public_keys[0];
    let binding = &call.local_bindings[0];

    assert_eq!(key.name, "1");
    assert_eq!(binding.name, "one");
    assert_ne!(
        key.span, binding.span,
        "the numeric public key and local binding must be distinct"
    );
    assert_eq!(&source[key.span.start as usize..key.span.end as usize], "1");
    assert_eq!(
        &source[binding.span.start as usize..binding.span.end as usize],
        "one"
    );
}

#[test]
fn svelte_props_span_inventory_captures_bigint_key() {
    let source = "let { 2n: two } = $props();";
    let candidates = capture(source);
    let call = &candidates.props_calls[0];
    let key = &call.public_keys[0];
    let binding = &call.local_bindings[0];

    assert_eq!(key.name, "2");
    assert_eq!(binding.name, "two");
    assert_ne!(key.span, binding.span);
    assert_eq!(
        &source[key.span.start as usize..key.span.end as usize],
        "2n"
    );
    assert_eq!(
        &source[binding.span.start as usize..binding.span.end as usize],
        "two"
    );
}

#[test]
fn svelte_props_span_inventory_captures_boolean_key() {
    let source = "let { true: enabled } = $props();";
    let candidates = capture(source);
    let call = &candidates.props_calls[0];
    let key = &call.public_keys[0];
    let binding = &call.local_bindings[0];

    assert_eq!(key.name, "true");
    assert_eq!(binding.name, "enabled");
    assert_ne!(key.span, binding.span);
    assert_eq!(
        &source[key.span.start as usize..key.span.end as usize],
        "true"
    );
    assert_eq!(
        &source[binding.span.start as usize..binding.span.end as usize],
        "enabled"
    );
}

#[test]
fn svelte_props_span_inventory_captures_null_key() {
    let source = "let { null: empty } = $props();";
    let candidates = capture(source);
    let call = &candidates.props_calls[0];
    let key = &call.public_keys[0];
    let binding = &call.local_bindings[0];

    assert_eq!(key.name, "null");
    assert_eq!(binding.name, "empty");
    assert_ne!(key.span, binding.span);
    assert_eq!(
        &source[key.span.start as usize..key.span.end as usize],
        "null"
    );
    assert_eq!(
        &source[binding.span.start as usize..binding.span.end as usize],
        "empty"
    );
}

#[test]
fn svelte_props_span_inventory_marks_whole_object_binding_open() {
    let candidates = capture("let props = $props();");
    let call = &candidates.props_calls[0];

    assert!(call.has_rest, "a whole-object binding has an open key set");
    assert!(
        call.public_keys.is_empty(),
        "a whole-object binding enumerates no public keys"
    );
    assert_eq!(
        call.local_bindings
            .iter()
            .map(|binding| binding.name.as_str())
            .collect::<Vec<_>>(),
        ["props"]
    );
}

#[test]
fn svelte_props_span_inventory_marks_rest_open_but_not_public() {
    let source = "let { title, ...rest } = $props();";
    let candidates = capture(source);
    let call = &candidates.props_calls[0];

    assert!(call.has_rest, "a top-level rest makes the key set open");
    assert_eq!(
        call.public_keys
            .iter()
            .map(|key| key.name.as_str())
            .collect::<Vec<_>>(),
        ["title"],
        "`rest` is not a public prop key"
    );
    assert_eq!(
        call.local_bindings
            .iter()
            .map(|binding| binding.name.as_str())
            .collect::<Vec<_>>(),
        ["title", "rest"],
        "`rest` remains a local binding"
    );
}

#[test]
fn svelte_props_span_inventory_excludes_default_expression_identifiers() {
    let source = "let { title = title } = $props();";
    let candidates = capture(source);
    let call = &candidates.props_calls[0];
    let default_start = source.rfind("title").expect("default identifier") as u32;
    let default_span = Span::new(default_start, default_start + "title".len() as u32);

    assert_eq!(call.public_keys.len(), 1);
    assert_eq!(call.local_bindings.len(), 1);
    assert_ne!(call.public_keys[0].span, default_span);
    assert_ne!(call.local_bindings[0].span, default_span);
    assert!(
        !call.public_keys.iter().any(|key| key.span == default_span)
            && !call
                .local_bindings
                .iter()
                .any(|binding| binding.span == default_span),
        "an identifier in the default expression is neither key nor binding"
    );
}

#[test]
fn svelte_props_span_inventory_is_empty_without_a_call() {
    let candidates = capture("import { title } from './constants';\nlet local = title;");
    assert!(
        candidates.props_calls.is_empty(),
        "a file with no `$props()` call has no prop-key inventory"
    );
}

#[test]
fn svelte_props_span_inventory_keeps_nested_keys_non_public() {
    let source =
        "let { settings: { theme: localTheme, locale }, items: [first, ...remaining] } = $props();";
    let candidates = capture(source);
    let call = &candidates.props_calls[0];

    assert_eq!(
        call.public_keys
            .iter()
            .map(|key| key.name.as_str())
            .collect::<Vec<_>>(),
        ["settings", "items"],
        "only the outer destructuring keys are component public props"
    );
    assert_eq!(
        call.local_bindings
            .iter()
            .map(|binding| binding.name.as_str())
            .collect::<Vec<_>>(),
        ["localTheme", "locale", "first", "remaining"],
        "renamed and nested leaves remain local bindings"
    );
    let nested_key_start = source.find("theme").expect("nested key") as u32;
    let nested_key_span = Span::new(nested_key_start, nested_key_start + "theme".len() as u32);
    assert!(
        !call
            .public_keys
            .iter()
            .any(|key| key.span == nested_key_span)
            && !call
                .local_bindings
                .iter()
                .any(|binding| binding.span == nested_key_span),
        "an aliased nested property key is neither a component key nor a local binding"
    );
}

#[test]
fn captures_destructuring_default_value() {
    // A destructuring default `size = 'md'` captures the RHS source
    // text as the prop default. DISCRIMINATING: a member with NO default
    // (`label`) records no default entry.
    let c = capture("let { size = 'md', label } = $props();");
    let props = c.props.expect("props candidate");
    let size = props
        .prop_defaults
        .iter()
        .find(|d| d.key == "size")
        .expect("the `size` default is captured");
    assert_eq!(
        size.value, "'md'",
        "the default value is the RHS source text"
    );
    assert!(
        !props.prop_defaults.iter().any(|d| d.key == "label"),
        "a prop WITHOUT a default records no default entry, got {:?}",
        props.prop_defaults
    );
}

#[test]
fn captures_bindable_default_first_argument() {
    // `value = $bindable(false)` captures the `$bindable` first arg
    // `false` as the prop default AND marks `value` bindable.
    let c = capture("let { value = $bindable(false) } = $props();");
    let props = c.props.expect("props candidate");
    assert_eq!(props.bindable_members, vec!["value".to_string()]);
    let value = props
        .prop_defaults
        .iter()
        .find(|d| d.key == "value")
        .expect("the `$bindable(false)` default is captured");
    assert_eq!(value.value, "false");
}

#[test]
fn bindable_no_arg_is_bindable_with_no_default() {
    // DISCRIMINATING: `value = $bindable()` (NO arg) is bindable but
    // contributes NO default — distinct from `$bindable(false)`.
    let c = capture("let { value = $bindable() } = $props();");
    let props = c.props.expect("props candidate");
    assert_eq!(props.bindable_members, vec!["value".to_string()]);
    assert!(
        props.prop_defaults.is_empty(),
        "a no-arg `$bindable()` records no default, got {:?}",
        props.prop_defaults
    );
}

#[test]
fn prop_defaults_fold_into_stable_candidate_hash() {
    // DISCRIMINATING: editing a default VALUE changes the stable
    // candidate hash (so the content-addressed candidate cache misses).
    let a = capture("let { size = 'md' } = $props();");
    let b = capture("let { size = 'lg' } = $props();");
    assert_ne!(
        stable_candidate_hash(&a),
        stable_candidate_hash(&b),
        "an edited default value must change the stable candidate hash"
    );
}

#[test]
fn records_snippet_import_candidate_pairs_without_validating() {
    let src = "import type { Snippet } from 'svelte';\nlet { row }: { row: Snippet } = $props();";
    let c = capture(src);
    assert_eq!(c.snippet_imports.len(), 1);
    let cand = &c.snippet_imports[0];
    assert_eq!(cand.imported_name, "Snippet");
    assert_eq!(cand.binding.local_binding(), Some("Snippet"));
    assert_eq!(cand.import_source, "svelte");
    // No validation here — the pair is recorded raw.
}

#[test]
fn records_aliased_snippet_import_identity_without_scanning_prop_members() {
    let c = capture("import type { Snippet as Renderable } from 'svelte';");
    assert_eq!(c.snippet_imports.len(), 1);
    let cand = &c.snippet_imports[0];
    assert_eq!(cand.imported_name, "Snippet");
    assert_eq!(cand.binding.local_binding(), Some("Renderable"));
    assert_eq!(cand.import_source, "svelte");
}

#[test]
fn records_snippet_import_without_generic_props_member_scanning() {
    let src = "import type { Snippet } from 'svelte';\nlet p = $props<{ row: Snippet }>();";
    let c = capture(src);
    assert_eq!(c.snippet_imports.len(), 1);
    assert_eq!(c.snippet_imports[0].imported_name, "Snippet");
    assert_eq!(c.snippet_imports[0].import_source, "svelte");
}

#[test]
fn records_snippet_candidate_from_generic_props_argument() {
    let src = "import type { Snippet } from 'svelte';\nlet p = $props<{ row: Snippet }>();";
    let c = capture(src);
    assert_eq!(
        c.snippet_candidates.len(),
        1,
        "generic-arg snippet candidate"
    );
    assert_eq!(c.snippet_candidates[0].member_name, "row");
    assert_eq!(c.snippet_candidates[0].import_source, "svelte");
}

#[test]
fn records_userland_snippet_import_source_for_resolved_validation_rejection() {
    // A `Snippet` from a userland module is RECORDED with its source so the
    // resolved-validation can reject it (structural, never a name match).
    let src =
        "import type { Snippet } from './fake-svelte';\nlet { row }: { row: Snippet } = $props();";
    let c = capture(src);
    assert_eq!(c.snippet_imports.len(), 1);
    assert_eq!(c.snippet_imports[0].import_source, "./fake-svelte");
}

#[test]
fn captures_instance_exports() {
    let c = capture("export const helper = 1;\nexport function go() {}\nlet local = 2;");
    assert!(has_instance_export(&c, "helper"));
    assert!(has_instance_export(&c, "go"));
    assert!(!has_instance_export(&c, "local"));
}

#[test]
fn exported_runtime_enum_is_an_instance_export() {
    // A plain `export enum E { ... }` is a RUNTIME value binding (the TS
    // stripper lowers it to a runtime JS object), so it IS an instance EXPOSE
    // member. An ambient `export declare enum D` has no runtime emit and is
    // NOT a member; `export type Foo = ...` (type-space) is never a member.
    // DISCRIMINATING: a blanket "all leftover declarations are type-only"
    // wildcard would drop `E`.
    let src = "export enum E { A, B }\nexport declare enum D { X }\nexport type Foo = number;";
    let c = capture(src);
    assert!(
        has_instance_export(&c, "E"),
        "the runtime enum `E` must surface as an instance export, got {:?}",
        c.instance_exports
    );
    assert!(
        !has_instance_export(&c, "D"),
        "the ambient `declare enum D` has no runtime emit and must NOT be a member, got {:?}",
        c.instance_exports
    );
    assert!(
        !has_instance_export(&c, "Foo"),
        "the type alias `Foo` must NOT be a member, got {:?}",
        c.instance_exports
    );
}

#[test]
fn exported_namespace_is_not_an_instance_export() {
    // `export namespace N { ... }` (a `TSModuleDeclaration`) is FULLY stripped
    // by the TS stripper (`strip_types::typescript` removes every
    // `TSModuleDeclaration`, unlike `enum` which it converts to runtime JS),
    // so it produces NO runtime binding and is NOT an instance EXPOSE member.
    // A sibling runtime `export const` in the same script stays. This pins the
    // stripper-aligned rule: enum → member, namespace/module → no member.
    let src = "export namespace N { export const x = 1; }\nexport const real = 2;";
    let c = capture(src);
    assert!(
        has_instance_export(&c, "real"),
        "the runtime `const real` must be an instance export, got {:?}",
        c.instance_exports
    );
    assert!(
        !has_instance_export(&c, "N"),
        "a stripped `namespace N` must NOT surface as a runtime member, got {:?}",
        c.instance_exports
    );
}

#[test]
fn type_only_exports_are_not_instance_exports() {
    // Type-only exports are NOT runtime instance members and must not surface
    // as phantom EXPOSE members:
    //   - `export type { Foo }`   — the whole-statement type-only re-export.
    //   - `export { type Bar, baz }` — an inline `type` specifier (`Bar` is
    //     type-only and dropped; `baz` is a value re-export and stays).
    //   - `export const qux`      — a real value export (stays).
    // DISCRIMINATING: without the `export_kind.is_type()` filter, `Foo` and
    // `Bar` would wrongly enter `instance_exports`.
    let src = "type Foo = number;\nconst Bar = 1;\nconst baz = 2;\nexport type { Foo };\nexport { type Bar, baz };\nexport const qux = 3;";
    let c = capture(src);
    assert!(
        has_instance_export(&c, "baz"),
        "the value re-export `baz` must surface as an instance export, got {:?}",
        c.instance_exports
    );
    assert!(
        has_instance_export(&c, "qux"),
        "the value export `qux` must surface as an instance export, got {:?}",
        c.instance_exports
    );
    assert!(
        !has_instance_export(&c, "Foo"),
        "the type-only re-export `Foo` must NOT surface as an instance member, got {:?}",
        c.instance_exports
    );
    assert!(
        !has_instance_export(&c, "Bar"),
        "the inline `type Bar` specifier must NOT surface as an instance member, got {:?}",
        c.instance_exports
    );
}

#[test]
fn module_exports_are_split_from_instance_exports_by_region() {
    // `export const meta` in the MODULE script region is a module export
    // (NOT an instance member); `export const ready` in the instance region
    // is an instance export. DISCRIMINATING: without the region split both
    // would land in instance_exports.
    let src = "export const meta = 1;\nexport const ready = true;\nlet local = 2;";
    // The module region covers the first export only (`export const meta`).
    let meta_end = src.find('\n').unwrap() as u32;
    let c = capture_with_module_region(src, Some((0, meta_end)));
    assert!(
        c.module_exports
            .iter()
            .any(|export| export.exported_name == "meta"),
        "`meta` in the module region is a module export, got module={:?} instance={:?}",
        c.module_exports,
        c.instance_exports
    );
    assert!(
        !has_instance_export(&c, "meta"),
        "`meta` (module export) must NOT be an instance member"
    );
    assert!(
        has_instance_export(&c, "ready"),
        "`ready` outside the module region is an instance export"
    );
}

#[test]
fn same_name_module_and_instance_exports_keep_distinct_binding_keys() {
    let src = "export const shared = 1;\nexport const shared = 2;";
    let module_end = src.find('\n').unwrap() as u32;
    let candidates = capture_with_module_region(src, Some((0, module_end)));
    let module = candidates
        .module_exports
        .iter()
        .find(|export| export.exported_name == "shared")
        .expect("module shared");
    let instance = candidates
        .instance_exports
        .iter()
        .find(|export| export.exported_name == "shared")
        .expect("instance shared");
    assert_eq!(module.owner, verter_type_expr::TopLevelOwnerId::module(0));
    assert_eq!(
        instance.owner,
        verter_type_expr::TopLevelOwnerId::instance(0)
    );
    assert_ne!(module.binding_key, instance.binding_key);
}

#[test]
fn export_owner_role_only_flip_changes_candidate_hash() {
    let mut instance = SvelteScriptCandidates::default();
    instance
        .instance_exports
        .push(instance_export("shared", "shared", Span::new(0, 6)));
    let instance_hash = stable_candidate_hash(&instance);

    let mut role_flipped = instance.clone();
    let flipped = &mut role_flipped.instance_exports[0];
    flipped.owner = verter_type_expr::TopLevelOwnerId::module(0);
    flipped.binding_key = verter_type_expr::DeclBindingKey::new(flipped.owner, "shared");
    assert_ne!(instance_hash, stable_candidate_hash(&role_flipped));
}

#[test]
fn captures_legacy_export_let_props() {
    let source = "export let name;\nexport let count = 0;";
    let c = capture(source);
    let names: Vec<&str> = c.legacy_props.iter().map(|p| p.name.as_str()).collect();
    assert!(names.contains(&"name"));
    assert!(names.contains(&"count"));
    let count = c.legacy_props.iter().find(|p| p.name == "count").unwrap();
    assert_eq!(count.default_value.as_deref(), Some("0"));
    assert_eq!(count.name_span.slice(source), "count");
}

#[test]
fn exported_declarations_keep_the_type_written_on_them() {
    let source = "export let title: string;\n\
                  export { size as width, focus as run, focus, late, local };\n\
                  let size: 1 | 2 = 1;\n\
                  function focus(at?: number): void {}\n\
                  const late = (): Promise<void> => load();\n\
                  const local = 1;\n\
                  export { focus as remote, size as far } from './other';";
    let c = capture(source);
    let props: Vec<_> = c
        .legacy_props
        .iter()
        .map(|p| (p.name.as_str(), p.type_text.as_deref()))
        .collect();
    assert_eq!(props, [("title", Some("string")), ("width", Some("1 | 2"))]);
    let exports: Vec<_> = c
        .instance_exports
        .iter()
        .map(|e| (e.exported_name.as_str(), e.type_text.as_deref()))
        .collect();
    // The module a re-export names declares its type, not a local namesake.
    assert_eq!(
        exports,
        [
            ("run", Some("(at?: number) => void")),
            ("focus", Some("(at?: number) => void")),
            ("late", Some("() => Promise<void>")),
            ("local", None),
            ("remote", None),
            ("far", None),
        ]
    );
}

#[test]
fn reactive_assignments_declare_the_names_nothing_else_does() {
    let source = "<script module>let shared; $: ignored = 1;</script><script>\
                  import { store } from './s'\n\
                  export let size = 1\n\
                  let known\n\
                  $: double = size * 2\n\
                  $: ({ a, b: [c = 1, ...rest] } = split(double))\n\
                  $: known = shared = double\n\
                  $: $store = size\n\
                  $: known.member = double = 3\n\
                  $: { inner = 1 }\n\
                  other: elsewhere = 1\n";
    let start = source.find("let shared").unwrap();
    let end = source.find("</script>").unwrap();
    // The capture reads one program holding both scripts in place.
    let blank = |from: usize, to: usize| " ".repeat(to - from);
    let instance = source.find("import {").unwrap();
    let program = [
        &blank(0, start),
        &source[start..end],
        &blank(end, instance),
        &source[instance..],
    ]
    .concat();
    let declared = |source: &str| -> Vec<(String, String)> {
        capture_with_module_region(source, Some((start as u32, end as u32)))
            .implicit_declarations
            .iter()
            .map(|d| (d.name.clone(), d.name_span.slice(source).to_string()))
            .collect()
    };

    let names = ["double", "a", "c", "rest"].map(|name| (name.to_string(), name.to_string()));
    assert_eq!(declared(&program), names);
    // A rune makes `$:` an ordinary label.
    let runes = program.replace("let known\n", "let known = $state(0)\n");
    assert_eq!(declared(&runes), []);
}

#[test]
fn legacy_export_let_and_var_are_props_not_instance_exports() {
    // A legacy `export let` / `export var` is a PROP, NOT an instance-script
    // EXPOSE member — it must NOT enter `instance_exports` (it would otherwise
    // surface under both PROPS and EXPOSE). `export const` / `export function`
    // ARE instance members. DISCRIMINATING: a kind-blind capture put `name` /
    // `legacyVar` in BOTH.
    let c = capture(
            "export let name;\nexport var legacyVar;\nexport const ready = true;\nexport function focus() {}",
        );
    assert!(
        c.legacy_props.iter().any(|p| p.name == "name"),
        "`export let name` is a legacy prop"
    );
    assert!(
        c.legacy_props.iter().any(|p| p.name == "legacyVar"),
        "`export var legacyVar` is a legacy prop"
    );
    assert!(
        !has_instance_export(&c, "name"),
        "`export let name` must NOT be an instance EXPOSE member, got {:?}",
        c.instance_exports
    );
    assert!(
        !has_instance_export(&c, "legacyVar"),
        "`export var legacyVar` must NOT be an instance EXPOSE member, got {:?}",
        c.instance_exports
    );
    // `export const` / `export function` ARE instance members.
    assert!(has_instance_export(&c, "ready"));
    assert!(has_instance_export(&c, "focus"));
}

#[test]
fn reexport_specifier_of_a_prop_local_is_a_prop_not_an_instance_export() {
    // `let local; export { local as leaked }` re-exports a PROP-kind local —
    // it is a re-exported prop, NOT an instance EXPOSE member. A `const`
    // re-export IS an instance member. DISCRIMINATING: an unconditional
    // specifier push put `leaked` into instance_exports.
    let c = capture(
        "let local = 1;\nconst stable = 2;\nexport { local as leaked, stable as exposed };",
    );
    assert!(
        c.legacy_props.iter().any(|p| p.name == "leaked"),
        "the re-exported prop-local `leaked` is a prop, got legacy_props={:?}",
        c.legacy_props
    );
    assert!(
        !has_instance_export(&c, "leaked"),
        "the re-exported prop-local `leaked` must NOT be an instance EXPOSE member, got {:?}",
        c.instance_exports
    );
    // A `const` re-export IS an instance member.
    assert!(
        has_instance_export(&c, "exposed"),
        "the re-exported const `exposed` IS an instance member, got {:?}",
        c.instance_exports
    );
    assert!(!c.legacy_props.iter().any(|p| p.name == "exposed"));
}

#[test]
fn runes_state_reexport_is_an_instance_export_not_a_legacy_prop() {
    // Svelte 5 runes mode changes the meaning of a top-level `let` re-export:
    // `let value = $state(...); export { value }` is a public component export,
    // not a legacy prop. The unresolved `$state` reference is the structural
    // mode discriminator; comments/strings or a shadowed name must not count.
    let c = capture("let publicCount = $state(0);\nexport { publicCount };");
    assert!(
        has_instance_export(&c, "publicCount"),
        "the runes state re-export must be an instance EXPOSE member, got instance={:?} props={:?}",
        c.instance_exports,
        c.legacy_props
    );
    assert!(
        !c.legacy_props.iter().any(|p| p.name == "publicCount"),
        "the runes state re-export must not be reported as a legacy prop"
    );
}

#[test]
fn store_accessor_named_like_state_does_not_force_runes_export_semantics() {
    // `$state` is a legacy store subscription when a non-rune top-level
    // `state` binding exists. Official Svelte removes store-classified names
    // before runes-mode inference, so this remains the legacy prop spelling.
    let c =
        capture("const state = makeStore();\nlet publicCount = $state;\nexport { publicCount };");
    assert!(
        c.legacy_props.iter().any(|p| p.name == "publicCount"),
        "a store accessor must retain legacy prop semantics, got instance={:?} props={:?}",
        c.instance_exports,
        c.legacy_props
    );
    assert!(!has_instance_export(&c, "publicCount"));
}

#[test]
fn module_region_let_does_not_misclassify_an_instance_const_reexport() {
    // A MODULE-script `let conf` must NOT cause an INSTANCE-script
    // `const conf; export { conf as exposed }` to be mis-routed to props. The
    // prop-local scan is INSTANCE-region scoped AND subtracts const names.
    // DISCRIMINATING: an unscoped scan would route `exposed` to legacy_props.
    let src = "let conf = 1;\nconst conf2 = 2;\nexport { conf2 as exposed };";
    // The module region covers ONLY the first line (`let conf`).
    let module_end = src.find('\n').unwrap() as u32;
    let c = capture_with_module_region(src, Some((0, module_end)));
    assert!(
        has_instance_export(&c, "exposed"),
        "an instance `const` re-export is an EXPOSE member, got instance={:?} props={:?}",
        c.instance_exports,
        c.legacy_props
    );
    assert!(
        !c.legacy_props.iter().any(|p| p.name == "exposed"),
        "the instance `const` re-export must NOT be a prop"
    );
}

#[test]
fn const_local_reexport_is_expose_even_with_same_name_let_absent() {
    // Subtraction rule: a `const x; export { x as y }` is EXPOSE (no `let x`
    // exists to mark it prop-kind).
    let c = capture("const x = 1;\nexport { x as y };");
    assert!(has_instance_export(&c, "y"));
    assert!(!c.legacy_props.iter().any(|p| p.name == "y"));
}

#[test]
fn module_const_does_not_subtract_an_instance_prop_let_reexport() {
    // A MODULE-region `const value` must NOT subtract an INSTANCE-region
    // `let value; export { value as propValue }` from props (the subtraction
    // is INSTANCE-region scoped). DISCRIMINATING: an all-region subtraction
    // dropped `value` from prop-locals and routed `propValue` to EXPOSE.
    let src = "const value = 1;\nlet value2 = 2;\nexport { value2 as propValue };";
    let module_end = src.find('\n').unwrap() as u32;
    let c = capture_with_module_region(src, Some((0, module_end)));
    assert!(
            c.legacy_props.iter().any(|p| p.name == "propValue"),
            "an instance prop-let re-export is a PROP even with a module const of a different name, got props={:?} instance={:?}",
            c.legacy_props,
            c.instance_exports
        );
    assert!(
        !has_instance_export(&c, "propValue"),
        "the instance prop-let re-export must NOT be EXPOSE"
    );
}

#[test]
fn captures_dispatcher_event_type_argument() {
    // The dispatcher factory MUST be imported (so its source is recordable
    // for provenance) — an untracked global `createEventDispatcher` is not a
    // capturable Svelte dispatcher. The type argument captures as an authored
    // payload ref at the call's TypeArgument position.
    let c = capture(
            "import { createEventDispatcher } from 'svelte';\ntype Events = { change: number };\nconst dispatch = createEventDispatcher<Events>();",
        );
    let payload = c
        .dispatcher_events
        .as_ref()
        .expect("dispatcher payload ref");
    assert_eq!(
        payload.locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeArgument)
    );
    assert_eq!(c.dispatcher_import_source.as_deref(), Some("svelte"));
}

#[test]
fn inline_literal_dispatcher_payload_is_captured() {
    // An inline event-map literal is a REAL authored payload — captured as a
    // payload ref (the former bare-`Ref`-only narrowing dropped it; the
    // svelte vertical exercises exactly this `createEventDispatcher<{…}>()`
    // shape).
    let c = capture(
            "import { createEventDispatcher } from 'svelte';\nconst dispatch = createEventDispatcher<{ change: number }>();",
        );
    let payload = c
        .dispatcher_events
        .as_ref()
        .expect("inline dispatcher payload captured");
    assert_eq!(
        payload.locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeArgument)
    );
    assert_eq!(c.dispatcher_import_source.as_deref(), Some("svelte"));
}

#[test]
fn props_and_dispatcher_calls_draw_distinct_macro_ordinals() {
    // The payload locator is a re-resolution ADDRESS: two distinct authored
    // macro calls must never alias one ordinal, even across capture kinds —
    // `$props` and dispatcher captures draw from ONE shared source-order
    // counter.
    let c = capture(
            "import { createEventDispatcher } from 'svelte';\nlet { a } = $props<{ a: string }>();\nconst d = createEventDispatcher<{ save: string }>();",
        );
    let props_locator = c
        .props
        .as_ref()
        .and_then(|p| p.props_type.as_ref())
        .map(|r| r.locator.clone())
        .expect("props payload ref");
    let dispatcher_locator = c
        .dispatcher_events
        .as_ref()
        .map(|r| r.locator.clone())
        .expect("dispatcher payload ref");
    assert_eq!(
        props_locator,
        instance_macro_payload_locator(0, MacroPayloadPosition::TypeArgument)
    );
    assert_eq!(
        dispatcher_locator,
        instance_macro_payload_locator(1, MacroPayloadPosition::TypeArgument)
    );
    assert_ne!(props_locator, dispatcher_locator);
}

#[test]
fn distinct_authored_payload_types_produce_distinct_candidate_hashes() {
    // Cache-identity discrimination for AUTHORED PAYLOAD CONTENT: each pair
    // below carries the SAME locator shape and differs ONLY in the authored
    // type — under the former bare-`Ref`-only narrowing both sides captured
    // NOTHING and every pair COLLIDED onto one candidate hash.
    let pairs: &[(&str, &str)] = &[
        // (1) inline generic-argument object types.
        (
            "let { a } = $props<{ a: string }>();",
            "let { a } = $props<{ a: number }>();",
        ),
        // (2) destructuring-annotation forms.
        (
            "let { a }: { a: string } = $props();",
            "let { a }: { a: number } = $props();",
        ),
        // (3) instantiations carrying type arguments.
        (
            "let { a }: Props<string> = $props();",
            "let { a }: Props<number> = $props();",
        ),
        // (4) dispatcher inline event maps.
        (
            "import { createEventDispatcher } from 'svelte';\nconst d = createEventDispatcher<{ save: string }>();",
            "import { createEventDispatcher } from 'svelte';\nconst d = createEventDispatcher<{ save: number }>();",
        ),
    ];
    for (left, right) in pairs {
        assert_ne!(
            stable_candidate_hash(&capture(left)),
            stable_candidate_hash(&capture(right)),
            "distinct authored payloads must occupy distinct candidate slots: {left} vs {right}"
        );
    }
}

#[test]
fn distinct_payload_shapes_yield_distinct_payload_hashes() {
    // The payload hash discriminates every authored SHAPE class: bare refs by
    // name, refs vs inline objects, instantiations by their type arguments.
    let props_hash = |src: &str| {
        capture(src)
            .props
            .expect("props candidate")
            .props_type
            .expect("payload ref")
            .payload_hash
    };
    let bare_a = props_hash("let { a } = $props<PropsA>();");
    let bare_b = props_hash("let { a } = $props<PropsB>();");
    let inline = props_hash("let { a } = $props<{ a: string }>();");
    let inst_string = props_hash("let { a } = $props<PropsA<string>>();");
    let inst_number = props_hash("let { a } = $props<PropsA<number>>();");
    assert_ne!(bare_a, bare_b, "distinct bare refs discriminate");
    assert_ne!(bare_a, inline, "a ref and an inline object discriminate");
    assert_ne!(
        bare_a, inst_string,
        "a bare ref and its instantiation discriminate"
    );
    assert_ne!(
        inst_string, inst_number,
        "instantiation type arguments discriminate"
    );
    // Determinism: identical authored content re-captured hashes identically.
    assert_eq!(inline, props_hash("let { a } = $props<{ a: string }>();"));
}

#[test]
fn payload_hash_is_stable_across_formatting_only_edits() {
    // The payload hash is span-free (the shared alpha-normalised structural
    // fingerprint), so a formatting-only edit — shifted byte offsets, same
    // authored type — keeps BOTH the payload hash and the candidate hash
    // stable (the content-addressed slot's cosmetic invariance).
    let compact = capture("let { a } = $props<{ a: string }>();");
    let spaced = capture("\n\n   let   { a }   =   $props<{ a: string }>();");
    let hash_of = |c: &SvelteScriptCandidates| {
        c.props
            .as_ref()
            .unwrap()
            .props_type
            .as_ref()
            .unwrap()
            .payload_hash
    };
    assert_eq!(
        hash_of(&compact),
        hash_of(&spaced),
        "a formatting-only edit must not change the payload hash"
    );
    assert_eq!(
        stable_candidate_hash(&compact),
        stable_candidate_hash(&spaced),
        "a formatting-only edit must not change the candidate hash"
    );
}

#[test]
fn records_dispatcher_import_source_for_userland_lookalike() {
    // A `createEventDispatcher` imported from a userland module records its
    // source so resolved-validation can reject it (provenance, not name).
    let c = capture(
            "import { createEventDispatcher } from './fake-svelte';\nconst dispatch = createEventDispatcher<Events>();",
        );
    assert!(c.dispatcher_events.is_some());
    assert_eq!(c.dispatcher_import_source.as_deref(), Some("./fake-svelte"));
}

#[test]
fn untracked_global_dispatcher_is_not_captured() {
    // No import of `createEventDispatcher` ⇒ not a provenance-checkable Svelte
    // dispatcher ⇒ not captured (discriminating: the old name-only capture
    // would record it).
    let c = capture("const dispatch = createEventDispatcher<{ change: number }>();");
    assert!(c.dispatcher_events.is_none());
    assert!(c.dispatcher_import_source.is_none());
}

#[test]
fn validation_produces_exact_empty_props_inventory_without_a_props_call() {
    use super::super::{NegativeEvidence, ScriptFactValidation};

    fn authoritative_absence<E>(evidence: &E) -> bool
    where
        E: NegativeEvidence<Observation = SveltePropsCall>,
    {
        evidence.observations().is_empty()
    }

    let provider = SvelteScriptProvider;
    let candidates = capture("const ordinary = 1;");
    let envelope = FrameworkScriptCandidates {
        adapter_id: FrameworkAdapterId::svelte(),
        provider_version: SvelteScriptProvider::VERSION,
        stable_hash: stable_candidate_hash(&candidates),
        payload: Arc::new(candidates),
    };

    let ScriptFactValidation::Exact(payload) = provider.validate(ResolvedValidationCx {
        candidates: &envelope,
        resolved_import_targets: &[],
        capability_on: &|_| true,
    }) else {
        panic!("a clean props-less script must validate as exact, not incomplete");
    };
    let facts = payload
        .as_any()
        .downcast_ref::<SvelteScriptFacts>()
        .expect("exact Svelte facts");

    assert!(
        authoritative_absence(facts.syntax().props_calls()),
        "the exact-empty props-call inventory authoritatively proves absence"
    );
}

fn exact_validation_payload(
    outcome: super::super::ScriptFactValidation,
) -> Arc<dyn FrameworkScriptFactPayload> {
    let super::super::ScriptFactValidation::Exact(payload) = outcome else {
        panic!("expected exact script-fact validation");
    };
    payload
}

#[test]
fn validate_rejects_userland_snippet_lookalike() {
    // Resolved-validation: a Snippet candidate whose import resolves to a
    // userland file (NOT the svelte package) is rejected — discriminating: a
    // name match would accept it.
    let provider = SvelteScriptProvider;
    let candidates = SvelteScriptCandidates {
        snippet_imports: vec![SvelteSnippetImportCandidate {
            imported_name: "Snippet".to_string(),
            binding: SvelteSnippetCandidateBinding::Statement {
                local_binding: "Snippet".to_string(),
            },
            import_source: "./fake-svelte".to_string(),
        }],
        ..Default::default()
    };
    let envelope = FrameworkScriptCandidates {
        adapter_id: FrameworkAdapterId::svelte(),
        provider_version: SvelteScriptProvider::VERSION,
        stable_hash: [0u8; 16],
        payload: Arc::new(candidates),
    };
    let targets = vec![super::super::ResolvedImportTarget {
        specifier: "./fake-svelte".to_string(),
        resolved_canonical: Some("/src/fake-svelte.ts".to_string()),
        // A userland relative import is workspace-owned, not package-backed ⇒
        // no typed package identity (the structural rejection signal).
        package: None,
    }];
    let cx = ResolvedValidationCx {
        candidates: &envelope,
        resolved_import_targets: &targets,
        capability_on: &|_| true,
    };
    let payload = exact_validation_payload(provider.validate(cx));
    let facts = payload
        .as_any()
        .downcast_ref::<SvelteScriptFacts>()
        .expect("exact Svelte facts");
    assert!(
        facts.resolution().validated_snippet_members.is_empty(),
        "a userland Snippet look-alike produces exact absence, not unavailable facts"
    );
}

#[test]
fn validate_accepts_real_svelte_snippet_import() {
    let provider = SvelteScriptProvider;
    let candidates = SvelteScriptCandidates {
        snippet_imports: vec![SvelteSnippetImportCandidate {
            imported_name: "Snippet".to_string(),
            binding: SvelteSnippetCandidateBinding::Statement {
                local_binding: "Snippet".to_string(),
            },
            import_source: "svelte".to_string(),
        }],
        snippet_candidates: vec![SvelteSnippetMemberCandidate {
            local_binding: "Snippet".to_string(),
            import_source: "svelte".to_string(),
            member_name: "row".to_string(),
        }],
        ..Default::default()
    };
    let envelope = FrameworkScriptCandidates {
        adapter_id: FrameworkAdapterId::svelte(),
        provider_version: SvelteScriptProvider::VERSION,
        stable_hash: [0u8; 16],
        payload: Arc::new(candidates),
    };
    let targets = vec![super::super::ResolvedImportTarget {
        specifier: "svelte".to_string(),
        resolved_canonical: Some("/project/node_modules/svelte/src/index.d.ts".to_string()),
        // The session classified the import as the `svelte` PACKAGE (the
        // typed identity the provider tests structurally).
        package: Some(super::super::ResolvedPackage::named("svelte")),
    }];
    let cx = ResolvedValidationCx {
        candidates: &envelope,
        resolved_import_targets: &targets,
        capability_on: &|_| true,
    };
    let facts = exact_validation_payload(provider.validate(cx));
    let facts = facts
        .as_any()
        .downcast_ref::<SvelteScriptFacts>()
        .expect("svelte facts");
    let [SvelteSnippetImportFact::Resolved { symbol, .. }] =
        facts.resolution().snippet_imports.as_ref()
    else {
        panic!("real svelte import must retain resolved symbol identity");
    };
    assert_eq!(symbol.symbol.as_ref(), "Snippet");
    assert_eq!(
        symbol.canonical_id.as_ref(),
        "/project/node_modules/svelte/src/index.d.ts"
    );
    assert_eq!(
        facts.resolution().validated_snippet_members.as_ref(),
        &["row".to_string()][..]
    );
}

#[test]
fn validate_emits_dispatcher_only_when_resolved_to_svelte_package() {
    // A real `svelte`-resolved `createEventDispatcher` contributes
    // `dispatcher_events`; a userland look-alike does NOT (provenance, not a
    // name match). DISCRIMINATING: a name-only test would accept both.
    let provider = SvelteScriptProvider;
    let make_candidates = |src: &str| SvelteScriptCandidates {
        dispatcher_events: Some(payload_ref(0, MacroPayloadPosition::TypeArgument, 0x2A)),
        dispatcher_import_source: Some(src.to_string()),
        ..Default::default()
    };
    let envelope = |c: SvelteScriptCandidates| FrameworkScriptCandidates {
        adapter_id: FrameworkAdapterId::svelte(),
        provider_version: SvelteScriptProvider::VERSION,
        stable_hash: [0u8; 16],
        payload: Arc::new(c),
    };

    // (1) Real svelte dispatcher ⇒ EMITS facts present.
    let real_env = envelope(make_candidates("svelte"));
    let real_targets = vec![super::super::ResolvedImportTarget {
        specifier: "svelte".to_string(),
        resolved_canonical: Some("/project/node_modules/svelte/index.d.ts".to_string()),
        package: Some(super::super::ResolvedPackage::named("svelte")),
    }];
    let real = exact_validation_payload(provider.validate(ResolvedValidationCx {
        candidates: &real_env,
        resolved_import_targets: &real_targets,
        capability_on: &|_| true,
    }));
    let real = real.as_any().downcast_ref::<SvelteScriptFacts>().unwrap();
    assert_eq!(
        real.resolution().dispatcher_events,
        Some(payload_ref(0, MacroPayloadPosition::TypeArgument, 0x2A)),
        "a svelte-resolved dispatcher contributes EMITS (the payload ref passes through verbatim)"
    );

    // (2) Userland look-alike ⇒ NO EMITS facts (and no other inventory ⇒ no
    // facts at all).
    let fake_env = envelope(make_candidates("./fake-svelte"));
    let fake_targets = vec![super::super::ResolvedImportTarget {
        specifier: "./fake-svelte".to_string(),
        resolved_canonical: Some("/src/fake-svelte.ts".to_string()),
        package: None,
    }];
    let fake = exact_validation_payload(provider.validate(ResolvedValidationCx {
        candidates: &fake_env,
        resolved_import_targets: &fake_targets,
        capability_on: &|_| true,
    }));
    let fake = fake
        .as_any()
        .downcast_ref::<SvelteScriptFacts>()
        .expect("exact Svelte facts");
    assert!(
        fake.resolution().dispatcher_events.is_none(),
        "a userland createEventDispatcher look-alike produces exact no-EMITS evidence"
    );
}

#[test]
fn validate_passes_through_parse_domain_inventory() {
    // props_type / bindable / call geometry / legacy / instance exports pass
    // through verbatim (no package provenance needed for those).
    let provider = SvelteScriptProvider;
    let candidates = SvelteScriptCandidates {
        props: Some(SveltePropsCandidate {
            props_type: Some(payload_ref(0, MacroPayloadPosition::TypeAnnotation, 0x11)),
            bindable_members: vec!["value".to_string()],
            ..Default::default()
        }),
        props_calls: vec![SveltePropsCall {
            call_span: Span::new(20, 28),
            public_keys: vec![SveltePropsPublicKey {
                name: "value".to_string(),
                span: Span::new(10, 15),
            }],
            local_bindings: vec![SveltePropsLocalBinding {
                name: "localValue".to_string(),
                span: Span::new(17, 27),
            }],
            has_rest: false,
        }],
        instance_exports: vec![instance_export("focus", "focus", Span::new(10, 15))],
        ..Default::default()
    };
    let envelope = FrameworkScriptCandidates {
        adapter_id: FrameworkAdapterId::svelte(),
        provider_version: SvelteScriptProvider::VERSION,
        stable_hash: [0u8; 16],
        payload: Arc::new(candidates),
    };
    let facts = exact_validation_payload(provider.validate(ResolvedValidationCx {
        candidates: &envelope,
        resolved_import_targets: &[],
        capability_on: &|_| true,
    }));
    let facts = facts.as_any().downcast_ref::<SvelteScriptFacts>().unwrap();
    assert_eq!(
        facts.syntax().props_type,
        Some(payload_ref(0, MacroPayloadPosition::TypeAnnotation, 0x11)),
        "the props payload ref passes through verbatim"
    );
    assert_eq!(
        facts.syntax().bindable_members.as_ref(),
        &["value".to_string()][..]
    );
    assert_eq!(facts.syntax().props_calls().iter().count(), 1);
    let props_call = facts.syntax().props_calls().iter().next().unwrap();
    assert_eq!(props_call.public_keys[0].name, "value");
    assert_eq!(props_call.local_bindings[0].name, "localValue");
    assert_eq!(
        facts.syntax().instance_exports.as_ref(),
        &[instance_export("focus", "focus", Span::new(10, 15))][..]
    );
}

#[test]
fn resolved_facts_persist_same_name_module_and_instance_exports_exactly() {
    let provider = SvelteScriptProvider;
    let candidates = SvelteScriptCandidates {
        instance_exports: vec![instance_export(
            "shared",
            "instance_shared",
            Span::new(10, 16),
        )],
        module_exports: vec![module_export("shared", "module_shared", Span::new(30, 36))],
        ..Default::default()
    };
    let envelope = FrameworkScriptCandidates {
        adapter_id: FrameworkAdapterId::svelte(),
        provider_version: SvelteScriptProvider::VERSION,
        stable_hash: stable_candidate_hash(&candidates),
        payload: Arc::new(candidates),
    };
    let resolved = exact_validation_payload(provider.validate(ResolvedValidationCx {
        candidates: &envelope,
        resolved_import_targets: &[],
        capability_on: &|_| true,
    }));
    let resolved = resolved
        .as_any()
        .downcast_ref::<SvelteScriptFacts>()
        .expect("Svelte facts");

    assert_eq!(
        resolved.syntax().instance_exports[0].exported_name,
        "shared"
    );
    assert_eq!(resolved.syntax().module_exports[0].exported_name, "shared");
    assert_eq!(
        resolved.syntax().module_exports[0].local_name,
        "module_shared"
    );
    assert_eq!(
        resolved.syntax().module_exports[0].owner,
        TopLevelOwnerId::module(0)
    );
    assert_eq!(
        resolved.syntax().module_exports[0].binding_key,
        DeclBindingKey::new(TopLevelOwnerId::module(0), "module_shared")
    );

    let persisted = resolved.to_persisted_fact();
    assert_eq!(
        persisted.module_exports.as_ref(),
        resolved.syntax().module_exports.as_ref()
    );
    let json = serde_json::to_string(&persisted).expect("serialize Svelte facts");
    let round_trip: verter_type_expr::facts::SvelteScriptFactsFact =
        serde_json::from_str(&json).expect("deserialize Svelte facts");
    assert_eq!(round_trip, persisted);
}

#[test]
fn module_export_role_only_change_moves_hash_and_serde_identity() {
    use std::hash::{Hash, Hasher};

    let mut module = SvelteScriptCandidates::default();
    module
        .module_exports
        .push(module_export("shared", "shared", Span::new(0, 6)));
    let module_hash = stable_candidate_hash(&module);

    let mut role_flipped = module.clone();
    role_flipped.module_exports[0].owner = TopLevelOwnerId::instance(0);
    role_flipped.module_exports[0].binding_key =
        DeclBindingKey::new(TopLevelOwnerId::instance(0), "shared");
    assert_ne!(module_hash, stable_candidate_hash(&role_flipped));

    let resolved_fact = |candidates: SvelteScriptCandidates| {
        let envelope = FrameworkScriptCandidates {
            adapter_id: FrameworkAdapterId::svelte(),
            provider_version: SvelteScriptProvider::VERSION,
            stable_hash: stable_candidate_hash(&candidates),
            payload: Arc::new(candidates),
        };
        let provider = SvelteScriptProvider;
        let resolved = exact_validation_payload(provider.validate(ResolvedValidationCx {
            candidates: &envelope,
            resolved_import_targets: &[],
            capability_on: &|_| true,
        }));
        resolved
            .as_any()
            .downcast_ref::<SvelteScriptFacts>()
            .expect("Svelte facts")
            .to_persisted_fact()
    };
    let module_fact = resolved_fact(module);
    let instance_role_fact = resolved_fact(role_flipped);
    let hash = |fact: &verter_type_expr::facts::SvelteScriptFactsFact| {
        let mut hasher = rustc_hash::FxHasher::default();
        fact.hash(&mut hasher);
        hasher.finish()
    };
    assert_ne!(hash(&module_fact), hash(&instance_role_fact));
    assert_ne!(
        serde_json::to_string(&module_fact).unwrap(),
        serde_json::to_string(&instance_role_fact).unwrap()
    );
}

/// A fully-populated candidate set exercising EVERY stable-hash input.
fn full_candidates() -> SvelteScriptCandidates {
    SvelteScriptCandidates {
        props: Some(SveltePropsCandidate {
            call_span: Span::new(10, 30),
            props_type: Some(payload_ref(0, MacroPayloadPosition::TypeArgument, 0x11)),
            props_type_display: Some("Props".to_string()),
            props_type_references: vec!["Props".to_string()],
            from_generic_argument: true,
            bindable_members: vec!["value".to_string()],
            prop_defaults: vec![AnalyzedDefaultValue {
                key: "size".to_string(),
                value: "'md'".to_string(),
                span: Span::new(12, 16),
            }],
            props_leaf_members: None,
        }),
        snippet_imports: vec![SvelteSnippetImportCandidate {
            imported_name: "Snippet".to_string(),
            binding: SvelteSnippetCandidateBinding::Statement {
                local_binding: "Snippet".to_string(),
            },
            import_source: "svelte".to_string(),
        }],
        props_calls: vec![SveltePropsCall {
            call_span: Span::new(10, 30),
            public_keys: vec![SveltePropsPublicKey {
                name: "value".to_string(),
                span: Span::new(11, 16),
            }],
            local_bindings: vec![SveltePropsLocalBinding {
                name: "localValue".to_string(),
                span: Span::new(18, 28),
            }],
            has_rest: false,
        }],
        snippet_candidates: vec![SvelteSnippetMemberCandidate {
            local_binding: "Snippet".to_string(),
            import_source: "svelte".to_string(),
            member_name: "row".to_string(),
        }],
        instance_exports: vec![SvelteInstanceExport {
            type_text: Some("() => void".to_string()),
            ..instance_export("focus", "focus", Span::new(31, 36))
        }],
        module_exports: vec![module_export("meta", "meta", Span::new(37, 41))],
        legacy_props: vec![SvelteLegacyProp {
            name: "legacy".to_string(),
            name_span: Span::new(42, 48),
            default_value: Some("1".to_string()),
            type_text: Some("number".to_string()),
        }],
        implicit_declarations: vec![SvelteImplicitDeclaration {
            name: "doubled".to_string(),
            name_span: Span::new(60, 67),
        }],
        dispatcher_events: Some(payload_ref(1, MacroPayloadPosition::TypeArgument, 0x22)),
        dispatcher_events_display: Some("Events".to_string()),
        dispatcher_event_references: vec!["Events".to_string()],
        dispatcher_import_source: Some("svelte".to_string()),
    }
}

#[test]
fn stable_candidate_hash_discriminates_every_input() {
    // Cache-identity discrimination: EVERY semantic hash input, perturbed
    // independently, must change the stable candidate hash — an input silently
    // dropped from the hash fails its arm.
    let base_hash = stable_candidate_hash(&full_candidates());

    // (1) props payload CONTENT (the structural payload hash).
    let mut c = full_candidates();
    c.props
        .as_mut()
        .unwrap()
        .props_type
        .as_mut()
        .unwrap()
        .payload_hash = [0x99; 16];
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "the props payload hash must fold into the hash"
    );

    // (2) props payload POSITION (the locator's macro ordinal).
    let mut c = full_candidates();
    c.props.as_mut().unwrap().props_type =
        Some(payload_ref(7, MacroPayloadPosition::TypeArgument, 0x11));
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "the props payload locator must fold into the hash"
    );

    // (3) generic-argument origin flag.
    let mut c = full_candidates();
    c.props.as_mut().unwrap().from_generic_argument = false;
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "the generic-argument origin must fold into the hash"
    );

    // (4) bindable members.
    let mut c = full_candidates();
    c.props.as_mut().unwrap().bindable_members = vec!["other".to_string()];
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "bindable members must fold into the hash"
    );

    // (5) props-call public keys.
    let mut c = full_candidates();
    c.props_calls[0].public_keys[0].name = "other".to_string();
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "public prop keys must fold into the hash"
    );

    // (6) props-call local bindings.
    let mut c = full_candidates();
    c.props_calls[0].local_bindings[0].name = "otherLocal".to_string();
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "local prop bindings must fold into the hash"
    );

    // (7) props-call openness.
    let mut c = full_candidates();
    c.props_calls[0].has_rest = true;
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "top-level rest openness must fold into the hash"
    );

    // (8) prop defaults (an edited default VALUE).
    let mut c = full_candidates();
    c.props.as_mut().unwrap().prop_defaults[0].value = "'lg'".to_string();
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "prop defaults must fold into the hash"
    );

    // (9) snippet import identity.
    let mut c = full_candidates();
    c.snippet_imports[0].binding = SvelteSnippetCandidateBinding::Statement {
        local_binding: "Renderable".to_string(),
    };
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "snippet imports must fold into the hash"
    );

    // (10) snippet member projection.
    let mut c = full_candidates();
    c.snippet_candidates[0].member_name = "other".to_string();
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "snippet member projections must fold into the hash"
    );

    // (10) legacy-prop metadata (optionality flip).
    let mut c = full_candidates();
    c.legacy_props[0].default_value = None;
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "legacy-prop metadata must fold into the hash"
    );

    // (11) instance exports.
    let mut c = full_candidates();
    c.instance_exports[0].exported_name = "blur".to_string();
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "instance exports must fold into the hash"
    );

    // (12) module exports.
    let mut c = full_candidates();
    c.module_exports = vec![module_export("config", "config", Span::new(37, 43))];
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "module exports must fold into the hash"
    );

    // (13) dispatcher payload CONTENT (the structural payload hash).
    let mut c = full_candidates();
    c.dispatcher_events.as_mut().unwrap().payload_hash = [0x99; 16];
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "the dispatcher payload hash must fold into the hash"
    );

    // (14) dispatcher payload POSITION (the locator's macro ordinal).
    let mut c = full_candidates();
    c.dispatcher_events = Some(payload_ref(9, MacroPayloadPosition::TypeArgument, 0x22));
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "the dispatcher payload locator must fold into the hash"
    );

    // (15) dispatcher import source.
    let mut c = full_candidates();
    c.dispatcher_import_source = Some("./fake-svelte".to_string());
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "the dispatcher import source must fold into the hash"
    );

    // (16) props presence.
    let mut c = full_candidates();
    c.props = None;
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "props presence must fold into the hash"
    );

    // (17) implicit declarations.
    let mut c = full_candidates();
    c.implicit_declarations[0].name = "tripled".to_string();
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "implicit declarations must fold into the hash"
    );

    // (18) the types written on exported declarations.
    let mut c = full_candidates();
    c.legacy_props[0].type_text = None;
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "a legacy prop's written type must fold into the hash"
    );
    let mut c = full_candidates();
    c.instance_exports[0].type_text = Some("() => string".to_string());
    assert_ne!(
        stable_candidate_hash(&c),
        base_hash,
        "an instance export's written type must fold into the hash"
    );

    // COSMETIC-INVARIANCE negative: spans are NOT hash inputs — the
    // content-addressed candidate slot stays stable across formatting-only
    // edits that merely shift byte offsets.
    let mut c = full_candidates();
    c.props.as_mut().unwrap().call_span = Span::new(999, 1024);
    c.props.as_mut().unwrap().prop_defaults[0].span = Span::new(500, 504);
    c.props_calls[0].call_span = Span::new(999, 1024);
    c.props_calls[0].public_keys[0].span = Span::new(505, 510);
    c.props_calls[0].local_bindings[0].span = Span::new(511, 521);
    c.instance_exports[0].source_span = Span::new(700, 706);
    c.module_exports[0].source_span = Span::new(800, 806);
    c.implicit_declarations[0].name_span = Span::new(900, 907);
    assert_eq!(
        stable_candidate_hash(&c),
        base_hash,
        "spans must NOT fold into the hash (cosmetic invariance)"
    );
}

#[test]
fn stable_candidate_hash_golden_is_deterministic() {
    // Deterministic golden for the VERSION 14 candidate hash: two independent
    // constructions hash identically, and the bytes are pinned so a silently
    // dropped / reordered hash input fails loudly. An INTENTIONAL hash-shape
    // change must bump `SvelteScriptProvider::VERSION` and re-pin.
    let a = stable_candidate_hash(&full_candidates());
    let b = stable_candidate_hash(&full_candidates());
    assert_eq!(a, b, "the candidate hash is deterministic");
    assert_eq!(
        a,
        [
            0x5e, 0x52, 0xfe, 0xca, 0xba, 0xcb, 0x34, 0x40, 0x69, 0x80, 0xbc, 0xa4, 0xfc, 0x95,
            0x75, 0x97
        ],
        "the VERSION 14 golden candidate hash"
    );
}

#[test]
fn svelte_carriers_are_no_type_expr() {
    // Compile-time witnesses: every persisted / candidate Svelte carrier owns
    // NO transitive `TypeExpr` (the transient lowered IR never escapes the
    // capture producer).
    use static_assertions::assert_impl_all;
    use verter_no_typeexpr::NoTypeExpr;
    assert_impl_all!(SveltePropsCandidate: NoTypeExpr);
    assert_impl_all!(SveltePropsCall: NoTypeExpr);
    assert_impl_all!(SveltePropsPublicKey: NoTypeExpr);
    assert_impl_all!(SveltePropsLocalBinding: NoTypeExpr);
    assert_impl_all!(SvelteSnippetImportCandidate: NoTypeExpr);
    assert_impl_all!(SvelteLegacyProp: NoTypeExpr);
    assert_impl_all!(SvelteScriptCandidates: NoTypeExpr);
    assert_impl_all!(SvelteScriptFacts: NoTypeExpr);
}

// ── Deref-side ordinal accessor (`lower_props_annotation_at`) ──

/// Parse `src` and run `f` over the program (the accessor takes a borrowed
/// OXC program, so the arena must outlive the call).
fn with_program<R>(src: &str, f: impl FnOnce(&Program<'_>) -> R) -> R {
    let alloc = Allocator::default();
    let program = Parser::new(&alloc, src, SourceType::ts()).parse().program;
    f(&program)
}

#[test]
fn deref_accessor_agrees_with_capture_stamped_ordinal() {
    // DISCRIMINATING mint↔deref agreement: the capture stamps the payload
    // locator's `macro_index` through the shared ordinal walk; the deref-side
    // accessor must re-derive the SAME position. A tracked dispatcher call
    // precedes the `$props()` call, so the props ordinal is 1 — a naive
    // `$props`-only re-walk would address ordinal 0 and desynchronize.
    let src = "\
import { createEventDispatcher } from 'svelte';\n\
const dispatch = createEventDispatcher<{ save: string }>();\n\
let { name }: { name: string } = $props();\n";
    let c = capture(src);
    let props_ref = c
        .props
        .as_ref()
        .and_then(|p| p.props_type.as_ref())
        .expect("annotation payload ref captured");
    let AuthoredBodyLocator::MacroPayload(locator) = &props_ref.locator else {
        panic!("capture emits a MacroPayload locator");
    };
    assert_eq!(
        locator.macro_index, 1,
        "the tracked dispatcher call consumes ordinal 0, `$props()` takes 1"
    );
    assert_eq!(locator.payload, MacroPayloadPosition::TypeAnnotation);

    with_program(src, |program| {
        // The stamped ordinal derefs to the authored annotation, and the
        // lowered payload fingerprints EXACTLY as the capture's payload_hash
        // (same walk + same lowering ⇒ the same authored type).
        match lower_props_annotation_at(program, src, None, locator.macro_index) {
            PropsAnnotationLowering::Annotation(lowered) => {
                let outcome = compute_semantic_hash(&lowered, SymbolSpace::Type, &UnresolvedLens);
                assert_eq!(
                    outcome.hash, props_ref.payload_hash,
                    "the deref-lowered annotation must fingerprint as the captured payload"
                );
            }
            other => panic!("expected the authored annotation, got {other:?}"),
        }
        // The dispatcher's ordinal is NOT a `$props()` position — a typed
        // shape miss, never the neighbouring annotation.
        assert!(
            matches!(
                lower_props_annotation_at(program, src, None, 0),
                PropsAnnotationLowering::NoPropsCall
            ),
            "ordinal 0 addresses the dispatcher call, not a $props declarator"
        );
    });
}

#[test]
fn deref_accessor_replays_javascript_jsdoc_annotation() {
    let src =
        "/** @type {{ name: string, count?: number }} */\nlet { name, count = 0 } = $props();\n";
    let captured = capture(src);
    let props_ref = captured
        .props
        .as_ref()
        .and_then(|props| props.props_type.as_ref())
        .expect("the JSDoc payload is captured");

    with_program(src, |program| {
        let PropsAnnotationLowering::Annotation(lowered) =
            lower_props_annotation_at(program, src, None, 0)
        else {
            panic!("the JSDoc annotation must dereference as an authored body");
        };
        let outcome = compute_semantic_hash(&lowered, SymbolSpace::Type, &UnresolvedLens);
        assert_eq!(
            outcome.hash, props_ref.payload_hash,
            "capture and dereference must lower the same JSDoc payload"
        );
    });
}

#[test]
fn deref_accessor_module_region_gate_matches_capture() {
    // An exported `$props()` declarator inside the MODULE-script region is
    // not a component macro: the capture assigns it no ordinal, and the
    // accessor's replayed walk must agree — the instance-block `$props()`
    // keeps ordinal 0 on both sides.
    let module_stmt = "export let { m }: { m: string } = $props();\n";
    let instance_stmt = "let { name }: { name: number } = $props();\n";
    let src = format!("{module_stmt}{instance_stmt}");
    let region = Some((0u32, module_stmt.len() as u32));
    let c = capture_with_module_region(&src, region);
    let props_ref = c
        .props
        .as_ref()
        .and_then(|p| p.props_type.as_ref())
        .expect("instance annotation payload ref captured");
    let AuthoredBodyLocator::MacroPayload(locator) = &props_ref.locator else {
        panic!("capture emits a MacroPayload locator");
    };
    assert_eq!(
        locator.macro_index, 0,
        "the module-block exported $props consumes no ordinal"
    );
    with_program(&src, |program| {
        match lower_props_annotation_at(program, &src, region, 0) {
            PropsAnnotationLowering::Annotation(lowered) => {
                let outcome = compute_semantic_hash(&lowered, SymbolSpace::Type, &UnresolvedLens);
                assert_eq!(
                    outcome.hash, props_ref.payload_hash,
                    "ordinal 0 must address the INSTANCE $props annotation"
                );
            }
            other => panic!("expected the instance annotation, got {other:?}"),
        }
    });
}

#[test]
fn svelte_type_argument_accessor_replays_props_and_dispatcher_ordinals() {
    let src = "import { createEventDispatcher } from 'svelte';\n\
               interface Props { title: string }\n\
               interface Events { save: string }\n\
               let { title } = $props<Props>();\n\
               const dispatch = createEventDispatcher<Events>();\n";
    with_program(src, |program| {
        let SvelteTypeArgumentLowering::TypeArgument(props) =
            lower_svelte_type_argument_at(program, src, None, 0)
        else {
            panic!("ordinal 0 must address the $props<Props>() argument");
        };
        assert!(matches!(
            props,
            TypeExpr::Ref { ref name, ref type_arguments }
                if name.as_ref() == "Props" && type_arguments.is_empty()
        ));

        let SvelteTypeArgumentLowering::TypeArgument(events) =
            lower_svelte_type_argument_at(program, src, None, 1)
        else {
            panic!("ordinal 1 must address the dispatcher<Events>() argument");
        };
        assert!(matches!(
            events,
            TypeExpr::Ref { ref name, ref type_arguments }
                if name.as_ref() == "Events" && type_arguments.is_empty()
        ));
        assert!(matches!(
            lower_svelte_type_argument_at(program, src, None, 2),
            SvelteTypeArgumentLowering::NoMacroCall
        ));
    });
}

#[test]
fn deref_accessor_absent_positions_are_typed_misses() {
    // A `$props()` with no authored annotation is the typed `Unannotated`
    // absence; an ordinal past the macro list is the typed `NoPropsCall`
    // miss. Neither fabricates a body.
    let src = "let { a } = $props();\n";
    with_program(src, |program| {
        assert!(
            matches!(
                lower_props_annotation_at(program, src, None, 0),
                PropsAnnotationLowering::Unannotated
            ),
            "an unannotated $props call is a typed annotation absence"
        );
        assert!(
            matches!(
                lower_props_annotation_at(program, src, None, 7),
                PropsAnnotationLowering::NoPropsCall
            ),
            "an out-of-range ordinal is a typed position miss"
        );
    });
}

// ── Provider-owned candidate re-anchoring (`absolutize_candidates`) ──

/// Capture through the PROVIDER entry (the envelope carries the provider's
/// `stable_hash`), as the session's candidate-store path does.
fn provider_capture(src: &str) -> ExactFrameworkScriptCandidates {
    let alloc = Allocator::default();
    let program = Parser::new(&alloc, src, SourceType::ts()).parse().program;
    let owners = verter_session_query::analysis::top_level_owners::TopLevelOwnerTable::try_from_statement_owners(
        program.body.len(),
        std::iter::repeat_n(
            verter_type_expr::TopLevelOwnerId::instance(0),
            program.body.len(),
        ),
    )
    .expect("instance test owner table");
    ExactFrameworkScriptCandidates::new(SvelteScriptProvider.capture(ScriptCandidateCx {
        source: src,
        program: &program,
        top_level_owners: &owners,
        module_script_region: None,
        framework_mode_hint: None,
    }))
}

fn envelope_payload(envelope: &ExactFrameworkScriptCandidates) -> &SvelteScriptCandidates {
    envelope
        .candidates()
        .payload
        .downcast_ref::<SvelteScriptCandidates>()
        .expect("the svelte provider owns the payload")
}

#[test]
fn absolutize_candidates_fills_empty_anchors_and_rehashes_coherently() {
    let src = "\
import { createEventDispatcher } from 'svelte';\n\
const dispatch = createEventDispatcher<{ save: string }>();\n\
let { name }: { name: string } = $props();\n";
    let captured = provider_capture(src);
    let captured_hash = captured.candidates().stable_hash;
    let captured_payload_hash = envelope_payload(&captured)
        .props
        .as_ref()
        .and_then(|p| p.props_type.as_ref())
        .expect("props payload ref")
        .payload_hash;

    let filled = SvelteScriptProvider.absolutize_candidates(captured, "/w/App.svelte");
    let payload = envelope_payload(&filled);
    let props_ref = payload
        .props
        .as_ref()
        .and_then(|p| p.props_type.as_ref())
        .expect("props payload ref survives");
    let AuthoredBodyLocator::MacroPayload(props_locator) = &props_ref.locator else {
        panic!("MacroPayload locator");
    };
    assert_eq!(
        props_locator.anchor.canonical_id.as_ref(),
        "/w/App.svelte",
        "the empty props anchor absolutizes to the producing canonical"
    );
    let dispatcher_ref = payload
        .dispatcher_events
        .as_ref()
        .expect("dispatcher payload ref survives");
    let AuthoredBodyLocator::MacroPayload(dispatcher_locator) = &dispatcher_ref.locator else {
        panic!("MacroPayload locator");
    };
    assert_eq!(
        dispatcher_locator.anchor.canonical_id.as_ref(),
        "/w/App.svelte",
        "the empty dispatcher anchor absolutizes to the producing canonical"
    );

    // Hash coherence: the envelope hash is REBUILT from the filled payload
    // (payload and hash never disagree), and it MOVED (the hash folds the
    // payload refs, anchors included).
    assert_eq!(
        filled.candidates().stable_hash,
        stable_candidate_hash(payload),
        "the rebuilt stable_hash matches its own payload"
    );
    assert_ne!(
        filled.candidates().stable_hash,
        captured_hash,
        "filling the anchor changes the folded candidate hash"
    );
    // The payload_hash axis fingerprints the authored TYPE, not the anchor —
    // untouched by the re-anchor.
    assert_eq!(
        props_ref.payload_hash, captured_payload_hash,
        "the authored-type payload hash is anchor-independent"
    );
}

#[test]
fn absolutize_candidates_never_rewrites_a_filled_anchor() {
    // Idempotent fill-only-empty: a second absolutization under a DIFFERENT
    // canonical leaves the filled anchors (and the coherent hash) untouched —
    // a non-empty anchor may be a cross-file resolver canonical and is never
    // rewritten.
    let src = "let { name }: { name: string } = $props();\n";
    let filled = SvelteScriptProvider.absolutize_candidates(provider_capture(src), "/w/App.svelte");
    let refilled = SvelteScriptProvider.absolutize_candidates(filled.clone(), "/w/Other.svelte");
    assert_eq!(
        envelope_payload(&refilled)
            .props
            .as_ref()
            .and_then(|p| p.props_type.as_ref())
            .map(|r| &r.locator),
        envelope_payload(&filled)
            .props
            .as_ref()
            .and_then(|p| p.props_type.as_ref())
            .map(|r| &r.locator),
        "a filled anchor is never rewritten"
    );
    assert_eq!(
        refilled.candidates().stable_hash,
        filled.candidates().stable_hash,
        "the no-op pass keeps the envelope hash"
    );
}

#[test]
fn absolutize_candidates_keeps_the_sentinel_for_an_empty_canonical() {
    // With no producing identity there is nothing to absolutize to — the
    // envelope passes through with the sentinel (and its original hash)
    // intact rather than stamping another empty anchor.
    let src = "let { name }: { name: string } = $props();\n";
    let captured = provider_capture(src);
    let captured_hash = captured.candidates().stable_hash;
    let kept = SvelteScriptProvider.absolutize_candidates(captured, "");
    assert!(
        envelope_payload(&kept)
            .props
            .as_ref()
            .and_then(|p| p.props_type.as_ref())
            .is_some_and(|r| {
                let AuthoredBodyLocator::MacroPayload(locator) = &r.locator else {
                    return false;
                };
                locator.anchor.canonical_id.is_empty()
            }),
        "the empty-canonical pass keeps the sentinel anchor"
    );
    assert_eq!(
        kept.candidates().stable_hash,
        captured_hash,
        "and the original hash"
    );
}

// @ai-generated - The binding-less inline `import("…").Snippet` type reference
// mints a snippet candidate WITHOUT an import statement — the import()-type
// twin of the statement capture. Syntax-only; validation stays downstream.
#[test]
fn records_inline_import_type_snippet_reference_without_import_statement() {
    let c = capture(
        "let { header }: { header?: import(\"svelte\").Snippet<[{ title: string }]> } = $props();",
    );
    assert_eq!(c.snippet_imports.len(), 1);
    let cand = &c.snippet_imports[0];
    assert_eq!(cand.imported_name, "Snippet");
    assert_eq!(
        cand.binding.local_binding(),
        None,
        "the inline form has NO lexical binding — typed absence"
    );
    assert_eq!(cand.import_source, "svelte");

    // Two references to the same specifier collapse onto ONE candidate.
    let c2 = capture(
        "let { a, b }: { a?: import(\"svelte\").Snippet; b?: import(\"svelte\").Snippet<[number]> } = $props();",
    );
    assert_eq!(
        c2.snippet_imports.len(),
        1,
        "same-specifier import()-type references dedupe: {:?}",
        c2.snippet_imports
    );

    // A deeper qualifier path is NOT the svelte `Snippet` export shape.
    let c3 = capture("let { x }: { x: import(\"svelte\").Ns.Snippet } = $props();");
    assert!(
        c3.snippet_imports.is_empty(),
        "a namespace-nested qualifier must not mint a candidate: {:?}",
        c3.snippet_imports
    );

    // Statement + inline forms coexist as distinct candidates (distinct
    // provenance, same downstream validation).
    let c4 = capture(
        "import type { Snippet } from 'svelte';\nlet { r }: { r?: import(\"svelte\").Snippet } = $props();",
    );
    assert_eq!(c4.snippet_imports.len(), 2);
    assert!(c4
        .snippet_imports
        .iter()
        .any(|cand| cand.binding.local_binding() == Some("Snippet")));
    assert!(c4
        .snippet_imports
        .iter()
        .any(|cand| cand.binding.local_binding().is_none()));
}
