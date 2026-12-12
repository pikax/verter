use super::*;
use crate::ast::types::*;
use crate::parser::types::RootNodeTemplateContent;
use crate::template::oxc::types::Dynamism;
use crate::types::NodeTag;
use oxc_allocator::Allocator;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

fn make_options() -> TemplateCodeGenOptions {
    TemplateCodeGenOptions {
        mode: super::super::CodeGenMode::Vapor,
        is_inline: false,
        is_production: false,
        comments: true,
        ..Default::default()
    }
}

fn make_options_inline() -> TemplateCodeGenOptions {
    TemplateCodeGenOptions {
        mode: super::super::CodeGenMode::Vapor,
        is_inline: true,
        is_production: false,
        comments: true,
        ..Default::default()
    }
}

fn make_resolver(_alloc: &Allocator) -> BindingResolver<'_> {
    BindingResolver::new(FxHashMap::default(), false)
}

fn make_root(
    tag_open: NodeTag,
    tag_close: Option<NodeTag>,
    content: Option<RootNodeTemplateContent>,
) -> RootNodeTemplate {
    RootNodeTemplate {
        tag_open,
        tag_close,
        lang: None,
        attributes: Vec::new(),
        content,
    }
}

/// Create a minimal empty TemplateAst for tests that don't need AST lookups.
fn make_empty_ast(root: &RootNodeTemplate) -> TemplateAst {
    TemplateAst {
        nodes: Vec::new(),
        root: root.clone(),
    }
}

fn apply_output<'a>(source: &str, out: CodeGenOutput<'a>, alloc: &'a Allocator) -> String {
    let mut ct = crate::code_transform::CodeTransform::new(source, alloc);
    out.apply_to(&mut ct).expect("recorded edits apply");
    ct.build_string()
}

// ==================== Full pipeline integration tests ====================

/// Run a .vue source through the full new_impl pipeline and return the
/// generated output for CodeGenMode::Vapor.
pub(crate) fn run_full_pipeline(source: &str) -> String {
    run_full_pipeline_mode(source, super::super::CodeGenMode::Vapor)
}

/// Run a .vue source through the full new_impl pipeline and return the
/// generated output for a given CodeGenMode.
fn run_full_pipeline_mode(source: &str, mode: super::super::CodeGenMode) -> String {
    use crate::code_transform::CodeTransform;
    use crate::diagnostics::{SyntaxPluginContext, SyntaxPluginOptions};
    use crate::parser::Syntax as NewSyntax;
    use crate::script::{generate_script, ScriptCodeGenOptions};
    use crate::template::code_gen::generate_template;
    use crate::template::oxc::parse_template_expressions;
    use crate::tokenizer::byte::tokenize;
    use oxc_span::SourceType;

    let alloc = Allocator::default();
    let opts = SyntaxPluginOptions::default();
    let ctx = SyntaxPluginContext {
        input: source,
        bytes: source.as_bytes(),
        options: &opts,
        diagnostics: Vec::new(),
    };
    let mut syntax = NewSyntax::new(false);
    tokenize(source.as_bytes(), |e| syntax.handle(&e, &ctx));

    let mut ct = CodeTransform::new(source, &alloc);
    let script_opts = ScriptCodeGenOptions {
        component_name: "Anonymous",
        scope_id: "a4f2eed6",
        has_scoped_style: syntax.has_style_scope(),
        ..Default::default()
    };
    let prepared = crate::script::prepared::PreparedScript::build(
        source,
        syntax.script(),
        syntax.script_setup(),
        &alloc,
    );
    let script_result = generate_script(
        syntax.script(),
        syntax.script_setup(),
        &prepared,
        source,
        &mut ct,
        &alloc,
        &script_opts,
        crate::script::bindings::script_lane_bindings(
            syntax.script_setup(),
            &prepared,
            script_opts.macro_runtime,
            &alloc,
        ),
    )
    .expect("recorded script edits apply");

    let template_ast = syntax.take_template_ast();
    if let Some(ast) = &template_ast {
        let oxc_ast = parse_template_expressions(ast, source, &alloc, SourceType::tsx(), false);
        let mut ct2 = CodeTransform::new(source, &alloc);
        generate_template(
            ast,
            &oxc_ast,
            source,
            &mut ct2,
            &alloc,
            script_result.bindings,
            &super::super::TemplateCodeGenOptions {
                mode,
                ..Default::default()
            },
        )
        .expect("recorded template edits apply");
        ct2.build_string()
    } else {
        "(no template)".to_string()
    }
}

// ==================== Template ref ====================

#[test]
fn template_ref_static() {
    // Vue 3.6: a static ref outside `v-for` binds through
    // `_setStaticTemplateRef(n0, "el")` with no per-render setter.
    let source = "<template><div ref=\"el\">content</div></template>";
    let result = run_full_pipeline(source);
    assert!(
        result.contains("_setStaticTemplateRef(n0, \"el\")"),
        "Expected _setStaticTemplateRef, got: {result}"
    );
    assert!(!result.contains("_setTemplateRef("), "got: {result}");
}

