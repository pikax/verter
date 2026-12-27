//! Macro-projection tests (D3 cohort).

use super::*;

use oxc_ast::ast::{BindingIdentifier, IdentifierReference};
use oxc_ast_visit::{walk, Visit};
use oxc_span::GetSpan;

use crate::code_transform::SourceMapOptions;

struct IdentifierBindingFacts<'name> {
    name: &'name str,
    bindings: usize,
    references: usize,
    carrier: String,
}

impl<'a> Visit<'a> for IdentifierBindingFacts<'_> {
    fn visit_binding_identifier(&mut self, identifier: &BindingIdentifier<'a>) {
        if identifier.name == self.name {
            self.bindings += 1;
        }
        walk::walk_binding_identifier(self, identifier);
    }

    fn visit_identifier_reference(&mut self, identifier: &IdentifierReference<'a>) {
        if identifier.name == self.name {
            self.references += 1;
        }
        walk::walk_identifier_reference(self, identifier);
    }
}

fn generated_identifier_facts<'name>(
    source: &str,
    name: &'name str,
) -> IdentifierBindingFacts<'name> {
    let (code, _, type_constructs) = gen_tsx_script_full(source);
    let full = format!("{code}\n{type_constructs}");
    let allocator = oxc_allocator::Allocator::new();
    let parsed =
        verter_parser::oxc_parse::Parser::new(&allocator, &full, oxc_span::SourceType::tsx())
            .parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "generated IDE carrier must remain valid TSX: {:?}\n---\n{full}",
        parsed
            .diagnostics
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    );

    let mut facts = IdentifierBindingFacts {
        name,
        bindings: 0,
        references: 0,
        carrier: full.clone(),
    };
    facts.visit_program(&parsed.program);
    facts
}

#[test]
fn destructured_define_props_keeps_script_binding_live() {
    let facts = generated_identifier_facts(
        r#"<script setup lang="ts">
import type { LabelProps } from "./props"
const { label, count } = defineProps<LabelProps>()
const wrong: number = label
</script>
<template><div>{{ label }} {{ count }}</div></template>"#,
        "label",
    );
    assert_eq!(
        facts.bindings, 1,
        "the generated carrier must retain exactly one value binding for the destructured prop"
    );
    assert!(
        facts.references >= 1,
        "the later script expression must remain a reference to that binding"
    );
}

#[test]
fn destructured_define_props_preserves_alias_defaults_and_rest_bindings() {
    let source = r#"<script setup lang="ts">
interface Props { label?: string; count: number }
const { label: localLabel = "fallback", ...rest } = defineProps<Props>()
const normalized: string = localLabel
const count: number = rest.count
</script>"#;

    for name in ["localLabel", "rest"] {
        let facts = generated_identifier_facts(source, name);
        assert_eq!(
            facts.bindings, 1,
            "the generated carrier must retain one value binding for {name}:\n{}",
            facts.carrier
        );
        assert!(
            facts.references >= 1,
            "the later script expression must reference the retained {name} binding:\n{}",
            facts.carrier
        );
    }
}

#[test]
fn destructured_with_defaults_keeps_script_binding_and_props_carrier_live() {
    let source = r#"<script setup lang="ts">
interface Props { label?: string }
const { label } = withDefaults(defineProps<Props>(), { label: "fallback" })
const wrong: number = label
</script>"#;

    for name in ["label", "___VERTER___props"] {
        let facts = generated_identifier_facts(source, name);
        assert_eq!(
            facts.bindings, 1,
            "the generated carrier must retain one value binding for {name}:\n{}",
            facts.carrier
        );
        assert!(
            facts.references >= 1,
            "the generated carrier must use the retained {name} binding:\n{}",
            facts.carrier
        );
    }
}

#[test]
fn destructured_define_model_keeps_tuple_bindings_and_model_carrier_live() {
    let source = r#"<script setup lang="ts">
const [model, modifiers] = defineModel<string>()
const value: string = model.value
const trim = modifiers.trim
</script>"#;

    for name in ["model", "modifiers", "___VERTER___models_modelValue"] {
        let facts = generated_identifier_facts(source, name);
        assert!(
            facts.bindings >= 1,
            "the generated carrier must retain a value binding for {name}:\n{}",
            facts.carrier
        );
        assert!(
            facts.references >= 1,
            "the generated carrier must use the retained {name} binding:\n{}",
            facts.carrier
        );
    }
}

/// A macro inside parentheses or a type assertion is bound as a plain one is,
/// and the wrapper stays around the call.
#[test]
fn a_wrapped_macro_is_bound_like_a_plain_one() {
    let result = |call: &str| {
        let source = format!("<script setup lang=\"ts\">\n{call}\nconst last = 1\n</script>");
        generated_identifier_facts(&source, "___VERTER___props")
    };
    for (call, bound) in [
        (
            "const { title } = defineProps(['title']) as { title: string }",
            "const ___VERTER___props = defineProps(['title']) as { title: string }, { title } = ___VERTER___props",
        ),
        (
            "const { title } = (withDefaults((defineProps<Props>()), {}))!",
            "const ___VERTER___props = (withDefaults((defineProps<___VERTER___defineProps_Type>()), {}))!, { title } = ___VERTER___props",
        ),
        (
            ";(defineProps(['title']) as object)",
            ";const ___VERTER___props=(defineProps(['title']) as object)",
        ),
        (
            ";(withDefaults(defineProps<Props>(), {}))",
            ";const ___VERTER___props=(withDefaults(defineProps<___VERTER___defineProps_Type>(), {}))",
        ),
    ] {
        let facts = result(call);
        assert!(facts.carrier.contains(bound), "{call}:\n{}", facts.carrier);
        assert_eq!(facts.bindings, 1, "{call}:\n{}", facts.carrier);
        assert!(facts.references > 0, "{call}:\n{}", facts.carrier);
    }
}

