//! `const { label, step = 1 } = defineProps()`: the names stand for props.

use super::*;
use verter_macro_dto::{PropsDefaultsAssociation, RuntimeConstructor};

fn compiled(script: &str, semantics: &VueMacroSemanticInput, is_production: bool) -> String {
    let rest = "<template><i>x</i></template>";
    compiled_with(script, rest, semantics, is_production, false)
}

fn compiled_with(
    script: &str,
    rest: &str,
    semantics: &VueMacroSemanticInput,
    is_production: bool,
    inline: bool,
) -> String {
    let alloc = Allocator::new();
    let result = compile(
        &format!("<script setup lang=\"ts\">\n{script}\n</script>\n{rest}"),
        &CodegenOptions {
            filename: Some("App.vue".to_string()),
            is_production,
            inline: Some(inline),
            ..Default::default()
        },
        &VerterCompileOptions {
            force_js: true,
            ..Default::default()
        },
        semantics,
        &alloc,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let code = result.script.expect("script").code;
    let parsed =
        verter_parser::oxc_parse::Parser::new(&alloc, &code, oxc_span::SourceType::mjs()).parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "{:?}\n{code}",
        parsed.diagnostics
    );
    code
}

fn runtime(script: &str) -> String {
    compiled(script, &VueMacroSemanticInput::Unavailable, false)
}

/// Reading the name once would freeze the value the parent passed first.
#[test]
fn every_read_goes_through_the_props_object() {
    let code = runtime(
        "const before = 1, { label, 'a-b': dashed, step: by } = defineProps(['label', 'a-b', 'step']);
const read = () => label.length + dashed + by;
const object = { label, by, other: label };
const text = `${label}`;
function own(label) { return label }
type Label = typeof label;",
    );
    for expected in [
        "const before = 1, ",
        "dashed = _toRef(__props, \"a-b\")",
        "by = _toRef(__props, \"step\")",
        "__props.label.length + __props[\"a-b\"] + __props.step",
        "{ label: __props.label, by: __props.step, other: __props.label }",
        "`${__props.label}`",
        "function own(label) { return label }",
    ] {
        assert!(code.contains(expected), "{expected}\n{code}");
    }
    assert!(
        !code.contains("defineProps") && !code.contains("= __props"),
        "{code}"
    );
}

/// A name of the author's between the read and `setup()` must not catch the
/// read, and keeps its own meaning.
#[test]
fn a_read_below_a_name_of_the_generated_code_reaches_the_props() {
    let code = runtime(
        "const { label, 'a-b': dashed } = defineProps(['label', 'a-b']);
const __props_1 = 1;
const free = () => label;
const read = (__props) => label + dashed + __props.x + __props_1;
function own() { const __props = {}; return { label } }",
    );
    for expected in [
        "__props_2 = __props",
        "() => __props.label;",
        "(__props) => __props_2.label + __props_2[\"a-b\"] + __props.x + __props_1",
        "{ label: __props_2.label }",
    ] {
        assert!(code.contains(expected), "{expected}\n{code}");
    }
}

/// `get` and `set` stay in `setup()`, where the props are; what describes the
/// prop leaves it.
#[test]
fn a_model_accessor_reads_the_props() {
    for (options, expected) in [
        (
            "{ get, set: (value) => value * step, default: 1 }",
            "{ get: __props.get, set: (value) => value * __props.step }",
        ),
        (
            "{ ...shared, set(value) { return value * step } }",
            "{ ...shared, set(value) { return value * __props.step } })",
        ),
    ] {
        let code = runtime(&format!(
            "import {{ shared }} from './shared';\nconst {{ get, step }} = defineProps(['get', 'step']);\nconst model = defineModel({options});"
        ));
        assert!(
            code.contains(&format!("_useModel(__props, \"modelValue\", {expected}")),
            "{expected}\n{code}"
        );
    }
}