// ==================== enter/leave_template: empty ====================

#[test]
fn empty_template_returns_null() {
    let alloc = Allocator::default();
    let mut out = CodeGenOutput::new(&alloc);
    let options = make_options();
    let resolver = make_resolver(&alloc);

    let source = "<template></template>";
    let root = make_root(
        NodeTag {
            start: 0,
            end: 10,
            name_end: 9,
        },
        Some(NodeTag {
            start: 10,
            end: 21,
            name_end: 20,
        }),
        Some(RootNodeTemplateContent {
            start: 10,
            end: 10,
            children: SmallVec::new(),
            v_if_chains: SmallVec::new(),
        }),
    );
    let ast = make_empty_ast(&root);
    let mut gen = VaporCodeGen::new(&ast, resolver, "", &options);

    gen.enter_template(&root, source, &mut out);
    gen.leave_template(&root, source, &mut out);

    let result = apply_output(source, out, &alloc);
    assert!(result.contains("return null"));
    assert!(result.contains("function render("));
    assert!(result.ends_with('}'));
}

// ==================== single static element ====================

#[test]
fn single_static_element() {
    let alloc = Allocator::default();
    let mut out = CodeGenOutput::new(&alloc);
    let options = make_options();
    let resolver = make_resolver(&alloc);
    let source = "<template><div>hello</div></template>";

    let root = make_root(
        NodeTag {
            start: 0,
            end: 10,
            name_end: 9,
        },
        Some(NodeTag {
            start: 26,
            end: 37,
            name_end: 36,
        }),
        Some(RootNodeTemplateContent {
            start: 10,
            end: 26,
            children: SmallVec::new(),
            v_if_chains: SmallVec::new(),
        }),
    );
    let ast = make_empty_ast(&root);
    let mut gen = VaporCodeGen::new(&ast, resolver, source, &options);

    let element = ElementNode {
        tag_open: NodeTag {
            start: 10,
            end: 15,
            name_end: 14,
        },
        tag_close: Some(NodeTag {
            start: 20,
            end: 26,
            name_end: 25,
        }),
        tag_type: TagType::Element,
        is_self_closing: false,
        props: Vec::new(),
        content: Some(ElementContent {
            start: 15,
            end: 20,
            children: SmallVec::new(),
            v_if_chains: SmallVec::new(),
        }),
        v_condition: None,
        v_for: None,
        v_slot: None,
        v_once: None,
        v_ref: None,
        prop_flag: PropFlag::empty(),
        children_flag: ChildrenFlag::empty(),
        children_mode: ChildrenMode::TextOnlyStatic,
        is_fully_static: false,
    };

    let text = TextNode {
        start: 15,
        end: 20,
        is_entity: false,
        is_whitespace_only: false,
    };

    // Simulate the DFS walk
    gen.enter_template(&root, source, &mut out);
    gen.enter_element(NodeId(0), &element, None, source, &mut out);

    // Visit text child
    gen.visit_text(NodeId(1), &text, source, &mut out);

    // Fake OXC data not needed for static text
    gen.leave_element(NodeId(0), &element, None, source, &mut out);
    gen.leave_template(&root, source, &mut out);

    let result = apply_output(source, out, &alloc);
    // Should contain template declaration (minimized: no trailing close tag)
    assert!(result.contains("_template(\"<div>hello\""));
    // Should contain render function
    assert!(result.contains("function render("));
    // Should contain template instantiation
    assert!(result.contains("const n0 = t0()"));
    // Should return the node
    assert!(result.contains("return n0"));
    // No effects for static content
    assert!(!result.contains("_renderEffect"));
}

// ==================== inline mode ====================

#[test]
fn inline_mode_uses_arrow_function() {
    let alloc = Allocator::default();
    let mut out = CodeGenOutput::new(&alloc);
    let options = make_options_inline();
    let resolver = make_resolver(&alloc);
    let source = "<template><div></div></template>";

    let root = make_root(
        NodeTag {
            start: 0,
            end: 10,
            name_end: 9,
        },
        Some(NodeTag {
            start: 21,
            end: 32,
            name_end: 31,
        }),
        Some(RootNodeTemplateContent {
            start: 10,
            end: 21,
            children: SmallVec::new(),
            v_if_chains: SmallVec::new(),
        }),
    );
    let ast = make_empty_ast(&root);
    let mut gen = VaporCodeGen::new(&ast, resolver, source, &options);

    let element = ElementNode {
        tag_open: NodeTag {
            start: 10,
            end: 15,
            name_end: 14,
        },
        tag_close: Some(NodeTag {
            start: 15,
            end: 21,
            name_end: 20,
        }),
        tag_type: TagType::Element,
        is_self_closing: false,
        props: Vec::new(),
        content: Some(ElementContent {
            start: 15,
            end: 15,
            children: SmallVec::new(),
            v_if_chains: SmallVec::new(),
        }),
        v_condition: None,
        v_for: None,
        v_slot: None,
        v_once: None,
        v_ref: None,
        prop_flag: PropFlag::empty(),
        children_flag: ChildrenFlag::empty(),
        children_mode: ChildrenMode::Empty,
        is_fully_static: false,
    };

    gen.enter_template(&root, source, &mut out);
    gen.enter_element(NodeId(0), &element, None, source, &mut out);
    gen.leave_element(NodeId(0), &element, None, source, &mut out);
    gen.leave_template(&root, source, &mut out);

    let result = apply_output(source, out, &alloc);
    assert!(result.contains("return (_ctx,_cache) => {"));
}