// ── Bare useAttrs() cast tests ─────────────────────────────

#[test]
fn bare_use_attrs_with_template_gets_cast() {
    let (code, _, _tc) = gen_tsx_script_full(
        r#"<script setup lang="ts">
const attrs = useAttrs()
</script>
<template><div>hello</div></template>"#,
    );
    // Positive: bare useAttrs() should get cast to ___VERTER___Attrs
    assert!(
        code.contains("useAttrs() as unknown as ___VERTER___Attrs"),
        "bare useAttrs() should be cast to ___VERTER___Attrs: {}",
        code
    );
}

#[test]
fn bare_use_attrs_with_inherit_attrs_false_still_cast() {
    let (code, _, _tc) = gen_tsx_script_full(
        r#"<script setup lang="ts">
defineOptions({ inheritAttrs: false })
const attrs = useAttrs()
</script>
<template><div>hello</div></template>"#,
    );
    // Positive: cast is still present (Attrs = attributes only, no RootElementProps)
    assert!(
        code.contains("useAttrs() as unknown as ___VERTER___Attrs"),
        "bare useAttrs() should still be cast when inheritAttrs: false: {}",
        code
    );
}

#[test]
fn typed_use_attrs_no_cast() {
    let (code, _, _tc) = gen_tsx_script_full(
        r#"<script setup lang="ts">
const attrs = useAttrs<{ class?: string }>()
</script>
<template><div>hello</div></template>"#,
    );
    // Negative: typed useAttrs<T>() should NOT get an additional cast
    assert!(
        !code.contains("as unknown as ___VERTER___Attrs"),
        "useAttrs<T>() should NOT get a cast: {}",
        code
    );
}

#[test]
fn bare_use_attrs_no_template_no_cast() {
    let (code, _, _tc) = gen_tsx_script_full(
        r#"<script setup lang="ts">
const attrs = useAttrs()
</script>"#,
    );
    // Negative: no template means no ___VERTER___Attrs, so no cast
    assert!(
        !code.contains("as unknown as ___VERTER___Attrs"),
        "bare useAttrs() without template should NOT get cast: {}",
        code
    );
}

#[test]
fn bare_use_attrs_with_generics_uses_local_alias() {
    let (code, _, _tc) = gen_tsx_script_full(
        r#"<script setup lang="ts" generic="T">
const attrs = useAttrs()
defineProps<{ items: T[] }>()
</script>
<template><div>hello</div></template>"#,
    );
    // Positive: the local alias captures the outer generic scope.
    assert!(
        code.contains("useAttrs() as unknown as ___VERTER___Attrs"),
        "bare useAttrs() should use the local attrs alias: {}",
        code
    );
    assert!(
        !code.contains("useAttrs() as unknown as ___VERTER___Attrs<T>"),
        "bare useAttrs() must not apply a type argument to the local alias: {}",
        code
    );
}

// ── Macro Boxing Tests ───────────────────────────────────────

#[test]
fn define_props_no_args() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
defineProps()
</script>"#,
    );
    assert!(
        code.contains("const ___VERTER___props=defineProps()"),
        "should prepend variable assignment: {}",
        code
    );
}

#[test]
fn define_props_with_type_params() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
defineProps<{ msg: string }>()
</script>"#,
    );
    assert!(
        code.contains("___VERTER___defineProps_Type=___VERTER___Prettify<{ msg: string }>"),
        "should emit type alias with Prettify: {}",
        code
    );
    assert!(
        code.contains("defineProps<___VERTER___defineProps_Type>()"),
        "should replace type arg with alias: {}",
        code
    );
    assert!(
        code.contains("const ___VERTER___props=defineProps"),
        "should prepend variable assignment: {}",
        code
    );
}

#[test]
fn define_props_with_type_params_assigned() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
const props = defineProps<{ msg: string }>()
</script>"#,
    );
    assert!(
        code.contains("___VERTER___defineProps_Type=___VERTER___Prettify<{ msg: string }>"),
        "should emit type alias with Prettify: {}",
        code
    );
    assert!(
        code.contains("const props = defineProps<___VERTER___defineProps_Type>()"),
        "should keep user variable name: {}",
        code
    );
}

#[test]
fn define_props_simple_type_ref_no_prettify() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
interface Props { msg: string }
defineProps<Props>()
</script>"#,
    );
    assert!(
        code.contains("___VERTER___defineProps_Type=Props;"),
        "simple type ref should NOT have Prettify wrapper: {}",
        code
    );
}

