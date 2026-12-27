//! Raw template data extracted during compilation.
//!
//! These are core-native DTOs; indexed value expressions use the shared
//! `verter_type_expr` carrier. `verter_session` converts them into
//! `verter_session_query::analysis::template::TemplateAnalysisSnapshot`.

use super::template_identifiers::{
    IdentifierInventory, RawIdentifierReference, RawSlotName, TemplateScope,
};
use crate::ast::types::{AstNodeKind, ElementNode, TemplateAst};
use crate::common::Span;
use crate::template::binding::BindingType;
use crate::template::oxc::types::{OxcNodeData, OxcParsedAst};
use crate::types::NodeId;
use rustc_hash::FxHashMap;

/// Raw template data extracted during compilation.
/// `verter_session` converts this to `verter_session_query::analysis::template::TemplateAnalysisSnapshot`.
#[derive(Debug, Default)]
pub struct RawTemplateData {
    pub components: Vec<RawComponentUsage>,
    pub binding_occurrences: Vec<RawBindingOccurrence>,
    pub elements: Vec<RawElementData>,
    pub slot_definitions: Vec<RawSlotDef>,
    /// True when any template expression failed to parse — the identifier
    /// inventory in `binding_occurrences` is then incomplete (fail-open gate
    /// for usage-driven diagnostics).
    pub has_expression_errors: bool,
    /// A `<slot :name="expr">` dynamic outlet exists — the outlet set cannot
    /// be statically bounded (suppresses unused-slot diagnostics).
    pub has_dynamic_slot_outlet: bool,
    /// Static member reads on identifier roots inside template expressions
    /// (`props.title`, `$slots.header`, `$props["x"]`). Roots consumed by a
    /// member read are NOT whole-object escapes; the unused-declaration
    /// population matches these against `binding_occurrences` by root span.
    pub member_reads: Vec<RawMemberRead>,
    /// Every identifier reference of every template expression in source
    /// order, template locals and globals included.
    pub identifier_references: Vec<RawIdentifierReference>,
    /// Every place of the markup and its expressions that holds one whole name
    /// standing for one thing, in source order.
    pub names: Vec<Span>,
    /// The names of every `v-slot` parameter, in source order.
    pub slot_names: Vec<RawSlotName>,
    pub template_refs: Vec<RawTemplateRef>,
    pub event_handlers: Vec<RawEventHandler>,
    pub v_for_directives: Vec<RawVForData>,
    pub v_model_directives: Vec<RawVModelData>,
    pub if_chains: Vec<RawIfChain>,
    pub comment_directives: Vec<RawCommentDirective>,
    /// Svelte `{#snippet name(params)}` declarations (empty for Vue).
    pub snippet_definitions: Vec<RawSnippetDef>,
    /// Svelte element directives (`use:x`, `transition:fn`, `bind:prop`, …) —
    /// empty for Vue. Powers the D6 directive-keyword doc hovers.
    pub svelte_directives: Vec<RawSvelteDirective>,
    pub max_nesting_depth: u16,
}

/// A Svelte element directive attribute (`use:action`, `transition:fn`,
/// `bind:prop`, `class:name`, `style:prop`, `on:event`, `let:item`, …).
#[derive(Debug, Clone)]
pub struct RawSvelteDirective {
    /// The keyword (`use`, `transition`, `in`, `out`, `animate`, `bind`,
    /// `class`, `style`, `on`, `let`, or the unrecognised prefix verbatim).
    pub keyword: String,
    /// The local name (the part after the `:`, before any `|modifier`).
    pub local: String,
    /// The full attribute span (keyword + local + modifiers + value).
    pub span: Span,
    /// Byte offset end of the keyword (before the `:`).
    pub keyword_end: u32,
    /// The local name span.
    pub local_span: Span,
    /// The value expression span, if present.
    pub value_span: Option<Span>,
}

/// A Svelte `{#snippet name(params)}` declaration.
#[derive(Debug, Clone)]
pub struct RawSnippetDef {
    pub name: String,
    /// SFC-absolute byte span of the snippet name.
    pub name_span: Span,
    /// The `(params)` text without the parens, when present.
    pub params_text: Option<String>,
}

/// A component usage in the template.
#[derive(Debug, Clone)]
pub struct RawComponentUsage {
    pub tag_name: String,
    pub is_dynamic: bool,
    pub props: Vec<RawPropData>,
    pub has_spread: bool,
    pub slots_used: Vec<String>,
    /// Static class names from `class="foo bar"`.
    pub static_classes: Vec<String>,
    /// Whether `:class="..."` is present.
    pub has_dynamic_class: bool,
    /// Raw `:class` expression text (for dynamic class name extraction by verter_session).
    pub dynamic_class_expr: Option<String>,
    /// Framework-neutral two-way bindings passed to this component (the Svelte
    /// `bind:` family; `bind:this` and `let:` are excluded — they are not model
    /// bindings). Empty for Vue (Vue carries two-way bindings in
    /// [`RawTemplateData::v_model_directives`]).
    pub bindings: Vec<RawComponentBindingUsage>,
    /// Framework-neutral events listened on this component (the legacy Svelte
    /// `on:` directive ONLY — a plain `on*` attribute is a prop, never an
    /// event). Empty for Vue (Vue carries element/component events in
    /// [`RawTemplateData::event_handlers`]).
    pub events: Vec<RawComponentEventUsage>,
    pub span: Span,
}

/// A two-way binding passed to a child component (the Svelte `bind:` family).
///
/// Neutral by design so a future framework's binding maps here without
/// overloading Vue's `v_model_directives`. The local name is the bound member
/// (`value` in `bind:value`); modifiers are the `|modifier` list.
#[derive(Debug, Clone)]
pub struct RawComponentBindingUsage {
    /// The bound local member name (`value` in `bind:value`).
    pub name: String,
    /// The `|modifier` list, in source order.
    pub modifiers: Vec<String>,
    /// Byte span of the binding in the SFC source.
    pub span: Span,
}

/// An event listened on a child component via the legacy Svelte `on:`
/// directive.
///
/// The props/events split is SYNTACTIC at the usage site: a plain `on*`
/// attribute (`onclick`, but also `online`/`once`) is a PROP — in Svelte 5 a
/// callback handler is a prop, and the CHILD component-meta (not a usage-site
/// name guess) decides which passed props are callback events. Only the legacy
/// `on:` directive is unambiguously an event here.
///
/// Neutral by design so a future framework's component event maps here without
/// overloading Vue's element-level `event_handlers`.
#[derive(Debug, Clone)]
pub struct RawComponentEventUsage {
    /// The event name — the legacy directive local (`click` from `on:click`).
    pub name: String,
    /// The handler expression text, when present.
    pub handler_expression: Option<String>,
    /// Whether the handler is an inline arrow/function expression rather than a
    /// bare identifier reference.
    pub is_inline: bool,
    /// The `|modifier` list (legacy `on:` modifiers), in source order.
    pub modifiers: Vec<String>,
    /// Byte span of the event binding in the SFC source.
    pub span: Span,
}

/// A single prop passed to a component or element.
#[derive(Debug, Clone)]
pub struct RawPropData {
    pub name: String,
    pub is_bound: bool,
    pub expression: Option<String>,
    pub indexed_expression: Option<verter_type_expr::IndexedValueExpression>,
    pub referenced_bindings: Vec<String>,
    /// Whether all referenced bindings resolve to static (const) types.
    /// `None` = unknown (parse error, complex expression).
    pub all_bindings_static: Option<bool>,
    pub from_spread: bool,
    /// Byte span of the prop attribute in the SFC source.
    pub span: Span,
    /// Byte span of just the prop name (e.g., `bar` in `:bar="val"`).
    /// For bound props, covers the directive argument; for static props, covers
    /// the attribute name up to `=`.
    pub name_span: Span,
    /// True when this is a same-name shorthand (`:bar` with no expression,
    /// equivalent to `:bar="bar"`).
    pub is_same_name_shorthand: bool,
}