// ==================== element with dynamic text ====================

#[test]
fn element_with_interpolation() {
    let alloc = Allocator::default();
    let mut out = CodeGenOutput::new(&alloc);
    let options = make_options();
    let resolver = make_resolver(&alloc);
    // <template><div>{{ msg }}</div></template>
    let source = "<template><div>{{ msg }}</div></template>";

    let root = make_root(
        NodeTag {
            start: 0,
            end: 10,
            name_end: 9,
        },
        Some(NodeTag {
            start: 29,
            end: 40,
            name_end: 39,
        }),
        Some(RootNodeTemplateContent {
            start: 10,
            end: 29,
            children: SmallVec::new(),
            v_if_chains: SmallVec::new(),
        }),
    );
    let ast = make_empty_ast(&root);
    let mut gen = VaporCodeGen::new(&ast, resolver, source, &options);

    let element = ElementNode {
        tag_open: NodeTag {
            start: 10,
            end: 15,
            name_end: 14,
        },
        tag_close: Some(NodeTag {
            start: 23,
            end: 29,
            name_end: 28,
        }),
        tag_type: TagType::Element,
        is_self_closing: false,
        props: Vec::new(),
        content: Some(ElementContent {
            start: 15,
            end: 23,
            children: SmallVec::new(),
            v_if_chains: SmallVec::new(),
        }),
        v_condition: None,
        v_for: None,
        v_slot: None,
        v_once: None,
        v_ref: None,
        prop_flag: PropFlag::empty(),
        children_flag: ChildrenFlag::empty().add(ChildrenFlags::HasInterpolation),
        children_mode: ChildrenMode::TextOnlyDynamic,
        is_fully_static: false,
    };

    let interp = InterpolationNode {
        start: 15,
        end: 23,
        inner_start: 18,
        inner_end: 21,
    };

    // We need a dummy OxcParsedExpression for the trait call
    let oxc_expr = OxcParsedExpression {
        offset: 0,
        expression: None,
        multi_statement: false,
        statements: None,
        errors: None,
        bindings: None,
        ide_recovery_scope: None,
        dynamism: Dynamism::Static,
    };

    gen.enter_template(&root, source, &mut out);
    gen.enter_element(NodeId(0), &element, None, source, &mut out);
    gen.visit_interpolation(NodeId(1), &interp, &oxc_expr, source, &mut out);
    gen.leave_element(NodeId(0), &element, None, source, &mut out);
    gen.leave_template(&root, source, &mut out);

    let result = apply_output(source, out, &alloc);

    // Should have template with space placeholder (minimized: no trailing close tag)
    assert!(result.contains("_template(\"<div> \""));
    // Should have render effect with setText
    assert!(result.contains("_renderEffect"));
    assert!(result.contains("_setText"));
    assert!(result.contains("_toDisplayString"));
    assert!(result.contains("_ctx.msg"));
}

// ==================== Non-root component / slot outlet ====================

/// @ai-generated — Non-root component emits _setInsertionState
#[test]
fn non_root_component_emits_insertion_state() {
    let source = "<template><div><my-comp></my-comp></div></template>";
    let result = run_full_pipeline(source);
    assert!(
        result.contains("_setInsertionState("),
        "Expected _setInsertionState for non-root component, got: {result}"
    );
    assert!(
        result.contains("_createComponent("),
        "Expected _createComponent, got: {result}"
    );
    // The parent div should still have a template
    assert!(
        result.contains("_template("),
        "Expected _template for parent div, got: {result}"
    );
}

/// @ai-generated — Non-root component with sibling gets correct child index
#[test]
fn non_root_component_after_sibling() {
    let source = "<template><div><span>text</span><my-comp></my-comp></div></template>";
    let result = run_full_pipeline(source);
    assert!(
        result.contains("_setInsertionState("),
        "Expected _setInsertionState, got: {result}"
    );
    // Second child (index 1), mounted once — numeric index, no `<!>`.
    // Official rc.5: `_setInsertionState(n2, 2)`, not the former 4-arg call.
    assert!(
        result.contains(", 1)"),
        "Expected child index 1 for component after span, got: {result}"
    );
    assert!(
        !result.contains("<!>"),
        "a mounted-once component never needs a persistent anchor, got: {result}"
    );
}