#[test]
fn define_props_with_runtime_args() {
    let (code, _) = gen_tsx_script(
        r#"<script setup>
defineProps({ a: String })
</script>"#,
    );
    // Runtime args stay as-is, variable assignment prepended, no boxing
    assert!(
        code.contains("const ___VERTER___props=defineProps({ a: String })"),
        "should prepend variable assignment with args as-is: {}",
        code
    );
    // No boxing
    assert!(
        !code.contains("_Box"),
        "no boxing should be present: {}",
        code
    );
}

#[test]
fn define_props_runtime_args_assigned() {
    let (code, _) = gen_tsx_script(
        r#"<script setup>
const props = defineProps({ a: String })
</script>"#,
    );
    // Runtime args stay as-is, no boxing
    assert!(
        code.contains("const props = defineProps({ a: String })"),
        "should keep user variable and args: {}",
        code
    );
    // No boxing
    assert!(
        !code.contains("_Box"),
        "no boxing should be present: {}",
        code
    );
}

#[test]
fn define_emits_no_args() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
defineEmits()
</script>"#,
    );
    assert!(
        code.contains("const ___VERTER___emits=defineEmits()"),
        "should prepend variable assignment: {}",
        code
    );
}

#[test]
fn define_emits_with_type_params() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
defineEmits<{ (e: 'change'): void }>()
</script>"#,
    );
    assert!(
        code.contains("___VERTER___defineEmits_Type=___VERTER___Prettify<{ (e: 'change'): void }>"),
        "should emit type alias: {}",
        code
    );
    assert!(
        code.contains("defineEmits<___VERTER___defineEmits_Type>()"),
        "should replace type arg: {}",
        code
    );
}

#[test]
fn define_emits_with_array_arg() {
    let (code, _) = gen_tsx_script(
        r#"<script setup>
defineEmits(['change', 'update'])
</script>"#,
    );
    // defineEmits with runtime args: variable assignment prepended, no boxing
    assert!(
        code.contains("const ___VERTER___emits=defineEmits(['change', 'update'])"),
        "should prepend variable assignment: {}",
        code
    );
    // No boxing
    assert!(
        !code.contains("_Box"),
        "no boxing should be present: {}",
        code
    );
}

#[test]
fn define_expose_no_return_no_var() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
defineExpose({ foo: 'bar' })
</script>"#,
    );
    // defineExpose is a no-return macro, so no `const xxx =` prepended
    assert!(
        !code.contains("const ___VERTER___expose=defineExpose"),
        "defineExpose should NOT have variable assignment: {}",
        code
    );
    // defineExpose stays as-is, no boxing
    assert!(
        code.contains("defineExpose({ foo: 'bar' })"),
        "defineExpose call should be preserved: {}",
        code
    );
    // No boxing
    assert!(
        !code.contains("_Box"),
        "no boxing should be present: {}",
        code
    );
}

#[test]
fn define_options_no_return() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
defineOptions({ inheritAttrs: false })
</script>"#,
    );
    assert!(
        !code.contains("const ___VERTER___options=defineOptions"),
        "defineOptions should NOT have variable assignment: {}",
        code
    );
    // defineOptions stays as-is, no boxing
    assert!(
        code.contains("defineOptions({ inheritAttrs: false })"),
        "defineOptions call should be preserved: {}",
        code
    );
    // No boxing
    assert!(
        !code.contains("_Box"),
        "no boxing should be present: {}",
        code
    );
}

#[test]
fn define_slots_no_args() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
defineSlots()
</script>"#,
    );
    assert!(
        code.contains("const ___VERTER___slots=defineSlots()"),
        "should prepend variable assignment: {}",
        code
    );
}

#[test]
fn define_slots_with_type_params() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
defineSlots<{ default: (props: {}) => any }>()
</script>"#,
    );
    assert!(
        code.contains("___VERTER___defineSlots_Type"),
        "should emit type alias: {}",
        code
    );
}

// ── TemplateBinding Return Tests ─────────────────────────────

#[test]
fn template_binding_return_with_bindings() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
import { ref } from 'vue'
const count = ref(0)
const msg = 'hello'
</script>"#,
    );
    assert!(
        code.contains("___VERTER___shallowUnwrapRef("),
        "should have shallowUnwrapRef in return: {}",
        code
    );
    assert!(
        code.contains("count: count as unknown as typeof count"),
        "should have count binding in return: {}",
        code
    );
    assert!(
        code.contains("msg: msg as unknown as typeof msg"),
        "should have msg binding in return: {}",
        code
    );
}

// ── withDefaults Tests ───────────────────────────────────────

#[test]
fn with_defaults_type_params() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
const props = withDefaults(defineProps<{ msg: string }>(), { msg: 'hello' })
</script>"#,
    );
    assert!(
        code.contains("___VERTER___defineProps_Type=___VERTER___Prettify<{ msg: string }>"),
        "should emit defineProps type alias: {}",
        code
    );
    // withDefaults call stays with type alias replacement, no boxing
    assert!(
        code.contains(
            "withDefaults(defineProps<___VERTER___defineProps_Type>(), { msg: 'hello' })"
        ),
        "withDefaults call should stay with type alias replacement: {}",
        code
    );
    // No boxing
    assert!(
        !code.contains("_Box"),
        "no boxing should be present: {}",
        code
    );
}