/// A script binding referenced at a specific position in the template.
#[derive(Debug, Clone)]
pub struct RawBindingOccurrence {
    pub name: String,
    pub span: Span,
    /// Whether this binding exists in the script bindings map.
    pub is_in_bindings_map: bool,
    /// Usage kind: 0=interpolation, 1=directive, 2=event, 3=component, 4=ref, 5=iterator
    pub usage_kind: u8,
}

/// A text or interpolation segment within an element's content.
#[derive(Debug, Clone)]
pub enum RawTextSegment {
    /// Literal text.
    Text { span: Span, is_entity: bool },
    /// Interpolation expression (e.g., `{{ count }}`).
    Interpolation {
        /// Full span including `{{ }}` delimiters.
        span: Span,
        /// Inner expression span (excludes `{{ }}` and whitespace).
        expression_span: Span,
    },
}

/// Raw element data for linter/analysis.
#[derive(Debug, Clone)]
pub struct RawElementData {
    pub tag: String,
    pub is_component: bool,
    pub is_self_closing: bool,
    pub has_v_if: bool,
    pub has_v_else: bool,
    pub has_v_else_if: bool,
    pub v_if_condition: Option<String>,
    pub has_v_show: bool,
    pub has_v_html: bool,
    pub has_v_text: bool,
    /// Whether this element has non-whitespace text or interpolation children.
    pub has_text_content: bool,
    /// Whether this element has non-whitespace literal text children (NOT interpolation).
    pub has_bare_text: bool,
    /// Whether this element has direct child elements (non-text, non-comment children).
    pub has_element_children: bool,
    pub nesting_depth: u16,
    pub parent_tag: Option<String>,
    /// Index of the parent element in `RawTemplateData::elements`. `None` for root elements.
    pub parent_index: Option<u32>,
    pub span: Span,
    /// Byte offset end of the opening tag only (past the `>`).
    pub tag_span_end: u32,
    /// Byte offset of the `<` in the closing tag (or same as `tag_span_end` for self-closing).
    pub content_end: u32,
    pub attributes: Vec<RawAttributeData>,
    pub directives: Vec<RawDirectiveData>,
    /// Index into `RawTemplateData::v_for_directives` if this element has v-for.
    pub v_for_idx: Option<usize>,
    /// Index into `RawTemplateData::v_model_directives` if this element has v-model.
    pub v_model_idx: Option<usize>,
    /// Ordered text + interpolation children (excludes element/comment children).
    pub text_children: Vec<RawTextSegment>,
}

/// A static or dynamic attribute on an element (non-directive).
#[derive(Debug, Clone)]
pub struct RawAttributeData {
    pub name: String,
    pub value: Option<String>,
    pub is_dynamic: bool,
    pub span: Span,
    /// Byte offset end of the attribute name.
    pub name_end: u32,
    /// Inner value span (excludes quotes). `None` for boolean attributes.
    pub value_span: Option<Span>,
}

/// A directive on an element.
#[derive(Debug, Clone)]
pub struct RawDirectiveData {
    /// Normalized directive name: `"on"`, `"bind"`, `"if"`, `"for"`, `"model"`, etc.
    pub name: String,
    /// Raw directive as written in source: `"@click"`, `":class"`, `"v-if"`, etc.
    pub raw_name: String,
    pub argument: Option<String>,
    pub modifiers: Vec<String>,
    pub expression: Option<String>,
    pub indexed_expression: Option<verter_type_expr::IndexedValueExpression>,
    pub span: Span,
    /// Byte offset end of the directive name (e.g., end of `v-show` or `@` or `:`).
    pub name_end: u32,
    /// Argument span (e.g., `click` in `@click`).
    pub arg_span: Option<Span>,
    /// Inner expression/value span (excludes quotes).
    pub expression_span: Option<Span>,
    /// Modifier spans (e.g., `stop`, `prevent` in `@click.stop.prevent`).
    pub modifier_spans: Vec<Span>,
}

/// A slot defined in this component's template.
#[derive(Debug, Clone)]
pub struct RawSlotDef {
    pub name: String,
    pub has_bindings: bool,
    /// Prop names from `:prop` bindings on the `<slot>` element.
    pub binding_names: Vec<String>,
    /// Expression text for each binding (parallel to `binding_names`).
    /// E.g. for `:item="row"`, the expression is `"row"`.
    /// For shorthand `:item`, the expression equals the arg name `"item"`.
    pub binding_expressions: Vec<String>,
    /// SFC-absolute spans of each binding's value expression (parallel to `binding_names`).
    pub binding_value_spans: Vec<Span>,
    /// Whether the `<slot>` element has fallback (default) content children.
    pub has_fallback_content: bool,
    pub span: Span,
}

/// A template ref attribute.
#[derive(Debug, Clone)]
pub struct RawTemplateRef {
    pub name: String,
    pub is_dynamic: bool,
    pub target_tag: String,
    pub span: Span,
}

/// An event handler in the template.
#[derive(Debug, Clone)]
pub struct RawEventHandler {
    pub event_name: String,
    pub handler_expression: Option<String>,
    pub is_inline: bool,
    /// The tag name of the element this handler is on.
    pub target_tag: String,
    pub span: Span,
}

/// v-for directive data.
#[derive(Debug, Clone)]
pub struct RawVForData {
    pub variable: String,
    pub index: Option<String>,
    pub iterable: String,
    pub has_key: bool,
    pub key_expression: Option<String>,
    pub key_uses_index: bool,
    pub span: Span,
}

/// v-model directive data.
#[derive(Debug, Clone)]
pub struct RawVModelData {
    pub binding_name: String,
    pub modifiers: Vec<String>,
    pub target_is_component: bool,
    pub target_tag: String,
    pub span: Span,
}

/// A v-if/v-else-if chain.
#[derive(Debug, Clone)]
pub struct RawIfChain {
    pub conditions: Vec<(String, u32, u32)>,
}

/// A comment directive (e.g., `<!-- @verter:disable no-v-html -->`).
#[derive(Debug, Clone)]
pub struct RawCommentDirective {
    pub kind: u8, // 0=disable, 1=disable-next-line, 2=enable, 3=todo, 4=fixme, 5=deprecated, 6=ignore-start, 7=ignore-end, 8=level
    pub rule_or_message: Option<String>,
    pub span: Span,
    pub affects_next_line: bool,
}

// ── Extraction ────────────────────────────────────────────────────

/// Immutable context for template data extraction.
struct ExtractCtx<'a> {
    ast: &'a TemplateAst,
    oxc_ast: &'a OxcParsedAst<'a>,
    source: &'a str,
    bindings: &'a FxHashMap<&'a str, BindingType>,
}

/// Extract raw template data from a compiled template AST.
///
/// Called after script codegen (bindings available) and after OXC expression
/// parsing, but independent of the template codegen backend (VDOM/Vapor).
pub fn extract_raw_template_data(
    ast: &TemplateAst,
    oxc_ast: &OxcParsedAst<'_>,
    source: &str,
    bindings: &FxHashMap<&str, BindingType>,
) -> RawTemplateData {
    let mut data = RawTemplateData::default();
    let mut max_depth: u16 = 0;
    let mut identifiers = IdentifierInventory::new(source);
    let ctx = ExtractCtx {
        ast,
        oxc_ast,
        source,
        bindings,
    };

    // Walk the root children, and every element's children, from an
    // explicit stack of sibling lists: elements nest without bound. Each
    // list tracks its own v-if chain (v-if starts a chain, v-else-if /
    // v-else extend it) and flushes it once its last sibling is walked.
    let root_children = ast
        .root
        .content
        .as_ref()
        .map(|content| content.children.as_slice())
        .unwrap_or(&[]);
    let mut lists = vec![SiblingWalk {
        children: root_children,
        next: 0,
        depth: 0,
        parent_tag: None,
        parent_element_index: None,
        scope: None,
        if_chain: None,
    }];
    while let Some(list) = lists.last_mut() {
        let Some(&child_id) = list.children.get(list.next) else {
            let list = lists.pop().expect("the list just read");
            if let Some(chain) = list.if_chain {
                if chain.conditions.len() > 1 {
                    data.if_chains.push(chain);
                }
            }
            continue;
        };
        list.next += 1;
        let parent_tag = list.parent_tag.clone();
        let (depth, parent_element_index) = (list.depth, list.parent_element_index);
        let scope = list.scope.clone();
        if let Some(children) = walk_node_for_extraction(
            &ctx,
            child_id,
            depth,
            parent_tag.as_deref(),
            parent_element_index,
            scope,
            &mut data,
            &mut identifiers,
            &mut max_depth,
            &mut list.if_chain,
        ) {
            lists.push(children);
        }
    }

    let identifiers = identifiers.finish();
    data.identifier_references = identifiers.references;
    data.names = identifiers.names;
    data.slot_names = identifiers.slot_names;
    data.has_expression_errors |= identifiers.incomplete;
    data.max_nesting_depth = max_depth;
    data
}