// ==================== Byte-identical codegen contract ====================
//
// These goldens pin the EXACT Vapor render output for a representative corpus:
// nested elements, sibling runs, mixed static/dynamic children, components,
// named slots, slot outlets, v-if/v-else, v-for, multiple roots, void
// elements, and deep dynamic subtrees. Vapor codegen emits a deterministic
// LF-terminated string, so every case is compared RAW (no end-of-line folding)
// against its in-source expected output: any single-byte drift — including a
// stray CRLF — fails the contract. The `deep_dynamic` case deliberately
// exercises nav lines that reference outer node refs so the comparison covers
// that shape too.

/// (case name, `.vue` source, exact expected Vapor render output).
const BYTE_IDENTICAL_CORPUS: &[(&str, &str, &str)] = &[
    (
        "nested",
        "<template><div><span><b>deep</b></span></div></template>",
        "const t0 = _template(\"<div><span><b>deep\", 3)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n0 = t0()\n  return n0\n}",
    ),
    (
        "siblings",
        "<template><div><span>a</span><span>b</span><span>c</span></div></template>",
        "const t0 = _template(\"<div><span>a</span><span>b</span><span>c\", 3)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n0 = t0()\n  return n0\n}",
    ),
    (
        "mixed_static_dynamic_children",
        "<template><div><span>static</span><p>{{ msg }}</p><span>more</span></div></template>",
        // Dynamic <p> text ref consumes id 0 before the root nav ref. A
        // single effect gets a concise (non-block) arrow body.
        "const t0 = _template(\"<div><span>static</span><p> </p><span>more\", 1)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n1 = t0()\n  const p0 = _next(_child(n1))\n  const x0 = _txt(p0)\n  _renderEffect(() => _setText(x0, _toDisplayString(_ctx.msg)))\n  return n1\n}",
    ),
    (
        "dynamic_after_siblings",
        "<template><div><a>x</a><b>y</b><c>{{ z }}</c></div></template>",
        // (1) Hoisted templates emit in allocation-index order (nested
        // closure template before enclosing root — DFS visits children first).
        // (2) Mounted-once component uses 2-arg `_setInsertionState(parent, index)`.
        "const t0 = _template(\" \")\nconst t1 = _template(\"<div><a>x</a><b>y\", 1)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n1 = t1()\n  _setInsertionState(n1, 2)\n  const _component_c = _resolveComponent(\"c\")\n  const n0 = _createComponent(_component_c, null, { default: () => {\n      const n0 = t0()\n      const x0 = _txt(n0)\n      _renderEffect(() => _setText(x0, _toDisplayString(_ctx.z)))\n      return n0\n    }, _: 2 }, true)\n  return n1\n}",
    ),
    (
        "text_interp_coalesce",
        "<template><div>hello {{ name }} world</div></template>",
        // A dynamic text run's static content lives only in the _setText
        // expression -- the hoisted HTML template collapses the whole run
        // to one space (verified against the real compiler).
        "const t0 = _template(\"<div> \", 1)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n0 = t0()\n  const x0 = _txt(n0)\n  _renderEffect(() => _setText(x0, \"hello \" + _toDisplayString(_ctx.name) + \" world\"))\n  return n0\n}",
    ),
    (
        "comment_between_siblings",
        "<template><div><span>a</span><!-- c --><p>{{ b }}</p></div></template>",
        // Dynamic <p> text ref consumes id 0 before the root nav ref.
        "const t0 = _template(\"<div><span>a</span><!-- c --><p> \", 1)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n1 = t0()\n  const p0 = _nthChild(n1, 2)\n  const x0 = _txt(p0)\n  _renderEffect(() => _setText(x0, _toDisplayString(_ctx.b)))\n  return n1\n}",
    ),
    (
        "component",
        "<template><div><MyComp :title=\"t\">child</MyComp></div></template>",
        // Nested closure template before enclosing root; 1-arg append
        // (`_setInsertionState(n2)` — component is the div's only content).
        "const t0 = _template(\"child\", 2)\nconst t1 = _template(\"<div>\", 1)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n1 = t1()\n  _setInsertionState(n1)\n  const _component_MyComp = _resolveComponent(\"MyComp\")\n  const n0 = _createComponent(_component_MyComp, { title: () => (_ctx.t) }, { default: () => {\n      const n0 = t0()\n      return n0\n    }, _: 2 }, true)\n  return n1\n}",
    ),
    (
        "component_named_slots",
        "<template><MyComp><template #header>H {{ x }}</template>default</MyComp></template>",
        // A dynamic text run's static content lives only in _setText -- the
        // hoisted HTML template collapses the whole run to one space.
        "const t0 = _template(\" \")\nconst t1 = _template(\"default\", 2)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const _component_MyComp = _resolveComponent(\"MyComp\")\n  const n1 = _createComponent(_component_MyComp, null, { \"header\": () => {\n      const n0 = t0()\n      const x0 = _txt(n0)\n      _renderEffect(() => _setText(x0, \"H \" + _toDisplayString(_ctx.x)))\n      return n0\n    }, \"default\": () => {\n      const n1 = t1()\n      return n1\n    } }, true)\n  return n1\n}",
    ),
    (
        "slot_outlet",
        "<template><div><slot name=\"head\"/></div></template>",
        // 1-arg append; named fallback-less slot omits `props: null`
        // (`_createSlot("head")`, not `_createSlot("head", null)`).
        "const t0 = _template(\"<div>\", 1)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n1 = t0()\n  _setInsertionState(n1)\n  const n0 = _createSlot(\"head\")\n  return n1\n}",
    ),
    (
        "v_if_else",
        "<template><div v-if=\"a\">A {{ x }}</div><div v-else>B</div></template>",
        // Flags match official `genIfFlags` (rc.5 `basic-interpolation.vue`
        // v-if/v-else: 325, same shape). Id order: construct-own, wasted
        // branch-entry, then content (`n0`=if, `n2`=true, `n4`=false; 1 and 3
        // wasted, never printed). Each branch's own `_template()` root bit
        // propagates from `isSingleRootChild`: the v-if/v-else pair is the
        // template's sole top-level construct, so `t0` (dynamic, not static)
        // gets root-only (1) and `t1` (static) gets root|static (3) —
        // verified directly against `@vue/compiler-vapor` 3.6.0-rc.5.
        "const t0 = _template(\"<div> \", 1)\nconst t1 = _template(\"<div>B\", 3)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n0 = _createIf(() => (_ctx.a), () => {\n    const n2 = t0()\n    const x2 = _txt(n2)\n    _renderEffect(() => _setText(x2, \"A \" + _toDisplayString(_ctx.x)))\n    return n2\n  }, () => {\n    const n4 = t1()\n    return n4\n}, 325 /* TRUE_SINGLE_ROOT, FALSE_SINGLE_ROOT, FALSE_NO_SCOPE, KEYED_INDEX_0 */)\n  return n0\n}",
    ),
    (
        "v_for",
        "<template><li v-for=\"item in items\">{{ item }}</li></template>",
        // For-construct id `n0`, one wasted item-entry id, then content `n2`
        // (same `enterBlock` pattern as v-if). Loop vars renamed
        // `_for_item0`/`_for_item0.value`. Flags-present + no `:key` uses
        // `undefined` in the key slot before `8 /* IS_SINGLE_NODE */`.
        "const t0 = _template(\"<li> \")\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n0 = _createFor(() => (_ctx.items), (_for_item0) => {\n    const n2 = t0()\n    const x2 = _txt(n2)\n    _renderEffect(() => _setText(x2, _toDisplayString(_for_item0.value)))\n    return n2\n  }, undefined, 8 /* IS_SINGLE_NODE */)\n  return n0\n}",
    ),
    (
        "multi_root",
        "<template><div>a</div><span>{{ b }}</span></template>",
        // `x`/`n` share one counter — span text ref is `x1`, not `x0`.
        "const t0 = _template(\"<div>a\", 2)\nconst t1 = _template(\"<span> \")\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n0 = t0()\n  const n1 = t1()\n  const x1 = _txt(n1)\n  _renderEffect(() => _setText(x1, _toDisplayString(_ctx.b)))\n  return [n0, n1]\n}",
    ),
    (
        "void_self_closing",
        "<template><div><br/><img src=\"x\"></div></template>",
        "const t0 = _template(\"<div><br><img src=x>\", 3)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n0 = t0()\n  return n0\n}",
    ),
    (
        "static_and_dynamic_attrs",
        "<template><div class=\"c\" :id=\"i\">{{ m }}</div></template>",
        "const t0 = _template(\"<div class=c> \", 1)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n0 = t0()\n  const x0 = _txt(n0)\n  _renderEffect(() => {\n    _setProp(n0, \"id\", _ctx.i)\n    _setText(x0, _toDisplayString(_ctx.m))\n  })\n  return n0\n}",
    ),
    (
        "deep_dynamic",
        "<template><div><section><article><p>{{ deep }}</p></article></section></div></template>",
        // Deep interpolation text ref (x0) consumes id 0 before root nav
        // (n/x merge shifts root from n2 to n3).
        "const t0 = _template(\"<div><section><article><p> \", 1)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n3 = t0()\n  const p2 = _child(n3)\n  const p1 = _child(n2)\n  const p0 = _child(n1)\n  const x0 = _txt(p0)\n  _renderEffect(() => _setText(x0, _toDisplayString(_ctx.deep)))\n  return n3\n}",
    ),
    (
        "component_in_element_with_trailing_text",
        "<template><div><MyComp>x</MyComp>after {{ a }}</div></template>",
        // Following dynamic text in the same parent needs `_next()` past
        // this position → persistent `<!>` even though this is a component
        // (`t1 = "<div><!> "`, `_setInsertionState(n3, n2)`). The trailing
        // text is a direct sibling of a STRUCTURAL (component) child, so it
        // reaches its own position through the SAME shared nav chain the
        // component's anchor uses (`n1 = _next(n2, true)`, carrying the
        // text-node hint), not a standalone `_txt()` off the container —
        // official `@vue/compiler-vapor` emits the same chained `_next` with
        // no `_txt()` (same shape modulo Verter's own id numbering; 3.6.0-rc.15
        // adds the `true` text hint). Official ALSO interleaves
        // the resulting `_renderEffect` right after the component statement
        // instead of deferring it to the end. Official 3rd-arg default-slot
        // form vs `{default:...}` is a disclosed, separate divergence.
        "const t0 = _template(\"x\", 2)\nconst t1 = _template(\"<div><!> \", 1)\nfunction render(_ctx, $props, $emit, $attrs, $slots) {\n  const n3 = t1()\n  const n2 = _child(n3)\n  const n1 = _next(n2, true)\n  _setInsertionState(n3, n2)\n  const _component_MyComp = _resolveComponent(\"MyComp\")\n  const n0 = _createComponent(_component_MyComp, null, { default: () => {\n      const n0 = t0()\n      return n0\n    }, _: 2 }, true)\n  _renderEffect(() => _setText(n1, \"after \" + _toDisplayString(_ctx.a)))\n  return n3\n}",
    ),
];