// ── is_simple_type_reference Tests ───────────────────────────

#[test]
fn simple_type_ref_detection() {
    assert!(is_simple_type_reference("Props"));
    assert!(is_simple_type_reference("MyType"));
    assert!(is_simple_type_reference("Foo.Bar"));
    assert!(!is_simple_type_reference("{ msg: string }"));
    assert!(!is_simple_type_reference("string | number"));
    assert!(!is_simple_type_reference("Array<string>"));
    assert!(!is_simple_type_reference(""));
    assert!(!is_simple_type_reference("  "));
}

// ── Part H: ___VERTER___Comp condition guards ────────────────────

#[test]
fn comp_v_if_gets_narrowing_guard() {
    let (code, _, _tc) = gen_tsx_script_full(
        r#"<script setup lang="ts">
import { ref } from 'vue'
const isTypeA = true
const el = ref<HTMLDivElement>()
</script>
<template><div v-if="isTypeA" ref="el">A</div></template>"#,
    );
    // An element function reads nothing its conditions narrow: its guard only
    // contributes `| null` to the return type and stays constant-size.
    assert!(
        code.contains("if(!___VERTER___flowBranch) return null;"),
        "element Comp under v-if should have the constant guard, got:\n{}",
        code
    );
    assert!(
        !code.contains("if(!((isTypeA))) return null;"),
        "element Comp must not re-state the condition path, got:\n{}",
        code
    );
}

/// The `tag_open.start` of the first `<{tag}` in `source`.
fn tag_offset(source: &str, tag: &str) -> usize {
    source
        .find(&format!("<{tag}"))
        .unwrap_or_else(|| panic!("`<{tag}` is in the source"))
}

#[test]
fn comp_v_else_if_negates_prior_siblings() {
    let source = r#"<script setup lang="ts">
import { ref } from 'vue'
import Child from './Child.vue'
const isTypeA = true
const isTypeB = true
const el = ref()
</script>
<template>
  <div v-if="isTypeA">A</div>
  <Child v-else-if="isTypeB" ref="el">B</Child>
</template>"#;
    let (code, _, _tc) = gen_tsx_script_full(source);
    let chain = tag_offset(source, "div v-if");
    let child = tag_offset(source, "Child");
    // A component function's props read narrowed values: they are captured in
    // the v-else-if branch of the chain's flow, after the negated v-if.
    assert!(
        code.contains(&format!(
            "function ___VERTER___Flow{chain}() {{\n  if (isTypeA) {{\n  return {{ b: 0 }} as const;\n  }} else if (isTypeB) {{\n  const ___VERTER___s{child} = {{ t: Child, p: {{}} }};"
        )),
        "the component is captured in the v-else-if branch of its chain, got:\n{code}"
    );
    assert!(
        code.contains(&format!(
            "function ___VERTER___R{child}() {{ const f = ___VERTER___Flow{chain}(); return f !== null && f.b === 1 ? f : null; }}"
        )) && code.contains(&format!(
            "function ___VERTER___Comp{child}() {{ const r = ___VERTER___R{child}(); return r === null ? null : r.c{child}(); }}"
        )),
        "the component function reads its branch's record, got:\n{code}"
    );
}

#[test]
fn comp_unconditional_sibling_after_chain_stays_outside_it() {
    let source = r#"<script setup lang="ts">
import Foo from './Foo.vue'
import Bar from './Bar.vue'
import Baz from './Baz.vue'
const a = true
const b = true
</script>
<template>
  <Foo v-if="a" />
  <Bar v-else-if="b" />
  <Baz ref="x" />
</template>"#;
    let (code, _, _tc) = gen_tsx_script_full(source);
    let baz = tag_offset(source, "Baz");
    assert!(
        !code.contains(&format!("___VERTER___s{baz}")),
        "an unconditional sibling is not captured in the chain, got:\n{code}"
    );
    let comp = code
        .split(&format!("function ___VERTER___Comp{baz}"))
        .nth(1)
        .and_then(|rest| rest.split("\nfunction ").next())
        .unwrap_or("");
    assert!(
        !comp.contains("flowBranch"),
        "an unconditional sibling's component function has no branch guard, got:\n{code}"
    );
}

#[test]
fn comp_adjacent_top_level_chains_stay_siblings() {
    let source = r#"<script setup lang="ts">
import Foo from './Foo.vue'
import Bar from './Bar.vue'
const a = true
const b = true
</script>
<template>
  <Foo v-if="a" ref="x" />
  <Foo v-else ref="y" />
  <Bar v-if="b" ref="z" />
  <Bar v-else ref="w" />
</template>"#;
    let (code, _, _tc) = gen_tsx_script_full(source);
    let first = tag_offset(source, "Foo v-if");
    let second = tag_offset(source, "Bar v-if");
    assert!(
        code.contains(&format!("function ___VERTER___Flow{first}()"))
            && code.contains(&format!("function ___VERTER___Flow{second}()")),
        "each top-level chain gets its own flow, got:\n{code}"
    );
}