/// One sibling list of the template walk: the children, the next one to
/// walk, where they sit, the names declared around them, and their v-if
/// chain.
struct SiblingWalk<'a> {
    children: &'a [NodeId],
    next: usize,
    depth: u16,
    parent_tag: Option<std::rc::Rc<str>>,
    parent_element_index: Option<u32>,
    scope: Option<std::rc::Rc<TemplateScope>>,
    if_chain: Option<RawIfChain>,
}

/// Extract one node's data; an element with children returns their
/// sibling list, which [`extract_raw_template_data`] walks next.
#[allow(clippy::too_many_arguments)]
fn walk_node_for_extraction<'a>(
    ctx: &ExtractCtx<'a>,
    node_id: NodeId,
    depth: u16,
    parent_tag: Option<&str>,
    parent_element_index: Option<u32>,
    scope: Option<std::rc::Rc<TemplateScope>>,
    data: &mut RawTemplateData,
    identifiers: &mut IdentifierInventory<'a>,
    max_depth: &mut u16,
    current_if_chain: &mut Option<RawIfChain>,
) -> Option<SiblingWalk<'a>> {
    let node = &ctx.ast.nodes[node_id.0];
    let oxc_data = &ctx.oxc_ast.data[node_id.0];

    match &node.kind {
        AstNodeKind::Element(el) => {
            let current_depth = depth + 1;
            if current_depth > *max_depth {
                *max_depth = current_depth;
            }

            let tag_name = extract_tag_name(el, ctx.source);
            let span_start = el.tag_open.start;
            let span_end = el
                .tag_close
                .as_ref()
                .map(|tc| tc.end)
                .unwrap_or(el.tag_open.end);
            let tag_span_end = el.tag_open.end;

            let this_element_index = data.elements.len() as u32;
            extract_element_data(
                ctx.ast,
                el,
                oxc_data,
                &tag_name,
                depth,
                parent_tag,
                parent_element_index,
                span_start,
                span_end,
                tag_span_end,
                ctx.source,
                data,
            );
            handle_if_chain(el, ctx.source, span_start, span_end, current_if_chain, data);

            if el.tag_type.is_component() {
                extract_component_usage(ctx, el, oxc_data, &tag_name, span_start, span_end, data);
            }

            if el.tag_type.is_slot_outlet() {
                extract_slot_def(el, ctx.source, span_start, span_end, data);
            }

            // Static ref is in v_ref, dynamic :ref is in props as v-bind
            if el.v_ref.is_some()
                || el.prop_flag.has(crate::ast::types::PropFlags::HasRef)
                || el
                    .prop_flag
                    .has(crate::ast::types::PropFlags::HasDynamicBinding)
            {
                extract_template_ref(el, ctx.source, &tag_name, span_start, span_end, data);
            }

            if el
                .prop_flag
                .has(crate::ast::types::PropFlags::HasEventListener)
            {
                extract_event_handlers(el, ctx.source, &tag_name, span_start, span_end, data);
            }

            if let Some(ref v_for_prop) = el.v_for {
                extract_v_for(
                    el, v_for_prop, oxc_data, ctx.source, span_start, span_end, data,
                );
                if let Some(elem) = data.elements.last_mut() {
                    elem.v_for_idx = Some(data.v_for_directives.len() - 1);
                }
            }

            if el.prop_flag.has(crate::ast::types::PropFlags::HasModel) {
                extract_v_model(el, ctx.source, &tag_name, span_start, span_end, data);
                if let Some(elem) = data.elements.last_mut() {
                    elem.v_model_idx = Some(data.v_model_directives.len() - 1);
                }
            }

            extract_binding_occurrences(oxc_data, ctx.bindings, ctx.source, data);
            identifiers.names_of_tags(el);
            let children_scope = match oxc_data {
                OxcNodeData::Element(parsed) => identifiers.element(el, parsed, scope),
                _ => scope,
            };

            // The children walk next, with a v-if chain of their own.
            return el.content.as_ref().map(|content| SiblingWalk {
                children: content.children.as_slice(),
                next: 0,
                depth: current_depth,
                parent_tag: Some(std::rc::Rc::from(tag_name.as_str())),
                parent_element_index: Some(this_element_index),
                scope: children_scope,
                if_chain: None,
            });
        }
        AstNodeKind::Interpolation(_interp) => {
            flush_if_chain(current_if_chain, data);

            if let OxcNodeData::Interpolation(ref oxc_expr) = oxc_data {
                note_expression_completeness(oxc_expr, ctx.source, data);
                identifiers.interpolation(oxc_expr, scope.as_deref());
                if let Some(ref result) = oxc_expr.bindings {
                    for binding in &result.bindings {
                        if !binding.ignore {
                            data.binding_occurrences.push(RawBindingOccurrence {
                                name: binding.name.to_string(),
                                span: Span::new(
                                    binding.pos,
                                    binding.pos + binding.name.len() as u32,
                                ),
                                is_in_bindings_map: ctx.bindings.contains_key(binding.name),
                                usage_kind: 0, // interpolation
                            });
                        }
                    }
                }
            }
        }
        AstNodeKind::Comment(comment) => {
            let content_str =
                &ctx.source[comment.content_start as usize..comment.content_end as usize];
            let trimmed = content_str.trim();
            if let Some(directive) = parse_comment_directive(trimmed, comment.start, comment.end) {
                data.comment_directives.push(directive);
            }
        }
        AstNodeKind::Text(_) => {
            flush_if_chain(current_if_chain, data);
        }
    }
    None
}

/// Check whether an element has at least one text child with non-whitespace content.
/// Whitespace-only text nodes (indentation, newlines) are not considered "text content"
/// for lint purposes, matching Vue's whitespace condensation behavior.
fn has_non_whitespace_text(ast: &TemplateAst, el: &ElementNode, source: &str) -> bool {
    if !el
        .children_flag
        .has(crate::ast::types::ChildrenFlags::HasText)
    {
        return false;
    }
    let Some(ref content) = el.content else {
        return false;
    };
    for &child_id in &content.children {
        if let AstNodeKind::Text(ref text) = ast.nodes[child_id.0].kind {
            let s = text.start as usize;
            let e = text.end as usize;
            if s < e && e <= source.len() {
                let text_content = &source[s..e];
                if !text_content.trim().is_empty() {
                    return true;
                }
            }
        }
    }
    false
}

/// Extract text and interpolation children from an element's content.
fn extract_text_children(ast: &TemplateAst, el: &ElementNode) -> Vec<RawTextSegment> {
    let Some(ref content) = el.content else {
        return Vec::new();
    };
    let mut segments = Vec::new();
    for &child_id in &content.children {
        match &ast.nodes[child_id.0].kind {
            AstNodeKind::Text(text) => {
                segments.push(RawTextSegment::Text {
                    span: Span::new(text.start, text.end),
                    is_entity: text.is_entity,
                });
            }
            AstNodeKind::Interpolation(interp) => {
                segments.push(RawTextSegment::Interpolation {
                    span: Span::new(interp.start, interp.end),
                    expression_span: Span::new(interp.inner_start, interp.inner_end),
                });
            }
            _ => {} // Skip element/comment children
        }
    }
    segments
}