/// Emitted Vapor render code must stay byte-for-byte identical across the whole
/// corpus. Full-string equality compared RAW (not substring checks, no
/// end-of-line folding) makes any single-byte drift fail loudly.
#[test]
fn vapor_codegen_is_byte_identical_across_corpus() {
    for (name, source, expected) in BYTE_IDENTICAL_CORPUS {
        let actual = run_full_pipeline(source);
        assert_eq!(
            actual, *expected,
            "Vapor output drifted for case `{name}`.\n--- source ---\n{source}\n--- actual ---\n{actual}"
        );
    }
}

/// A node's DOM child index is the count of its preceding DOM siblings:
/// adjacent text/interpolation runs coalesce to one child, comments count only
/// when enabled, and every element counts once. The running child cursor must
/// reproduce this exactly; an off-by-one would corrupt the emitted
/// `_next(n, IDX)` / `_setInsertionState(n, null, IDX, true)` index. Each fixture
/// is chosen so a mis-maintained cursor lands on the wrong integer.
///
/// This pins the index VALUES and binds them to the mechanism that must produce
/// them. A correct per-child preceding-sibling rescan emits the very same
/// integers, so the value assertions alone cannot distinguish a running cursor
/// from the rescan path; the closing source check ties the pinned values to the
/// `observe_dom_*` cursor observers and asserts the `compute_dom_child_index`
/// rescan is gone, so reintroducing it fails THIS test — not only its companion
/// `dom_child_index_comes_from_running_cursor_not_per_child_rescan`.
#[test]
fn dom_child_index_counts_preceding_siblings_exactly() {
    // A dynamic element after three static element siblings → DOM index 3.
    // Dynamic 4th span text ref consumes id 0 (dynamic-before-nav), so root is `n1`.
    let r = run_full_pipeline(
        "<template><div><span>0</span><span>1</span><span>2</span><span>{{ d }}</span></div></template>",
    );
    assert!(
        r.contains("_nthChild(n1, 3)"),
        "dynamic 4th element child must be DOM index 3, got:\n{r}"
    );
    assert!(
        !r.contains("_nthChild(n1, 2)") && !r.contains("_nthChild(n1, 4)"),
        "DOM index off-by-one for the 4th child, got:\n{r}"
    );

    // span(0) comment(1) p(2): an enabled comment advances the index.
    let r =
        run_full_pipeline("<template><div><span>a</span><!-- c --><p>{{ b }}</p></div></template>");
    assert!(
        r.contains("_nthChild(n1, 2)"),
        "an enabled comment must advance the DOM index to 2, got:\n{r}"
    );

    // Component after two siblings: numeric index 2 (rc.5 2-arg form).
    let r = run_full_pipeline("<template><div><a>x</a><b>y</b><c>{{ z }}</c></div></template>");
    assert!(
        r.contains("_setInsertionState(n1, 2)"),
        "component after two siblings must insert at DOM index 2, got:\n{r}"
    );

    // Coalescing: a leading text+interpolation run is ONE child, so the
    // following element is index 1 (not 2). `<div>t{{i}}<span>{{d}}</span></div>`
    // → the span is DOM child 1.
    let r = run_full_pipeline("<template><div>t{{ i }}<span>{{ d }}</span></div></template>");
    assert!(
        r.contains("_next(_child(n0))"),
        "a leading text+interpolation run coalesces to one child; the span must be DOM index 1, got:\n{r}"
    );

    // Bind those pinned values to their mechanism. A correct preceding-sibling
    // rescan emits the same integers, so the checks above cannot by themselves
    // tell a running cursor apart from the per-child `compute_dom_child_index`
    // rescan that produced identical indices. Reading the walker source closes
    // that gap: the indices must flow from the running cursor observers
    // (elements via `observe_dom_element`, coalescing text/interpolation via
    // `observe_dom_text_run`, rendered comments via `observe_dom_comment`), and
    // the rescan helper must be gone — reintroducing it makes THIS test fail.
    let mod_rs = vapor_production_source("mod.rs");
    let element_rs = vapor_production_source("element.rs");
    assert!(
        mod_rs.contains("observe_dom_element")
            && mod_rs.contains("observe_dom_text_run")
            && mod_rs.contains("observe_dom_comment"),
        "the pinned DOM indices must come from the running cursor observers \
         (`observe_dom_element` / `observe_dom_text_run` / `observe_dom_comment`)"
    );
    assert!(
        !mod_rs.contains("compute_dom_child_index")
            && !element_rs.contains("compute_dom_child_index"),
        "the per-child preceding-sibling rescan `compute_dom_child_index` emitted these same \
         indices; it must be absent so the pinned values come only from the running cursor"
    );
}