#[test]
fn comp_v_else_negates_all_prior() {
    let source = r#"<script setup lang="ts">
import { ref } from 'vue'
import Child from './Child.vue'
const isTypeA = true
const el = ref()
</script>
<template>
  <div v-if="isTypeA">A</div>
  <Child v-else ref="el">B</Child>
</template>"#;
    let (code, _, _tc) = gen_tsx_script_full(source);
    let chain = tag_offset(source, "div v-if");
    let child = tag_offset(source, "Child");
    // The v-else branch follows the v-if in one statement, so it holds under
    // the negation; an exhaustive chain needs no fallthrough `return null`.
    assert!(
        code.contains(&format!(
            "function ___VERTER___Flow{chain}() {{\n  if (isTypeA) {{\n  return {{ b: 0 }} as const;\n  }} else {{\n  const ___VERTER___s{child} = {{ t: Child, p: {{}} }};\n  return {{ b: 1, c{child}: () => ___VERTER___instantiateComponent(___VERTER___s{child}.t, ___VERTER___s{child}.p) }} as const;\n  }}\n}}"
        )),
        "the component is captured in the v-else branch, got:\n{code}"
    );
}

#[test]
fn comp_nested_v_if_combines_parent_and_own() {
    let source = r#"<script setup lang="ts">
import { ref } from 'vue'
import Child from './Child.vue'
const parent = true
const child = true
const el = ref()
</script>
<template><div v-if="parent"><Child v-if="child" ref="el">nested</Child></div></template>"#;
    let (code, _, _tc) = gen_tsx_script_full(source);
    let outer = tag_offset(source, "div");
    let inner = tag_offset(source, "Child");
    // The nested chain is an immediately invoked block inside the outer
    // branch, so the component sees both conditions; each is emitted once.
    assert!(
        code.contains(&format!(
            "function ___VERTER___Flow{outer}() {{\n  if (parent) {{\n  const ___VERTER___f{inner} = (() => {{\n  if (child) {{\n  const ___VERTER___s{inner} = {{ t: Child, p: {{}} }};"
        )),
        "the nested chain is invoked inside the outer branch, got:\n{code}"
    );
    assert!(
        code.contains(&format!(
            "function ___VERTER___R{inner}() {{ const p = ___VERTER___R{outer}(); const f = p === null ? null : p.f{inner}; return f !== null && f.b === 0 ? f : null; }}"
        )),
        "the nested branch's navigator reads its parent's, got:\n{code}"
    );
    assert!(
        !code.contains("(parent) && (child)"),
        "no component function re-states its condition path, got:\n{code}"
    );
}

#[test]
fn comp_all_elements_get_functions_not_just_root() {
    let (code, _, _tc) = gen_tsx_script_full(
        r#"<script setup lang="ts">
import { ref } from 'vue'
const el1 = ref<HTMLDivElement>()
const el2 = ref<HTMLSpanElement>()
</script>
<template><div ref="el1"><span ref="el2">inner</span></div></template>"#,
    );
    // Both div and span should get Comp functions (both have ref)
    let comp_count = code.matches("function ___VERTER___Comp").count();
    assert!(
        comp_count >= 2,
        "should emit Comp for all ref elements (div + span), found {} Comp functions, got:\n{}",
        comp_count,
        code
    );
}

#[test]
fn no_script_blocks_has_type_constructs() {
    let (code, bindings, type_constructs) =
        gen_tsx_script_full(r#"<template><div>hello</div></template>"#);

    // OXC validation: code + type_constructs must parse as valid TSX
    let full = format!("{}\n{}", code, type_constructs);
    let val_alloc = oxc_allocator::Allocator::new();
    let parsed =
        verter_parser::oxc_parse::Parser::new(&val_alloc, &full, oxc_span::SourceType::tsx())
            .parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "Full TSX must be valid: {:?}\n---\n{}",
        parsed
            .diagnostics
            .iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>(),
        full
    );

    // Positive: minimal wrapper
    assert!(
        code.contains("___VERTER___TemplateBindingFN"),
        "should emit wrapper fn"
    );
    // Positive: helper imports
    assert!(
        code.contains("from \"@verter/types\""),
        "should import from @verter/types"
    );
    // Negative: Instance type should no longer be emitted
    assert!(
        !type_constructs.contains("___VERTER___Instance"),
        "should not emit Instance"
    );
    assert!(
        !type_constructs.contains("InstanceType<typeof ___VERTER___Self>"),
        "should not emit InstanceType<typeof Self>"
    );
    // Negative: no macro imports (template-only has no macros)
    assert!(
        !code.contains("createMacroReturn"),
        "should NOT import createMacroReturn"
    );
    // Bindings should be empty
    assert!(
        bindings.is_empty(),
        "template-only SFC should have no bindings"
    );
}