fn extract_tag_name(el: &ElementNode, source: &str) -> String {
    let start = el.tag_open.start as usize + 1; // skip '<'
    let end = el.tag_open.name_end as usize;
    source[start..end].to_string()
}

#[allow(clippy::too_many_arguments)]
fn extract_element_data(
    ast: &TemplateAst,
    el: &ElementNode,
    oxc_data: &OxcNodeData<'_>,
    tag_name: &str,
    depth: u16,
    parent_tag: Option<&str>,
    parent_element_index: Option<u32>,
    span_start: u32,
    span_end: u32,
    tag_span_end: u32,
    source: &str,
    data: &mut RawTemplateData,
) {
    use crate::ast::types::ElementNodeConditionKind;

    let mut attributes = Vec::new();
    let mut directives = Vec::new();

    // Extract from el.props (non-cached directives and static attributes)
    let oxc_element = match oxc_data {
        OxcNodeData::Element(element) => Some(element.as_ref()),
        _ => None,
    };
    for (prop_index, prop) in el.props.iter().enumerate() {
        let prop_end = prop_span_end(prop, source);
        if prop.is_directive {
            let raw_name = &source[prop.start as usize..prop.name_end as usize];
            let (name, normalized_raw) = normalize_directive_name(raw_name);
            let argument = prop
                .arg_start
                .zip(prop.arg_end)
                .map(|(s, e)| source[s as usize..e as usize].to_string());
            let modifiers: Vec<String> = prop
                .modifiers
                .iter()
                .map(|m| m.slice(source).to_string())
                .collect();
            let expression = prop
                .value_start
                .zip(prop.value_end)
                .map(|(s, e)| source[s as usize..e as usize].to_string());
            let expression_span = prop
                .value_start
                .zip(prop.value_end)
                .map(|(s, e)| Span::new(s, e));
            let indexed_expression = oxc_element
                .and_then(|element| element.prop(prop_index))
                .and_then(|prop| prop.exp.as_ref())
                .and_then(|parsed| {
                    parsed.expression.as_ref().map(|ast| {
                        let mut indexed = verter_semantic::analysis::type_eval_build::lower_indexed_value_expression(
                            ast,
                            expression.as_deref().unwrap_or_default(),
                        );
                        verter_semantic::analysis::type_eval_build::offset_indexed_value_expression(
                            &mut indexed,
                            parsed.offset,
                        );
                        indexed
                    })
                });
            let arg_span = prop
                .arg_start
                .zip(prop.arg_end)
                .map(|(s, e)| Span::new(s, e));
            let modifier_spans: Vec<Span> = prop.modifiers.iter().copied().collect();
            directives.push(RawDirectiveData {
                name,
                raw_name: normalized_raw,
                argument,
                modifiers,
                expression,
                indexed_expression,
                span: Span::new(prop.start, prop_end),
                name_end: prop.name_end,
                arg_span,
                expression_span,
                modifier_spans,
            });
        } else {
            let name = source[prop.start as usize..prop.name_end as usize].to_string();
            let value = prop
                .value_start
                .zip(prop.value_end)
                .map(|(s, e)| source[s as usize..e as usize].to_string());
            let value_span = prop
                .value_start
                .zip(prop.value_end)
                .map(|(s, e)| Span::new(s, e));
            attributes.push(RawAttributeData {
                name,
                value,
                is_dynamic: false,
                span: Span::new(prop.start, prop_end),
                name_end: prop.name_end,
                value_span,
            });
        }
    }

    // Extract cached directives (not in el.props)
    if let Some(ref cond) = el.v_condition {
        let expression = cond
            .prop
            .value_start
            .zip(cond.prop.value_end)
            .map(|(s, e)| source[s as usize..e as usize].to_string());
        let (name, raw_name) = match cond.kind {
            ElementNodeConditionKind::If => ("if".to_string(), "v-if".to_string()),
            ElementNodeConditionKind::ElseIf => ("else-if".to_string(), "v-else-if".to_string()),
            ElementNodeConditionKind::Else => ("else".to_string(), "v-else".to_string()),
        };
        let cond_expression_span = cond
            .prop
            .value_start
            .zip(cond.prop.value_end)
            .map(|(s, e)| Span::new(s, e));
        directives.push(RawDirectiveData {
            name,
            raw_name,
            argument: None,
            modifiers: Vec::new(),
            expression,
            indexed_expression: None,
            span: Span::new(cond.prop.start, prop_span_end(&cond.prop, source)),
            name_end: cond.prop.name_end,
            arg_span: None,
            expression_span: cond_expression_span,
            modifier_spans: Vec::new(),
        });
    }

    if let Some(ref v_for) = el.v_for {
        let expression = v_for
            .value_start
            .zip(v_for.value_end)
            .map(|(s, e)| source[s as usize..e as usize].to_string());
        let vfor_expression_span = v_for
            .value_start
            .zip(v_for.value_end)
            .map(|(s, e)| Span::new(s, e));
        directives.push(RawDirectiveData {
            name: "for".to_string(),
            raw_name: "v-for".to_string(),
            argument: None,
            modifiers: Vec::new(),
            expression,
            indexed_expression: None,
            span: Span::new(v_for.start, prop_span_end(v_for, source)),
            name_end: v_for.name_end,
            arg_span: None,
            expression_span: vfor_expression_span,
            modifier_spans: Vec::new(),
        });
    }

    if let Some(ref v_slot) = el.v_slot {
        let raw_name_str = &source[v_slot.start as usize..v_slot.name_end as usize];
        let argument = v_slot
            .arg_start
            .zip(v_slot.arg_end)
            .map(|(s, e)| source[s as usize..e as usize].to_string());
        let expression = v_slot
            .value_start
            .zip(v_slot.value_end)
            .map(|(s, e)| source[s as usize..e as usize].to_string());
        let slot_arg_span = v_slot
            .arg_start
            .zip(v_slot.arg_end)
            .map(|(s, e)| Span::new(s, e));
        let slot_expression_span = v_slot
            .value_start
            .zip(v_slot.value_end)
            .map(|(s, e)| Span::new(s, e));
        directives.push(RawDirectiveData {
            name: "slot".to_string(),
            raw_name: raw_name_str.to_string(),
            argument,
            modifiers: Vec::new(),
            expression,
            indexed_expression: None,
            span: Span::new(v_slot.start, prop_span_end(v_slot, source)),
            name_end: v_slot.name_end,
            arg_span: slot_arg_span,
            expression_span: slot_expression_span,
            modifier_spans: Vec::new(),
        });
    }

    if let Some(ref v_once) = el.v_once {
        directives.push(RawDirectiveData {
            name: "once".to_string(),
            raw_name: "v-once".to_string(),
            argument: None,
            modifiers: Vec::new(),
            expression: None,
            indexed_expression: None,
            span: Span::new(v_once.start, prop_span_end(v_once, source)),
            name_end: v_once.name_end,
            arg_span: None,
            expression_span: None,
            modifier_spans: Vec::new(),
        });
    }

    if let Some(ref v_ref) = el.v_ref {
        // Static ref="x" — treated as attribute
        let value = v_ref
            .value_start
            .zip(v_ref.value_end)
            .map(|(s, e)| source[s as usize..e as usize].to_string());
        let ref_value_span = v_ref
            .value_start
            .zip(v_ref.value_end)
            .map(|(s, e)| Span::new(s, e));
        attributes.push(RawAttributeData {
            name: "ref".to_string(),
            value,
            is_dynamic: false,
            span: Span::new(v_ref.start, prop_span_end(v_ref, source)),
            name_end: v_ref.name_end,
            value_span: ref_value_span,
        });
    }

    // Compute content_end and text_children
    let content_end = el.content.as_ref().map_or(tag_span_end, |c| c.end);
    let text_children = extract_text_children(ast, el);

    data.elements.push(RawElementData {
        tag: tag_name.to_string(),
        is_component: el.tag_type.is_component(),
        is_self_closing: el.is_self_closing,
        has_v_if: el
            .v_condition
            .as_ref()
            .is_some_and(|c| c.kind == ElementNodeConditionKind::If),
        has_v_else: el
            .v_condition
            .as_ref()
            .is_some_and(|c| c.kind == ElementNodeConditionKind::Else),
        has_v_else_if: el
            .v_condition
            .as_ref()
            .is_some_and(|c| c.kind == ElementNodeConditionKind::ElseIf),
        v_if_condition: el.v_condition.as_ref().and_then(|c| {
            if c.kind == ElementNodeConditionKind::Else {
                return None;
            }
            c.prop
                .value_start
                .zip(c.prop.value_end)
                .and_then(|(s, e)| source.get(s as usize..e as usize))
                .map(|s| s.to_string())
        }),
        has_v_show: el.prop_flag.has(crate::ast::types::PropFlags::HasShow),
        has_v_html: el.prop_flag.has(crate::ast::types::PropFlags::HasVHtml),
        has_v_text: el.prop_flag.has(crate::ast::types::PropFlags::HasVText),
        has_bare_text: has_non_whitespace_text(ast, el, source),
        has_text_content: has_non_whitespace_text(ast, el, source)
            || el
                .children_flag
                .has(crate::ast::types::ChildrenFlags::HasInterpolation),
        has_element_children: el
            .children_flag
            .has(crate::ast::types::ChildrenFlags::HasElement),
        nesting_depth: depth,
        parent_tag: parent_tag.map(|s| s.to_string()),
        parent_index: parent_element_index,
        span: Span::new(span_start, span_end),
        tag_span_end,
        content_end,
        attributes,
        directives,
        v_for_idx: None,
        v_model_idx: None,
        text_children,
    });
}