/// The kind of the declaration says nothing about where the values are.
#[test]
fn every_kind_of_declaration_reads_the_props() {
    for kind in ["const", "let", "var"] {
        let source = format!(
            "<script setup>\n{kind} {{ label, step: by }} = defineProps(['label', 'step']);\nconst read = () => label;\n</script>\n<template><i>{{{{ label }}}} {{{{ by }}}}</i></template>"
        );
        let result = compile_sfc(&source);
        assert!(result.errors.is_empty(), "{kind}: {:?}", result.errors);
        let script = result.script.expect("a script").code;
        let template = result.template.expect("a template").code;
        assert!(script.contains("() => __props.label"), "{kind}\n{script}");
        assert!(
            template.contains("$props.label") && template.contains("$setup.by"),
            "{kind}\n{template}"
        );
        assert!(
            script.contains("__returned__ = { by, read }"),
            "{kind}\n{script}"
        );
    }
}

#[test]
fn a_rest_name_is_a_proxy_over_the_other_props() {
    let code = runtime("const { label, step: by, ...rest } = defineProps(['label', 'step', 'more']);\nconst more = () => rest.more + label;");
    assert!(
        code.contains("rest = _createPropsRestProxy(__props, [\"label\", \"step\"])"),
        "{code}"
    );
    assert!(code.contains("rest.more + __props.label"), "{code}");
}

/// A pattern default applies when the parent passes nothing, so it is the
/// prop's default. The runtime calls a function default unless told not to.
#[test]
fn pattern_defaults_become_prop_defaults() {
    let script = "const { step = 1 as number, list = [1], make = () => 2 } = defineProps";
    let declared = runtime(&format!(
        "{script}({{ step: Number, list: Array, make: Function }});"
    ));
    let normalized: String = declared.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(normalized.contains("_mergeDefaults({ step: Number, list: Array, make: Function }, { step: 1, list: () => ([1]), make: () => 2, __skip_make: true })"), "{declared}");

    let typed = VueMacroSemanticInput::Runtime(crate::test_helpers::runtime_bundle([
        crate::test_helpers::runtime_props_entry(
            0,
            0,
            PropsDefaultsAssociation::None,
            [
                crate::test_helpers::runtime_prop("step", true, [RuntimeConstructor::Number]),
                crate::test_helpers::runtime_prop("list", true, [RuntimeConstructor::Array]),
                crate::test_helpers::runtime_prop("make", true, [RuntimeConstructor::Function]),
                crate::test_helpers::runtime_prop("done", true, [RuntimeConstructor::Function]),
            ],
        ),
    ]));
    let script = format!(
        "{script}<{{ step?: number; list?: number[]; make?: () => number; done?: () => void }}>();"
    );
    for (is_production, rows) in [
        (
            false,
            [
                "step: { type: Number, required: false, default: 1 }",
                "list: { type: Array, required: false, default: () => ([1]) }",
                "make: { type: Function, required: false, default: () => 2 }",
                "done: { type: Function, required: false }",
            ],
        ),
        (
            true,
            [
                "step: { default: 1 }",
                "list: { default: () => ([1]) }",
                "make: { type: Function, default: () => 2 }",
                "done: { type: Function }",
            ],
        ),
    ] {
        let code = compiled(&script, &typed, is_production);
        for row in rows {
            assert!(code.contains(row), "{row}\n{code}");
        }
    }
}

/// Text built from an expression is a new value for each component, as a list
/// is.
#[test]
fn a_template_default_is_read_for_each_component() {
    let script = "import { next } from './next';
const { id = `id-${next()}`, plain = `x` } = defineProps";
    let declared = runtime(&format!("{script}(['id', 'plain']);"));
    let typed = VueMacroSemanticInput::Runtime(crate::test_helpers::runtime_bundle([
        crate::test_helpers::runtime_props_entry(
            0,
            0,
            PropsDefaultsAssociation::None,
            ["id", "plain"].map(|name| {
                crate::test_helpers::runtime_prop(name, true, [RuntimeConstructor::String])
            }),
        ),
    ]));
    let typed = compiled(
        &format!("{script}<{{ id?: string; plain?: string }}>();"),
        &typed,
        false,
    );
    for (code, id, plain) in [
        (declared, "id: () => (`id-${next()}`)", "plain: `x`"),
        (typed, "default: () => (`id-${next()}`)", "default: `x`"),
    ] {
        assert!(code.contains(id) && code.contains(plain), "{code}");
    }
}