#[test]
fn no_script_blocks_imports_before_function_wrapper() {
    // TS1232: imports inside a function body are invalid.
    // Template-only SFCs must emit imports BEFORE the function wrapper.
    let (code, _, _) = gen_tsx_script_full(r#"<template><div>hello</div></template>"#);

    let import_pos = code.find("import ").expect("should have import statement");
    let fn_pos = code
        .find("export function ___VERTER___TemplateBindingFN")
        .expect("should have function wrapper");

    assert!(
        import_pos < fn_pos,
        "imports (pos {}) must appear BEFORE function wrapper (pos {})\n---\n{}",
        import_pos,
        fn_pos,
        code
    );
}

#[test]
fn no_script_blocks_no_unused_attributes_type() {
    // TS6196: template-only SFCs should NOT emit ___VERTER___attributes type
    // since there are no Comp functions to reference it.
    let (_, _, type_constructs) = gen_tsx_script_full(r#"<template><div>hello</div></template>"#);

    assert!(
        !type_constructs.contains("___VERTER___attributes"),
        "template-only SFC should NOT emit ___VERTER___attributes (unused), got:\n{}",
        type_constructs
    );
}

#[test]
fn no_script_blocks_with_slot_and_style() {
    let (code, _, type_constructs) = gen_tsx_script_full(
        r#"<template><div class="wrapper"><slot /></div></template>
<style scoped>.wrapper { padding: 20px; }</style>"#,
    );

    let full = format!("{}\n{}", code, type_constructs);
    let val_alloc = oxc_allocator::Allocator::new();
    let parsed =
        verter_parser::oxc_parse::Parser::new(&val_alloc, &full, oxc_span::SourceType::tsx())
            .parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "Full TSX must be valid: {:?}\n---\n{}",
        parsed
            .diagnostics
            .iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>(),
        full
    );

    assert!(
        code.contains("___VERTER___TemplateBindingFN"),
        "should emit wrapper"
    );
    assert!(
        !type_constructs.contains("___VERTER___Instance"),
        "should not emit Instance"
    );
}

// ── #13: Async wrapper function ──────────────────────────────────

// @ai-generated — Async setup must produce async wrapper function.
#[test]
fn script_setup_async_emits_async_wrapper() {
    let (code, _) = gen_tsx_script(
        r#"<script setup>
const data = await fetch('/api')
</script>"#,
    );
    assert!(
        code.contains("async function ___VERTER___TemplateBindingFN"),
        "async setup must emit async wrapper function: {code}"
    );
}

#[test]
fn script_setup_sync_does_not_emit_async_wrapper() {
    let (code, _) = gen_tsx_script(
        r#"<script setup>
const x = 1
</script>"#,
    );
    assert!(
        !code.contains("async function"),
        "sync setup must NOT have async keyword: {code}"
    );
}

// ── #11: Angle bracket type assertions ───────────────────────────

// @ai-generated — TSTypeAssertion <T>expr must be rewritten to (expr as T).
#[test]
fn script_setup_ts_type_assertion_rewrite_simple() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
const value = <string>someExpr
</script>"#,
    );
    assert!(
        code.contains("(someExpr as string)"),
        "should rewrite <string>someExpr to (someExpr as string): {code}"
    );
    assert!(
        !code.contains("<string>someExpr"),
        "angle bracket assertion must not remain: {code}"
    );
}

#[test]
fn script_setup_ts_type_assertion_rewrite_union() {
    let (code, _) = gen_tsx_script(
        r#"<script setup lang="ts">
let a = <1 | 2>1
</script>"#,
    );
    assert!(
        code.contains("(1 as 1 | 2)"),
        "should rewrite <1|2>1 to (1 as 1|2): {code}"
    );
    assert!(
        !code.contains("<1 | 2>"),
        "angle bracket assertion must not remain: {code}"
    );
}

#[test]
fn script_setup_ts_type_assertion_nested() {
    struct AsExpressionFacts {
        type_names_postorder: Vec<String>,
        spans_postorder: Vec<(u32, u32)>,
        carrier: String,
    }

    impl<'a> Visit<'a> for AsExpressionFacts {
        fn visit_expression(&mut self, expression: &oxc_ast::ast::Expression<'a>) {
            walk::walk_expression(self, expression);
            if let oxc_ast::ast::Expression::TSAsExpression(assertion) = expression {
                let span = assertion.type_annotation.span();
                self.type_names_postorder
                    .push(self.carrier[span.start as usize..span.end as usize].to_string());
                self.spans_postorder
                    .push((assertion.span.start, assertion.span.end));
            }
        }
    }

    let source = "let b = <Outer><Inner>x";
    let alloc = Allocator::new();
    let mut transform = CodeTransform::new(source, &alloc);
    rewrite_ts_type_assertions(source, 0, &mut transform);
    let carrier = transform.build_string();
    let parse_alloc = oxc_allocator::Allocator::new();
    let parsed =
        verter_parser::oxc_parse::Parser::new(&parse_alloc, &carrier, oxc_span::SourceType::tsx())
            .parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "nested assertion rewrite must be valid TSX: {:?}\n{carrier}",
        parsed.diagnostics
    );
    let mut facts = AsExpressionFacts {
        type_names_postorder: Vec::new(),
        spans_postorder: Vec::new(),
        carrier: carrier.clone(),
    };
    facts.visit_program(&parsed.program);
    // Nested: <string><number>x → ((<number>x as string) → ((x as number) as string)
    assert_eq!(facts.type_names_postorder, ["Inner", "Outer"]);
    let [inner, outer] = facts.spans_postorder.as_slice() else {
        panic!("the carrier must contain exactly two `as` assertions: {carrier}");
    };
    assert!(
        outer.0 <= inner.0 && outer.1 >= inner.1,
        "the outer assertion must structurally contain the complete inner assertion: {carrier}"
    );
}