/// Compute the end position of a prop span.
fn prop_span_end(prop: &crate::types::NodeProp, source: &str) -> u32 {
    // value_end is "before the closing quote", so +1 for the quote itself
    if let Some(ve) = prop.value_end {
        // Check if there's a quote character after value_end
        let ve_usize = ve as usize;
        if ve_usize < source.len() {
            let next = source.as_bytes()[ve_usize];
            if next == b'"' || next == b'\'' {
                return ve + 1;
            }
        }
        return ve;
    }
    let mut end = prop.name_end;
    if let Some(ae) = prop.arg_end {
        end = end.max(ae);
    }
    for m in &prop.modifiers {
        end = end.max(m.end);
    }
    end
}

/// Normalize a directive raw name to (canonical_name, raw_name_for_display).
fn normalize_directive_name(raw: &str) -> (String, String) {
    match raw {
        "@" => ("on".to_string(), "@".to_string()),
        ":" => ("bind".to_string(), ":".to_string()),
        "#" => ("slot".to_string(), "#".to_string()),
        _ if raw.starts_with("v-") => {
            let name = raw[2..].to_string();
            (name, raw.to_string())
        }
        _ => (raw.to_string(), raw.to_string()),
    }
}

fn handle_if_chain(
    el: &ElementNode,
    source: &str,
    span_start: u32,
    span_end: u32,
    current_if_chain: &mut Option<RawIfChain>,
    data: &mut RawTemplateData,
) {
    use crate::ast::types::ElementNodeConditionKind;

    match &el.v_condition {
        Some(cond) => match cond.kind {
            ElementNodeConditionKind::If => {
                // Flush previous chain
                flush_if_chain(current_if_chain, data);
                // Start new chain
                let expr = cond
                    .prop
                    .value_start
                    .zip(cond.prop.value_end)
                    .map(|(s, e)| source[s as usize..e as usize].to_string())
                    .unwrap_or_default();
                *current_if_chain = Some(RawIfChain {
                    conditions: vec![(expr, span_start, span_end)],
                });
            }
            ElementNodeConditionKind::ElseIf => {
                let expr = cond
                    .prop
                    .value_start
                    .zip(cond.prop.value_end)
                    .map(|(s, e)| source[s as usize..e as usize].to_string())
                    .unwrap_or_default();
                if let Some(ref mut chain) = current_if_chain {
                    chain.conditions.push((expr, span_start, span_end));
                }
            }
            ElementNodeConditionKind::Else => {
                if let Some(ref mut chain) = current_if_chain {
                    chain
                        .conditions
                        .push(("".to_string(), span_start, span_end));
                }
                // v-else ends the chain
                flush_if_chain(current_if_chain, data);
            }
        },
        None => {
            // Non-conditional elements break the if-chain
            flush_if_chain(current_if_chain, data);
        }
    }
}

fn flush_if_chain(current_if_chain: &mut Option<RawIfChain>, data: &mut RawTemplateData) {
    if let Some(chain) = current_if_chain.take() {
        if chain.conditions.len() > 1 {
            data.if_chains.push(chain);
        }
    }
}