/// The DOM child index is produced by a running cursor — advanced once per
/// observed child — NOT by rescanning a node's preceding siblings on every
/// child. A value-only check cannot tell the two apart, because the deleted
/// per-child rescan produced the very same indices; this guard is therefore
/// structural. It is RED against any tree that still carries the rescan helper
/// and GREEN only once the cursor observers own the index.
#[test]
fn dom_child_index_comes_from_running_cursor_not_per_child_rescan() {
    let mod_rs = vapor_production_source("mod.rs");
    let element_rs = vapor_production_source("element.rs");

    // Negative: the per-child preceding-sibling rescan helper is gone. While it
    // existed it produced the same indices a running cursor does, so only a
    // structural check — not an emitted-value check — distinguishes them.
    assert!(
        !mod_rs.contains("compute_dom_child_index")
            && !element_rs.contains("compute_dom_child_index"),
        "the per-child preceding-sibling rescan `compute_dom_child_index` must be deleted; \
         the DOM child index is read from a running cursor instead"
    );

    // Positive: the walk advances one running cursor per child and reads each
    // element's index from it — elements via `observe_dom_element`, coalescing
    // text/interpolation via `observe_dom_text_run`, rendered comments via
    // `observe_dom_comment`.
    assert!(
        mod_rs.contains("observe_dom_element"),
        "each element's DOM index must come from the running cursor (`observe_dom_element`)"
    );
    assert!(
        mod_rs.contains("observe_dom_text_run") && mod_rs.contains("observe_dom_comment"),
        "text/interpolation runs and rendered comments must advance the running cursor via \
         `observe_dom_text_run` / `observe_dom_comment`"
    );
}