#[test]
fn script_setup_ts_type_assertion_preserves_type_and_value_source_identity() {
    let source =
        "type Box = { value: string }; const value = { value: 'ok' }; const boxed = <Box>value;";
    let alloc = Allocator::new();
    let mut transform = CodeTransform::new(source, &alloc);
    rewrite_ts_type_assertions(source, 0, &mut transform);
    let carrier = transform.build_string();
    let map = transform
        .generate_map(SourceMapOptions::new().with_source("Component.vue"))
        .expect("mapped transform");

    let authored_type = source.rfind("<Box>").expect("authored assertion type") + 1;
    let generated_type = carrier.rfind("Box").expect("relocated assertion type");
    let authored_value = source.rfind("value;").expect("authored asserted value");
    let generated_value = carrier.rfind("value as").expect("rewritten asserted value");

    for (label, generated, authored) in [
        ("type reference", generated_type, authored_type),
        ("value reference", generated_value, authored_value),
    ] {
        let token = map
            .get_tokens()
            .filter(|token| token.get_dst_line() == 0 && token.get_dst_col() <= generated as u32)
            .max_by_key(|token| token.get_dst_col())
            .unwrap_or_else(|| panic!("a source-map token must cover the {label}: {carrier}"));
        assert!(
            token.get_source_id().is_some(),
            "the rewritten {label} must remain source-owned: {carrier}"
        );
        assert_eq!(
            token.get_src_col() + generated as u32 - token.get_dst_col(),
            authored as u32,
            "the rewritten {label} must map byte-accurately to its authored span: {carrier}"
        );
    }
}

// ── Bug 4: defineProps type parameter output structure ──

#[test]
fn define_props_type_param_output_structure() {
    let (code, _, _) = gen_tsx_script_full(
        r#"<script setup lang="ts">const props = defineProps<{ foo: string, bar: number }>()</script><template><div/></template>"#,
    );

    // Positive: type alias should be created
    assert!(
        code.contains("___VERTER___defineProps_Type"),
        "should create type alias: {code}"
    );
    // Positive: type alias should contain the original type content
    assert!(
        code.contains("{ foo: string, bar: number }"),
        "type alias should contain original type: {code}"
    );
    // Positive: defineProps call should reference the type alias
    assert!(
        code.contains("defineProps<___VERTER___defineProps_Type>()"),
        "defineProps should use type alias: {code}"
    );
}

#[test]
fn define_emits_type_param_output_structure() {
    let (code, _, _) = gen_tsx_script_full(
        r#"<script setup lang="ts">const emit = defineEmits<{ click: [e: MouseEvent] }>()</script><template><div/></template>"#,
    );

    // Positive: type alias should be created
    assert!(
        code.contains("___VERTER___defineEmits_Type"),
        "should create emits type alias: {code}"
    );
    // Positive: defineEmits should use the type alias
    assert!(
        code.contains("defineEmits<___VERTER___defineEmits_Type>()"),
        "defineEmits should use type alias: {code}"
    );
}

#[test]
fn define_props_type_content_is_source_mapped() {
    // Verify that individual properties inside defineProps<{ foo: string }>
    // have sourcemap coverage via move_wrapped.
    let source = r#"<script setup lang="ts">const props = defineProps<{ foo: string, bar: number }>()</script><template><div/></template>"#;
    let alloc = Allocator::new();
    let mut ct = CodeTransform::new(source, &alloc);

    let bytes = source.as_bytes();
    let mut syntax = crate::parser::Syntax::new(false);
    crate::tokenizer::byte::tokenize_sfc(bytes, |e| {
        syntax.handle(
            &e,
            &crate::diagnostics::SyntaxPluginContext {
                input: source,
                bytes,
                options: &crate::diagnostics::SyntaxPluginOptions::default(),
                diagnostics: Vec::new(),
            },
        )
    });

    let options = IdeScriptOptions {
        component_name: "App",
        js_component_name: "App",
        filename: "App.vue",
        scope_id: "data-v-abc123",
        has_scoped_style: false,
        runtime_module_name: "vue",
        macro_runtime: None,
        types_module_name: "@verter/types",
        is_vapor: false,
        embed_ambient_types: true,
        is_jsx: false,
        conditional_root_narrowing: false,
        style_v_bind_vars: vec![],
        style_usage_complete: true,
        css_modules: vec![],
        template_used_vars: None,
        custom_elements: None,
    };

    let template_end = syntax.template_ast().map(|tpl| {
        tpl.root
            .tag_close
            .as_ref()
            .map(|tc| tc.end)
            .unwrap_or(tpl.root.tag_open.end)
    });

    let result = generate_ide_script(
        syntax.script(),
        syntax.script_setup(),
        syntax.template_ast(),
        source,
        &mut ct,
        &alloc,
        &options,
        template_end,
    )
    .expect("recorded script edits apply");

    if let (Some(return_close), Some(pos)) = (&result.return_close, result.return_close_pos) {
        ct.prepend_left(pos, return_close);
    }

    // Generate the sourcemap
    let map = ct
        .generate_map(crate::code_transform::SourceMapOptions::new().with_source("App.vue"))
        .expect("mapped transform");

    let output = ct.build_string();

    // Find the position of the type block in the original source
    let type_block_start = source.find("{ foo:").unwrap() as u32;
    let type_block_end = source.find("}>()").unwrap() as u32;

    // Check that there's a sourcemap token covering the type block.
    // The move_wrapped operation preserves Original chunks, so there should
    // be a token at or near the start of the type block.
    let tokens: Vec<_> = map.get_tokens().collect();
    let has_type_coverage = tokens.iter().any(|t| {
        let src = t.get_src_col();
        src >= type_block_start && src < type_block_end
    });
    assert!(
        has_type_coverage,
        "type block [{}..{}) should have sourcemap coverage.\nOutput: {}\nTokens: {:?}",
        type_block_start, type_block_end, output, tokens
    );

    // Verify the type content appears in the output in the type alias
    assert!(
        output.contains("Prettify<{ foo: string, bar: number }>"),
        "type content should be in the Prettify wrapper: {output}"
    );
}