fn extract_component_usage(
    ctx: &ExtractCtx<'_>,
    el: &ElementNode,
    oxc_data: &OxcNodeData<'_>,
    tag_name: &str,
    span_start: u32,
    span_end: u32,
    data: &mut RawTemplateData,
) {
    let source = ctx.source;
    let bindings = ctx.bindings;
    let is_dynamic = tag_name == "component";
    let has_spread = el.has_spread();

    let mut props = Vec::new();
    let mut slots_used = Vec::new();

    let oxc_el = match oxc_data {
        OxcNodeData::Element(ref el) => Some(el.as_ref()),
        _ => None,
    };

    for (i, prop) in el.props.iter().enumerate() {
        let base = &source[prop.start as usize..prop.name_end as usize];
        let arg = prop
            .arg_start
            .zip(prop.arg_end)
            .map(|(s, e)| &source[s as usize..e as usize]);

        if prop.is_directive {
            // Skip structural directives (v-if, v-else, v-else-if, v-for are cached, not in props,
            // but v-slot/# may still be here)
            match base {
                "v-if" | "v-else-if" | "v-else" | "v-for" => continue,
                "v-slot" | "#" => {
                    let slot_name = arg.unwrap_or("default");
                    let slot_name = if slot_name.is_empty() {
                        "default".to_string()
                    } else {
                        slot_name.to_string()
                    };
                    if !slots_used.contains(&slot_name) {
                        slots_used.push(slot_name);
                    }
                    continue;
                }
                "@" | "v-on" => continue, // Event handlers — skip
                ":" | "v-bind" => {
                    // Check for key (skip), ref (skip), spread (skip)
                    match arg {
                        Some("key") => continue,
                        Some("ref") => continue, // :ref is not a prop — it's a template ref
                        None => continue,        // v-bind spread — already captured by has_spread
                        _ => {}                  // Regular bound prop — fall through
                    }
                }
                _ => continue, // Other directives (v-model, v-show, etc.) — skip
            }
        } else {
            // Non-directive attribute — skip "key" (static key)
            if base == "key" {
                continue;
            }
        }

        // At this point we have either:
        // - A non-directive attribute (base = prop name)
        // - A v-bind/:  directive with an arg (the prop name is in arg)
        let is_bound = prop.is_directive;
        let actual_name = if is_bound {
            arg.unwrap_or(base).to_string()
        } else {
            base.to_string()
        };

        let expression = prop
            .value_start
            .zip(prop.value_end)
            .map(|(s, e)| source[s as usize..e as usize].to_string());
        let indexed_expression = oxc_el
            .and_then(|element| element.prop(i))
            .and_then(|prop| prop.exp.as_ref())
            .and_then(|parsed| {
                parsed.expression.as_ref().map(|ast| {
                    let mut indexed =
                        verter_semantic::analysis::type_eval_build::lower_indexed_value_expression(
                            ast,
                            expression.as_deref().unwrap_or_default(),
                        );
                    verter_semantic::analysis::type_eval_build::offset_indexed_value_expression(
                        &mut indexed,
                        parsed.offset,
                    );
                    indexed
                })
            });

        // Extract referenced bindings from OXC data
        let mut referenced = Vec::new();
        let mut all_static = if is_bound { Some(true) } else { None };

        if is_bound {
            if let Some(oxc_prop) = oxc_el.and_then(|el| el.prop(i)) {
                if let Some(ref exp) = oxc_prop.exp {
                    if let Some(ref result) = exp.bindings {
                        for b in &result.bindings {
                            if !b.ignore {
                                referenced.push(b.name.to_string());
                                if let Some(ref mut is_static) = all_static {
                                    let bt = bindings.get(b.name);
                                    let binding_is_static = bt.is_some_and(|bt| {
                                        matches!(
                                            bt.reactivity_level(),
                                            crate::template::binding::ReactivityLevel::Static
                                        )
                                    });
                                    if !binding_is_static {
                                        *is_static = false;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Compute the full span of this prop attribute.
        // span_start = prop.start (the beginning of the attribute name or directive prefix)
        // span_end = past the closing quote of the value, or name_end if no value
        let prop_span_end = prop
            .value_end
            .map(|ve| ve + 1) // +1 to skip past the closing quote
            .unwrap_or(prop.name_end);

        // Compute name_span: for bound props use the directive argument span,
        // for static props use start..name_end (the attribute name before `=`).
        let name_span = if is_bound {
            prop.arg_start
                .zip(prop.arg_end)
                .map(|(s, e)| Span::new(s, e))
                .unwrap_or(Span::new(prop.start, prop.name_end))
        } else {
            Span::new(prop.start, prop.name_end)
        };

        // Same-name shorthand: `:bar` with no expression (spread props are handled separately)
        let is_same_name_shorthand = is_bound && expression.is_none();

        props.push(RawPropData {
            name: actual_name,
            is_bound,
            expression,
            indexed_expression,
            referenced_bindings: referenced,
            all_bindings_static: all_static,
            from_spread: false,
            span: Span::new(prop.start, prop_span_end),
            name_span,
            is_same_name_shorthand,
        });
    }

    // Add a spread prop entry if v-bind spread exists
    if has_spread {
        props.push(RawPropData {
            name: String::new(),
            is_bound: true,
            expression: None,
            indexed_expression: None,
            referenced_bindings: Vec::new(),
            all_bindings_static: None,
            from_spread: true,
            span: Span::new(0, 0),
            name_span: Span::new(0, 0),
            is_same_name_shorthand: false,
        });
    }

    // Extract static classes, dynamic class flag, and dynamic class expression from attributes
    let mut static_classes = Vec::new();
    let mut has_dynamic_class = false;
    let mut dynamic_class_expr: Option<String> = None;
    for prop in el.props.iter() {
        let base = &source[prop.start as usize..prop.name_end as usize];
        let arg = prop
            .arg_start
            .zip(prop.arg_end)
            .map(|(s, e)| &source[s as usize..e as usize]);
        if !prop.is_directive && base == "class" {
            // Static class attribute: class="foo bar"
            if let Some((vs, ve)) = prop.value_start.zip(prop.value_end) {
                let value = &source[vs as usize..ve as usize];
                for cls in value.split_whitespace() {
                    if !cls.is_empty() {
                        static_classes.push(cls.to_string());
                    }
                }
            }
        } else if prop.is_directive {
            // Check for :class or v-bind:class
            let is_class_binding = if base == ":" || base == "v-bind" {
                arg == Some("class")
            } else {
                base == ":class"
            };
            if is_class_binding {
                has_dynamic_class = true;
                // Store the expression value for dynamic class name extraction
                if let Some((vs, ve)) = prop.value_start.zip(prop.value_end) {
                    dynamic_class_expr = Some(source[vs as usize..ve as usize].to_string());
                }
            }
        }
    }

    data.components.push(RawComponentUsage {
        tag_name: tag_name.to_string(),
        is_dynamic,
        props,
        has_spread,
        slots_used,
        static_classes,
        has_dynamic_class,
        dynamic_class_expr,
        // Vue carries two-way bindings / events in `v_model_directives` /
        // `event_handlers`; the neutral per-usage fields stay empty for Vue.
        bindings: Vec::new(),
        events: Vec::new(),
        span: Span::new(span_start, span_end),
    });
}

fn extract_slot_def(
    el: &ElementNode,
    source: &str,
    span_start: u32,
    span_end: u32,
    data: &mut RawTemplateData,
) {
    // Find the "name" attribute on the <slot> element
    let mut name = "default".to_string();
    let mut has_dynamic_name = false;
    let mut has_bindings = false;
    let mut binding_names = Vec::new();
    let mut binding_expressions = Vec::new();
    let mut binding_value_spans = Vec::new();

    for prop in &el.props {
        if prop.is_directive {
            let base = &source[prop.start as usize..prop.name_end as usize];
            // Slot bindings: v-bind / : with an arg (scoped slots pass data via v-bind)
            if base == ":" || base == "v-bind" {
                // `<slot :[key]="v">` — a DYNAMIC directive ARGUMENT: the
                // bound attribute name is not statically known (it can be
                // `name` at runtime), so the outlet inventory cannot be
                // bounded. Flag it fail-open for unused-slot population;
                // the definition itself is still extracted as before.
                if prop.is_dynamic == Some(true) {
                    data.has_dynamic_slot_outlet = true;
                }
                let arg = prop
                    .arg_start
                    .zip(prop.arg_end)
                    .map(|(s, e)| &source[s as usize..e as usize]);
                if let Some(arg_name) = arg {
                    if arg_name == "name" && prop.is_dynamic != Some(true) {
                        has_dynamic_name = true;
                        continue;
                    }
                    has_bindings = true;
                    binding_names.push(arg_name.to_string());
                    // Capture expression text and span
                    if let Some((vs, ve)) = prop.value_start.zip(prop.value_end) {
                        binding_expressions.push(source[vs as usize..ve as usize].to_string());
                        binding_value_spans.push(Span::new(vs, ve));
                    } else {
                        // Shorthand: :item → expression is the arg name itself
                        let (as_, ae) = (prop.arg_start.unwrap(), prop.arg_end.unwrap());
                        binding_expressions.push(arg_name.to_string());
                        binding_value_spans.push(Span::new(as_, ae));
                    }
                }
            }
        } else {
            let attr_name = &source[prop.start as usize..prop.name_end as usize];
            if attr_name == "name" {
                if let Some((s, e)) = prop.value_start.zip(prop.value_end) {
                    name = source[s as usize..e as usize].to_string();
                }
            }
        }
    }

    if has_dynamic_name {
        // `<slot :name="expr">` — the outlet set is not statically bounded;
        // unused-slot diagnostics must fail open.
        data.has_dynamic_slot_outlet = true;
        return;
    }

    let has_fallback_content = el
        .content
        .as_ref()
        .map(|c| !c.children.is_empty())
        .unwrap_or(false);

    data.slot_definitions.push(RawSlotDef {
        name,
        has_bindings,
        binding_names,
        binding_expressions,
        binding_value_spans,
        has_fallback_content,
        span: Span::new(span_start, span_end),
    });
}

fn extract_template_ref(
    el: &ElementNode,
    source: &str,
    tag_name: &str,
    span_start: u32,
    span_end: u32,
    data: &mut RawTemplateData,
) {
    // Static ref="foo" is cached in el.v_ref (taken out of props by the parser).
    if let Some(ref v_ref) = el.v_ref {
        let name = v_ref
            .value_start
            .zip(v_ref.value_end)
            .map(|(s, e)| source[s as usize..e as usize].to_string())
            .unwrap_or_default();
        data.template_refs.push(RawTemplateRef {
            name,
            is_dynamic: false,
            target_tag: tag_name.to_string(),
            span: Span::new(span_start, span_end),
        });
        return;
    }

    // Dynamic :ref="expr" or v-bind:ref="expr" — stored as a directive prop
    // where the base name is ":" or "v-bind" and the arg is "ref".
    for prop in &el.props {
        if !prop.is_directive {
            continue;
        }
        let base = &source[prop.start as usize..prop.name_end as usize];
        if base != ":" && base != "v-bind" {
            continue;
        }
        if let (Some(arg_s), Some(arg_e)) = (prop.arg_start, prop.arg_end) {
            let arg = &source[arg_s as usize..arg_e as usize];
            if arg == "ref" {
                let name = prop
                    .value_start
                    .zip(prop.value_end)
                    .map(|(s, e)| source[s as usize..e as usize].to_string())
                    .unwrap_or_default();
                data.template_refs.push(RawTemplateRef {
                    name,
                    is_dynamic: true,
                    target_tag: tag_name.to_string(),
                    span: Span::new(span_start, span_end),
                });
                return;
            }
        }
    }
}

fn extract_event_handlers(
    el: &ElementNode,
    source: &str,
    tag_name: &str,
    span_start: u32,
    span_end: u32,
    data: &mut RawTemplateData,
) {
    for prop in &el.props {
        if !prop.is_directive {
            continue;
        }
        let base = &source[prop.start as usize..prop.name_end as usize];
        // Event handlers are directives with base "@" or "v-on" and an arg.
        if base != "@" && base != "v-on" {
            continue;
        }
        // The event name is in arg_start..arg_end (e.g., "click" for @click).
        let event_name = if let (Some(arg_s), Some(arg_e)) = (prop.arg_start, prop.arg_end) {
            &source[arg_s as usize..arg_e as usize]
        } else {
            continue; // v-on without arg is a spread, not an event handler
        };

        let handler_expr = prop
            .value_start
            .zip(prop.value_end)
            .map(|(s, e)| source[s as usize..e as usize].to_string());

        let is_inline = handler_expr.as_ref().is_some_and(|e| !is_simple_handler(e));

        data.event_handlers.push(RawEventHandler {
            event_name: event_name.to_string(),
            handler_expression: handler_expr,
            is_inline,
            target_tag: tag_name.to_string(),
            span: Span::new(span_start, span_end),
        });
    }
}

/// Check if a handler expression is a simple reference (not inline).
fn is_simple_handler(expr: &str) -> bool {
    let trimmed = expr.trim();
    // Simple: single identifier, or member expression (foo.bar, foo?.bar)
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'$' || b == b'?')
        && !trimmed.is_empty()
}

fn extract_v_for(
    el: &ElementNode,
    v_for_prop: &crate::types::NodeProp,
    oxc_data: &OxcNodeData<'_>,
    source: &str,
    span_start: u32,
    span_end: u32,
    data: &mut RawTemplateData,
) {
    let oxc_el = match oxc_data {
        OxcNodeData::Element(ref el) => Some(el.as_ref()),
        _ => None,
    };

    // Parse the v-for expression
    let mut variable = String::new();
    let mut index = None;
    let mut iterable = String::new();

    if let Some(oxc_el) = oxc_el {
        if let Some(ref vfor) = oxc_el.v_for {
            // Extract locals (variable, index)
            for (i, local) in vfor.parsed.locals.iter().enumerate() {
                let local_str = local.slice(source);
                if i == 0 {
                    variable = local_str.to_string();
                } else if i == 1 {
                    index = Some(local_str.to_string());
                }
            }
            // First reference is typically the iterable
            if let Some(reference) = vfor.parsed.references.first() {
                iterable = reference.slice(source).to_string();
            }
            // Fallback: literal iterables (arrays, objects, `as const`) have no
            // identifier references. Extract the full iterable text from source.
            if iterable.is_empty() {
                if let Some(ve) = v_for_prop.value_end {
                    let right_start = vfor.parsed.result.right_offset as usize;
                    let right_end = ve as usize;
                    if right_start < right_end && right_end <= source.len() {
                        iterable = source[right_start..right_end].trim().to_string();
                    }
                }
            }
        }
    }

    // Fallback: parse from raw value
    if variable.is_empty() {
        if let Some((s, e)) = v_for_prop.value_start.zip(v_for_prop.value_end) {
            let raw = &source[s as usize..e as usize];
            // Simple parse: "item in items" or "(item, index) in items"
            if let Some(in_pos) = raw.find(" in ").or_else(|| raw.find(" of ")) {
                let left = raw[..in_pos].trim();
                iterable = raw[in_pos + 4..].trim().to_string();
                let left = left.trim_start_matches('(').trim_end_matches(')');
                let mut parts = left.split(',');
                if let Some(v) = parts.next() {
                    variable = v.trim().to_string();
                }
                if let Some(i) = parts.next() {
                    index = Some(i.trim().to_string());
                }
            }
        }
    }

    // Check for :key
    let has_key = el
        .prop_flag
        .has(crate::ast::types::PropFlags::HasDynamicKey);
    let mut key_expression = None;
    let mut key_uses_index = false;

    if has_key {
        for prop in &el.props {
            if !prop.is_directive {
                continue;
            }
            let base = &source[prop.start as usize..prop.name_end as usize];
            if base != ":" && base != "v-bind" {
                continue;
            }
            let arg = prop
                .arg_start
                .zip(prop.arg_end)
                .map(|(s, e)| &source[s as usize..e as usize]);
            if arg == Some("key") {
                if let Some((s, e)) = prop.value_start.zip(prop.value_end) {
                    let kexpr = source[s as usize..e as usize].to_string();
                    if let Some(ref idx) = index {
                        key_uses_index = kexpr.contains(idx.as_str());
                    }
                    key_expression = Some(kexpr);
                }
                break;
            }
        }
    }

    data.v_for_directives.push(RawVForData {
        variable,
        index,
        iterable,
        has_key,
        key_expression,
        key_uses_index,
        span: Span::new(span_start, span_end),
    });
}

fn extract_v_model(
    el: &ElementNode,
    source: &str,
    tag_name: &str,
    span_start: u32,
    span_end: u32,
    data: &mut RawTemplateData,
) {
    for prop in &el.props {
        if !prop.is_directive {
            continue;
        }
        let base = &source[prop.start as usize..prop.name_end as usize];
        if base != "v-model" {
            continue;
        }
        // Custom model name is in the arg (e.g., v-model:title → arg="title")
        let binding_name = prop
            .arg_start
            .zip(prop.arg_end)
            .map(|(s, e)| source[s as usize..e as usize].to_string())
            .unwrap_or_else(|| "modelValue".to_string());

        let modifiers: Vec<String> = prop
            .modifiers
            .iter()
            .map(|m| m.slice(source).to_string())
            .collect();

        data.v_model_directives.push(RawVModelData {
            binding_name,
            modifiers,
            target_is_component: el.tag_type.is_component(),
            target_tag: tag_name.to_string(),
            span: Span::new(span_start, span_end),
        });
        break; // Only one v-model per element
    }
}

/// A static member read on an identifier root inside a template expression.
#[derive(Debug, Clone)]
pub struct RawMemberRead {
    /// The root identifier (`props` in `props.title`).
    pub root: String,
    /// The literal member name (`title` in `props.title` / `props["title"]`).
    pub member: String,
    /// File-absolute span of the ROOT identifier — matches the corresponding
    /// `RawBindingOccurrence.span` for the same reference.
    pub root_span: Span,
}

/// Record whether a parsed template expression is complete. Any expression
/// with parse errors makes the identifier inventory unreliable — consumers
/// that PROVE non-usage (unused-declaration diagnostics) must fail open.
/// Also harvests static member reads for the unused-declaration population.
fn note_expression_completeness(
    exp: &crate::template::oxc::types::OxcParsedExpression<'_>,
    source: &str,
    data: &mut RawTemplateData,
) {
    if exp.errors.is_some() || exp.bindings.as_ref().is_some_and(|b| b.has_errors) {
        data.has_expression_errors = true;
    }
    if let Some(ref expression) = exp.expression {
        let mut collector = MemberReadCollector {
            offset: exp.offset,
            out: &mut data.member_reads,
        };
        use oxc_ast_visit::Visit;
        // The expression's spans are relative to its slice at `exp.offset`.
        let span = oxc_span::GetSpan::span(expression);
        let in_source = oxc_span::Span::new(exp.offset + span.start, exp.offset + span.end);
        // A walk refused its stack reads nothing: the facts are incomplete,
        // and the operation around them is refused with the refusal.
        if verter_parser::oxc_parse::leased_span_walk(source, in_source, || {
            collector.visit_expression(expression)
        })
        .is_err()
        {
            data.has_expression_errors = true;
        }
    }
}

struct MemberReadCollector<'out> {
    offset: u32,
    out: &'out mut Vec<RawMemberRead>,
}

impl<'a> oxc_ast_visit::Visit<'a> for MemberReadCollector<'_> {
    fn visit_static_member_expression(
        &mut self,
        member: &oxc_ast::ast::StaticMemberExpression<'a>,
    ) {
        if let oxc_ast::ast::Expression::Identifier(object) = &member.object {
            self.out.push(RawMemberRead {
                root: object.name.to_string(),
                member: member.property.name.to_string(),
                root_span: Span::new(
                    object.span.start + self.offset,
                    object.span.end + self.offset,
                ),
            });
        }
        oxc_ast_visit::walk::walk_static_member_expression(self, member);
    }

    fn visit_computed_member_expression(
        &mut self,
        member: &oxc_ast::ast::ComputedMemberExpression<'a>,
    ) {
        if let (
            oxc_ast::ast::Expression::Identifier(object),
            oxc_ast::ast::Expression::StringLiteral(literal),
        ) = (&member.object, &member.expression)
        {
            self.out.push(RawMemberRead {
                root: object.name.to_string(),
                member: literal.value.to_string(),
                root_span: Span::new(
                    object.span.start + self.offset,
                    object.span.end + self.offset,
                ),
            });
        }
        oxc_ast_visit::walk::walk_computed_member_expression(self, member);
    }
}

fn extract_binding_occurrences(
    oxc_data: &OxcNodeData<'_>,
    bindings: &FxHashMap<&str, BindingType>,
    source: &str,
    data: &mut RawTemplateData,
) {
    let oxc_el = match oxc_data {
        OxcNodeData::Element(ref el) => el.as_ref(),
        _ => return,
    };

    // Extract from directive value expressions
    for oxc_prop in &oxc_el.props {
        for exp in [oxc_prop.exp.as_ref(), oxc_prop.arg.as_ref()]
            .into_iter()
            .flatten()
        {
            note_expression_completeness(exp, source, data);
            if let Some(ref result) = exp.bindings {
                for b in &result.bindings {
                    if !b.ignore {
                        data.binding_occurrences.push(RawBindingOccurrence {
                            name: b.name.to_string(),
                            span: Span::new(b.pos, b.pos + b.name.len() as u32),
                            is_in_bindings_map: bindings.contains_key(b.name),
                            usage_kind: 1, // directive value
                        });
                    }
                }
            }
        }
    }

    // Extract from v-if condition
    if let Some(ref cond) = oxc_el.condition {
        note_expression_completeness(cond, source, data);
        if let Some(ref result) = cond.bindings {
            for b in &result.bindings {
                if !b.ignore {
                    data.binding_occurrences.push(RawBindingOccurrence {
                        name: b.name.to_string(),
                        span: Span::new(b.pos, b.pos + b.name.len() as u32),
                        is_in_bindings_map: bindings.contains_key(b.name),
                        usage_kind: 1, // directive value
                    });
                }
            }
        }
    }

    // Extract from the v-for iterable (external references only — locals are
    // the iteration variables). Usage kind 5 = iterator.
    if let Some(ref vfor) = oxc_el.v_for {
        if vfor.parsed.result.has_left_errors() || vfor.parsed.result.has_right_errors() {
            data.has_expression_errors = true;
        }
        if let Some(ref right) = vfor.parsed.result.right {
            // v-for expression spans are already file-relative
            // (`parse_vfor_sliced` adjusts them) — no extra offset.
            let mut collector = MemberReadCollector {
                offset: 0,
                out: &mut data.member_reads,
            };
            use oxc_ast_visit::Visit;
            // A walk refused its stack reads nothing: the facts are
            // incomplete, and the operation around them is refused with the
            // refusal.
            if verter_parser::oxc_parse::leased_span_walk(
                source,
                oxc_span::GetSpan::span(right),
                || collector.visit_expression(right),
            )
            .is_err()
            {
                data.has_expression_errors = true;
            }
        }
        for reference in &vfor.parsed.references {
            let name = reference.slice(source);
            if name.is_empty() {
                continue;
            }
            data.binding_occurrences.push(RawBindingOccurrence {
                name: name.to_string(),
                span: Span::new(reference.start, reference.end),
                is_in_bindings_map: bindings.contains_key(name),
                usage_kind: 5, // iterator
            });
        }
    }

    // Extract from a dynamic v-slot name (`#[expr]` computes in the outer scope).
    if let Some(ref v_slot) = oxc_el.v_slot {
        if let Some(ref dynamic_name) = v_slot.dynamic_name {
            note_expression_completeness(dynamic_name, source, data);
            if let Some(ref result) = dynamic_name.bindings {
                for b in &result.bindings {
                    if !b.ignore {
                        data.binding_occurrences.push(RawBindingOccurrence {
                            name: b.name.to_string(),
                            span: Span::new(b.pos, b.pos + b.name.len() as u32),
                            is_in_bindings_map: bindings.contains_key(b.name),
                            usage_kind: 1, // directive value
                        });
                    }
                }
            }
        }
    }
}

fn parse_comment_directive(content: &str, start: u32, end: u32) -> Option<RawCommentDirective> {
    let trimmed = content.trim();

    let (prefix, rest) = {
        let r = trimmed.strip_prefix("@verter:")?;
        ("@verter:", r)
    };
    let _ = prefix;

    let rest = rest.trim();
    let (kind, affects_next_line, rule_or_message) =
        if let Some(r) = rest.strip_prefix("disable-next-line") {
            (1, true, Some(r.trim().to_string()))
        } else if let Some(r) = rest.strip_prefix("disable") {
            (0, false, Some(r.trim().to_string()))
        } else if let Some(r) = rest.strip_prefix("enable") {
            (2, false, Some(r.trim().to_string()))
        } else if let Some(r) = rest.strip_prefix("todo") {
            (3, false, Some(r.trim().to_string()))
        } else if let Some(r) = rest.strip_prefix("fixme") {
            (4, false, Some(r.trim().to_string()))
        } else if let Some(r) = rest.strip_prefix("deprecated") {
            (5, false, Some(r.trim().to_string()))
        } else if rest.starts_with("ignore-start") {
            (6, false, None)
        } else if rest.starts_with("ignore-end") {
            (7, false, None)
        } else {
            let r = rest.strip_prefix("level")?;
            // @verter:level(warn) or @verter:level(error) or @verter:level(off)
            // Extract the argument inside parens, e.g. "level(warn)" → "warn"
            let arg = r.trim();
            let arg = arg.strip_prefix('(').and_then(|s| s.strip_suffix(')'));
            let msg = arg.map(str::trim).map(|s| s.to_string());
            (8, false, msg)
        };

    let rule_or_message = rule_or_message.and_then(|s| {
        let s = s.trim();
        if s.is_empty() {
            None
        } else {
            Some(s.to_string())
        }
    });

    Some(RawCommentDirective {
        kind,
        rule_or_message,
        span: Span::new(start, end),
        affects_next_line,
    })
}

#[cfg(test)]
#[path = "template_data_tests.rs"]
mod template_data_tests;