/// Read the production portion of a Vapor codegen source file — everything
/// before its first `#[cfg(test)]` attribute, so test-only code in that file
/// never trips the production-code guards below. The file is located via
/// `CARGO_MANIFEST_DIR` + `Path::join` so the scan is cross-platform and
/// independent of the test's working directory.
fn vapor_production_source(file: &str) -> String {
    use std::path::Path;

    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("template")
        .join("code_gen")
        .join("vapor")
        .join(file);
    let src = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read vapor source `{}`: {e}", path.display()));
    src.split("#[cfg(test)]").next().unwrap_or(&src).to_string()
}

/// The render body is assembled through the reusable format-sink arena
/// (`alloc_fmt` → one bump per line) and emitted via a single `CodeTransform`
/// overwrite of the `<template>` span; it is NEVER produced by editing
/// already-emitted output in place. Two guards, both discriminating:
///
/// 1. No Vapor codegen source edits already-emitted output in place
///    (`String::replace`/`replacen`, `replace_range`, or `splice`) — any such
///    call would desync the source map from the emitted bytes. The free
///    function `std::mem::replace` (buffer handoff) reads as `::replace(`, not
///    the method form `.replace(`, so it is correctly NOT matched.
/// 2. The navigation/text-creation merge path goes through `alloc_fmt`, and the
///    superseded `build_child_nav` heap-`String` builder is gone — this fails
///    against a tree that still assembles those lines with a per-line `String`.
#[test]
fn vapor_render_lines_use_format_sink_not_in_place_string_edits() {
    const PRODUCTION_FILES: &[&str] = &[
        "mod.rs",
        "element.rs",
        "text.rs",
        "interpolation.rs",
        "comment.rs",
        "props.rs",
    ];
    const FORBIDDEN_IN_PLACE_EDITS: &[&str] =
        &[".replace(", ".replacen(", ".replace_range(", ".splice("];

    for file in PRODUCTION_FILES {
        let prod = vapor_production_source(file);
        for needle in FORBIDDEN_IN_PLACE_EDITS {
            assert!(
                !prod.contains(needle),
                "{file}: editing already-emitted output in place (`{needle}`) is forbidden in \
                 Vapor codegen; assemble lines through `alloc_fmt` and apply via a `CodeTransform` \
                 op instead"
            );
        }
    }

    // Positive: the merge path assembles nav/text-creation lines via the
    // format-sink arena, and the old heap-`String` nav builder is removed.
    let element_rs = vapor_production_source("element.rs");
    assert!(
        element_rs.contains("alloc_fmt(format_args!"),
        "element.rs merge must assemble navigation via `out.alloc_fmt(format_args!(...))`"
    );
    assert!(
        !element_rs.contains("fn build_child_nav"),
        "the superseded `build_child_nav` heap-String navigation builder must be deleted"
    );
}