/// The declaration goes, not the end of the statement before it.
#[test]
fn a_removed_declaration_keeps_its_neighbours_apart() {
    for (script, expected) in [
        (
            "const n = 1\nconst { count } = defineProps(['count']);\n[count].forEach(String)",
            "const n = 1\n\n;[__props.count].forEach(String)",
        ),
        (
            "const n = 1\nconst { count } = defineProps(['count']);\n(() => count)()",
            "const n = 1\n\n;(() => __props.count)()",
        ),
        (
            "const n = 1\nconst { count } = defineProps(['count']);\nString(count)",
            "const n = 1\n\nString(__props.count)",
        ),
    ] {
        let code = runtime(script);
        assert!(code.contains(expected), "{expected}\n{code}");
    }
}

/// What Vue refuses has no output that keeps the author's meaning.
#[test]
fn unsupported_uses_are_errors_at_their_position() {
    for (script, at, message) in [
        (
            "const { [key]: a } = defineProps(['a']);",
            "key",
            "cannot use computed key",
        ),
        (
            "const { a: { b } } = defineProps(['a']);",
            "{ b }",
            "does not support nested patterns",
        ),
        (
            "const { a } = defineProps(['a']);\na = 2;",
            "a = 2",
            "Cannot assign to destructured props",
        ),
        (
            "import { watch } from 'vue';\nconst { a } = defineProps(['a']);\nwatch(a, () => {});",
            "a, () =>",
            "should not be passed directly to watch()",
        ),
        (
            "const { a } = defineProps(['a']);\ndefineOptions({ name: a });",
            "a });",
            "defineOptions",
        ),
        (
            "const { a } = defineProps(['a']);\ndefineModel({ default: a, set: (value) => value });",
            "a, set",
            "defineModel",
        ),
        (
            "import { shared } from './shared';\nconst { a } = defineProps(['a']);\ndefineModel({ ...shared, default: a });",
            "a });",
            "defineModel",
        ),
        (
            "import { watch as observe } from 'vue';\nconst { a } = defineProps(['a']);\nconst run = () => observe(a, () => {});",
            "a, () =>",
            "should not be passed directly to watch()",
        ),
    ] {
        let source = format!("<script setup>\n{script}\n</script>\n<template><i>x</i></template>");
        let result = compile_sfc(&source);
        let [error] = result.errors.as_slice() else {
            panic!("{script}: {:?}", result.errors);
        };
        assert_eq!(
            error.severity,
            crate::compile::CompileDiagnosticSeverity::Error,
            "{script}"
        );
        assert!(
            error.message.contains(message),
            "{script}: {}",
            error.message
        );
        let span = error.span.expect("a position");
        assert!(
            source[span.start as usize..].starts_with(at),
            "{script}: {span:?}"
        );
    }

    // A getter keeps the read inside a function, and a same-named import from
    // elsewhere or a nearer declaration is not Vue's.
    for script in [
        "import { watch } from 'vue';\nconst { a } = defineProps(['a']);\nwatch(() => a, () => {});",
        "import { watch } from './watch';\nconst { a } = defineProps(['a']);\nwatch(a);",
        "import { watch } from 'vue';\nconst { a } = defineProps(['a']);\nfunction invoke(watch) { watch(a) }",
    ] {
        runtime(script);
    }
}