#[test]
fn comp_flow_declares_enclosing_v_for_bindings_before_its_conditions() {
    let source = r#"<script setup lang="ts">
import Child from './Child.vue'
const items = [{ ok: true }]
</script>
<template>
  <div v-for="(item, index) in items">
    <Child v-if="item.ok && index > 0" ref="el" />
  </div>
</template>"#;
    let (code, _, _tc) = gen_tsx_script_full(source);
    assert_comp_condition_bindings(
        &code,
        tag_offset(source, "Child"),
        "item.ok && index > 0",
        &["item", "index"],
    );
    assert!(
        code.contains("const [item, index] = ___VERTER___flowEach2("),
        "both loop aliases retain their iterable-derived types:\n{code}"
    );
}

#[test]
fn comp_flow_declares_enclosing_v_slot_bindings_before_its_conditions() {
    let source = r#"<script setup lang="ts">
import Parent from './Parent.vue'
import Child from './Child.vue'
</script>
<template>
  <Parent v-slot="{ shown }">
    <Child v-if="shown" ref="el" />
  </Parent>
</template>"#;
    let (code, _, _tc) = gen_tsx_script_full(source);
    let parent = tag_offset(source, "Parent");
    assert_comp_condition_bindings(&code, tag_offset(source, "Child"), "shown", &["shown"]);
    assert!(
        code.contains(&format!(
            "type __Parent0 = ReturnType<typeof ___VERTER___Comp{parent}>;"
        )) && code.contains("const { shown } = {} as __SlotProps0;"),
        "the slot binding retains its parent component's slot type:\n{code}"
    );
}

/// Check the lexical contract independently of whether a conditional chain
/// owns its declarations or shares an enclosing frame with sibling chains.
fn assert_comp_condition_bindings(code: &str, component: usize, condition: &str, names: &[&str]) {
    use oxc_ast::AstKind;

    let allocator = oxc_allocator::Allocator::new();
    let parsed =
        verter_parser::oxc_parse::Parser::new(&allocator, code, oxc_span::SourceType::tsx())
            .parse();
    assert!(parsed.diagnostics.is_empty(), "invalid TSX:\n{code}");
    let built = oxc_semantic::SemanticBuilder::new_compiler()
        .with_build_nodes(true)
        .build(&parsed.program);
    assert!(built.diagnostics.is_empty(), "invalid scopes:\n{code}");
    let semantic = built.semantic;
    let scoping = semantic.scoping();
    let capture = format!("const ___VERTER___s{component} =");
    let mut checked = 0;
    for node in semantic.nodes().iter() {
        let AstKind::IfStatement(statement) = node.kind() else {
            continue;
        };
        let test = statement.test.span();
        let body = statement.consequent.span();
        if &code[test.start as usize..test.end as usize] != condition
            || !code[body.start as usize..body.end as usize].contains(&capture)
        {
            continue;
        }
        checked += 1;
        for name in names {
            let mut references = 0;
            for node in semantic.nodes().iter() {
                let AstKind::IdentifierReference(identifier) = node.kind() else {
                    continue;
                };
                if identifier.name != *name
                    || identifier.span.start < test.start
                    || identifier.span.end > test.end
                {
                    continue;
                }
                references += 1;
                let reference = scoping.get_reference(identifier.reference_id());
                let symbol = reference.symbol_id().unwrap_or_else(|| {
                    panic!("component condition reads unbound `{name}`:\n{code}")
                });
                assert!(
                    scoping.symbol_span(symbol).end <= test.start,
                    "`{name}` must be declared before the component condition:\n{code}"
                );
                assert!(
                    scoping
                        .scope_ancestors(reference.scope_id())
                        .any(|scope| scope == scoping.symbol_scope_id(symbol)),
                    "`{name}` must be visible in the component condition:\n{code}"
                );
            }
            assert_eq!(references, 1, "condition must read `{name}`:\n{code}");
        }
    }
    assert_eq!(
        checked, 1,
        "component must capture its narrowed branch:\n{code}"
    );
}