// compute_if_flags
//
// Bit-for-bit / name-for-name against official's `genIfFlags`/
// `genIfFlagNames` (`@vue/compiler-vapor`), confirmed against
// the pinned rc.5 golden for basic-interpolation.vue's own v-if/v-else
// (flags 325 for a dynamic positive + static negative + index 0).

#[test]
fn compute_if_flags_bare_if_no_else_dynamic_positive_omits_argument() {
    // Official `flags === 1`: omit the 4th arg (bare v-if, not NO_SCOPE).
    let flags = compute_if_flags(false, false, IfNegative::None, Some(0), true, false);
    assert_eq!(flags, None);
}

#[test]
fn compute_if_flags_bare_if_no_else_static_positive_emits_no_scope_only() {
    // Static positive, no negative — TRUE_NO_SCOPE only (index unused).
    let flags = compute_if_flags(true, false, IfNegative::None, Some(0), true, false);
    assert_eq!(
        flags.as_deref(),
        Some("33 /* TRUE_SINGLE_ROOT, TRUE_NO_SCOPE */")
    );
}

#[test]
fn compute_if_flags_dynamic_positive_static_negative_matches_basic_interpolation_golden() {
    // rc.5 `basic-interpolation.vue` `<p v-if>{{ count }}</p><p v-else>zero</p>`.
    let flags = compute_if_flags(
        false,
        false,
        IfNegative::Terminal(true, false),
        Some(0),
        true,
        false,
    );
    assert_eq!(
        flags.as_deref(),
        Some("325 /* TRUE_SINGLE_ROOT, FALSE_SINGLE_ROOT, FALSE_NO_SCOPE, KEYED_INDEX_0 */")
    );
}

#[test]
fn compute_if_flags_both_branches_dynamic_no_no_scope_bits() {
    let flags = compute_if_flags(
        false,
        false,
        IfNegative::Terminal(false, false),
        Some(2),
        true,
        false,
    );
    assert_eq!(
        flags.as_deref(),
        Some("773 /* TRUE_SINGLE_ROOT, FALSE_SINGLE_ROOT, KEYED_INDEX_2 */")
    );
}

#[test]
fn compute_if_flags_else_if_chain_never_gets_false_no_scope() {
    // `v-else-if` is never NO_SCOPE (`negative.type !== 14`).
    // A `v-else-if` false branch is the ELSE_IF shape (3 << 2).
    let flags = compute_if_flags(true, false, IfNegative::Chain, Some(1), true, false);
    assert_eq!(
        flags.as_deref(),
        Some("557 /* TRUE_SINGLE_ROOT, FALSE_ELSE_IF, TRUE_NO_SCOPE, KEYED_INDEX_1 */")
    );
}

#[test]
fn compute_if_flags_multi_root_branches_use_the_multi_root_shape() {
    // Official `getBlockShape`: a text-only `<template>` branch is MULTI_ROOT.
    let flags = compute_if_flags(
        false,
        true,
        IfNegative::Terminal(true, false),
        Some(0),
        true,
        false,
    );
    assert_eq!(
        flags.as_deref(),
        Some("326 /* TRUE_MULTI_ROOT, FALSE_SINGLE_ROOT, FALSE_NO_SCOPE, KEYED_INDEX_0 */")
    );
    let flags = compute_if_flags(
        true,
        false,
        IfNegative::Terminal(false, true),
        Some(0),
        true,
        false,
    );
    assert_eq!(
        flags.as_deref(),
        Some("297 /* TRUE_SINGLE_ROOT, FALSE_MULTI_ROOT, TRUE_NO_SCOPE, KEYED_INDEX_0 */")
    );
}

#[test]
fn compute_if_flags_nested_v_if_never_gets_no_scope_bits() {
    // Nested v-if (`allowNoScope` false) suppresses both NO_SCOPE bits.
    let flags = compute_if_flags(
        true,
        false,
        IfNegative::Terminal(true, false),
        Some(0),
        false,
        false,
    );
    assert_eq!(
        flags.as_deref(),
        Some("261 /* TRUE_SINGLE_ROOT, FALSE_SINGLE_ROOT, KEYED_INDEX_0 */")
    );
}

#[test]
fn compute_if_flags_production_mode_omits_comment() {
    let flags = compute_if_flags(
        false,
        false,
        IfNegative::Terminal(true, false),
        Some(0),
        true,
        true,
    );
    assert_eq!(flags.as_deref(), Some("325"));
}