#[test]
fn a_destructure_of_with_defaults_stays_an_ordinary_one() {
    let typed = VueMacroSemanticInput::Runtime(crate::test_helpers::runtime_bundle([
        crate::test_helpers::runtime_props_entry(
            0,
            1,
            PropsDefaultsAssociation::WithDefaults {
                payload_macro_index: 0,
                defaults_macro_index: 1,
            },
            [crate::test_helpers::runtime_prop(
                "a",
                true,
                [RuntimeConstructor::String],
            )],
        ),
    ]));
    let code = compiled("const { a } = withDefaults(defineProps<{ a?: string }>(), { a: 'x' });\nconst read = () => a;", &typed, false);
    assert!(
        code.contains("const { a } = __props") && code.contains("() => a;"),
        "{code}"
    );

    // The template and the styles read the variables the script keeps.
    let script =
        "const { a: b, ...rest } = withDefaults(defineProps<{ a?: string }>(), { a: 'x' });";
    let rest = "<template><i :id=\"rest.c\">{{ b }}{{ a }}</i></template>\n<style>i { color: v-bind(b) }</style>";
    let inline = compiled_with(script, rest, &typed, false, true);
    for expected in [
        "const { a: b, ...rest } = __props",
        "_toDisplayString( b ) + _toDisplayString( __props.a )",
        "id: rest.c",
    ] {
        assert!(inline.contains(expected), "{expected}\n{inline}");
    }
    assert!(!inline.contains("__props.b"), "{inline}");
    let separate = compiled_with(script, rest, &typed, false, false);
    for expected in ["__returned__ = { b, rest }", "\": (b)\n"] {
        assert!(separate.contains(expected), "{expected}\n{separate}");
    }
}

/// The functions of Vue that the script calls keep working below names of the
/// author's that are spelled like them.
#[test]
fn a_name_of_the_author_does_not_catch_a_call_of_vue() {
    for (script, call, import) in [
        (
            "const { title: _toRef } = defineProps(['title']);",
            "_toRef = _toRef_1(__props, \"title\")",
            "toRef as _toRef_1",
        ),
        (
            "const _toRef_1 = 1, { title: _toRef } = defineProps(['title']);",
            "_toRef = _toRef_2(__props, \"title\")",
            "toRef as _toRef_2",
        ),
        (
            "const { title, ..._createPropsRestProxy } = defineProps(['title', 'hint']);",
            "_createPropsRestProxy = _createPropsRestProxy_1(__props, [\"title\"])",
            "createPropsRestProxy as _createPropsRestProxy_1",
        ),
        (
            "const _useModel = defineModel();",
            "const _useModel = _useModel_1(",
            "useModel as _useModel_1",
        ),
        (
            "const _useSlots = defineSlots();",
            "const _useSlots = _useSlots_1()",
            "useSlots as _useSlots_1",
        ),
        (
            "const _withAsyncContext = await read();",
            "= _withAsyncContext_1(() => ",
            "withAsyncContext as _withAsyncContext_1",
        ),
        (
            "import { merge as _mergeModels } from './own'; const props = defineProps(['title']); const model = defineModel(); _mergeModels(props, model);",
            "/*@__PURE__*/_mergeModels_1(",
            "mergeModels as _mergeModels_1",
        ),
    ] {
        let code = runtime(script);
        for expected in [call.to_string(), format!("import {{ {import} }} from \"vue\"")] {
            assert!(code.contains(&expected), "{expected}\n{code}");
        }
    }
}

/// The wrapper of the component and the variables of its styles call Vue too.
#[test]
fn a_name_of_the_author_does_not_catch_the_wrapper_or_the_style_variables() {
    let alloc = Allocator::new();
    let source = "<script setup lang=\"ts\">
import { _defineComponent, _useCssVars } from './own'
const _unref = _defineComponent(_useCssVars)
</script>
<template><i>x</i></template>
<style>i { color: v-bind(_unref) }</style>";
    let options = CodegenOptions {
        filename: Some("App.vue".to_string()),
        runtime_module_name: Some("own-vue".to_string()),
        ..Default::default()
    };
    let result = compile(
        source,
        &options,
        &VerterCompileOptions::default(),
        &VueMacroSemanticInput::Unavailable,
        &alloc,
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let code = result.script.expect("script").code;
    for expected in [
        "/*@__PURE__*/_defineComponent_1({",
        "_useCssVars_1(",
        "(_unref_1(_unref))",
        "const _unref = _defineComponent(_useCssVars)",
        "defineComponent as _defineComponent_1",
        "from \"own-vue\"",
    ] {
        assert!(code.contains(expected), "{expected}\n{code}");
    }
}
