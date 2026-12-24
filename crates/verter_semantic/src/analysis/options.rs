//! Options API extraction for `verter_semantic::analysis`.
//!
//! Extracts structured information from default-exported options objects,
//! including local bindings and Vue's imported `defineComponent` factory.

use oxc_ast::ast::*;
use oxc_ast::Comment;
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};
use verter_span::Span;
use verter_type_expr::DeclBindingKey;

use crate::analysis::macros::{
    default_value_source_text, extract_jsdoc_for, resolve_runtime_constructor_array,
    resolve_runtime_constructor_identifier,
};
use crate::analysis::root_binding_index::{BindingResolution, RootBindingIndex, StartScope};
use verter_session_query::analysis::types::{
    AnalyzedEmitField, AnalyzedOptionsApi, AnalyzedOptionsComponent, AnalyzedOptionsField,
    AnalyzedOptionsProp,
};

#[cfg(test)]
#[path = "options_tests.rs"]
mod options_tests;

/// Try to extract Options API analysis from an `export default` expression.
///
/// Handles:
/// - `export default { ... }` (bare object)
/// - `export default defineComponent({ ... })` (including import aliases)
/// - `export default opts` (a local initializer, including alias chains)
///
/// `import_sources` maps local binding names to their import source strings.
///
/// Returns `None` if the expression is not an options object.
pub(crate) fn try_extract_options_from_expression<'a>(
    expr: &Expression<'a>,
    source: &str,
    import_sources: &rustc_hash::FxHashMap<String, String>,
    comments: &[Comment],
    binding_index: &RootBindingIndex,
    initializers: &FxHashMap<DeclBindingKey, &Expression<'a>>,
    is_define_component_import: impl Fn(&IdentifierReference<'_>) -> bool,
) -> Option<AnalyzedOptionsApi> {
    let mut expr = expr;
    let mut is_define_component = false;
    let mut visited = FxHashSet::default();
    loop {
        match expr.get_inner_expression() {
            Expression::ObjectExpression(obj) => {
                return Some(extract_options_api(
                    obj,
                    source,
                    is_define_component,
                    import_sources,
                    comments,
                    binding_index,
                ));
            }
            Expression::Identifier(id) => {
                let BindingResolution::Local(key) = binding_index.resolve_value_identifier(
                    Span::new(id.span.start, id.span.end),
                    StartScope::ProgramRoot,
                ) else {
                    return None;
                };
                if !visited.insert(key.clone()) {
                    return None;
                }
                expr = initializers.get(&key)?;
            }
            Expression::CallExpression(call) if !call.optional => {
                let Expression::Identifier(id) = call.callee.get_inner_expression() else {
                    return None;
                };
                if !is_define_component_import(id) {
                    return None;
                }
                is_define_component = true;
                expr = call.arguments.first()?.as_expression()?;
            }
            _ => return None,
        }
    }
}

/// Extract full Options API analysis from an object expression.
fn extract_options_api(
    obj: &ObjectExpression<'_>,
    _source: &str,
    is_define_component: bool,
    import_sources: &rustc_hash::FxHashMap<String, String>,
    comments: &[Comment],
    binding_index: &RootBindingIndex,
) -> AnalyzedOptionsApi {
    let mut result = AnalyzedOptionsApi {
        is_define_component,
        object_span: Span::new(obj.span.start, obj.span.end),
        ..Default::default()
    };

    for prop in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(p) = prop else {
            continue;
        };
        let key_name = match &p.key {
            PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
            PropertyKey::StringLiteral(s) => Some(s.value.as_str()),
            _ => None,
        };
        let Some(key) = key_name else { continue };

        match key {
            "name" => result.name = extract_string_as_field(&p.value),
            "setup" => result.setup_fields = extract_returned_fields(&p.value),
            "props" => {
                result.props = extract_options_props(&p.value, _source, comments, binding_index)
            }
            "emits" => result.emits = extract_options_emits(&p.value, _source),
            "data" => result.data_fields = extract_returned_fields(&p.value),
            "computed" => result.computed_fields = extract_object_keys(&p.value),
            "methods" => result.methods = extract_object_keys(&p.value),
            "expose" => result.expose = extract_string_array_as_fields(&p.value),
            "provide" => result.provide_keys = extract_provide_keys(&p.value),
            "inject" => result.inject_keys = extract_inject_keys(&p.value),
            "components" => result.components = extract_components(&p.value, import_sources),
            "inheritAttrs" => {
                result.has_inherit_attrs_false = is_false_literal(&p.value);
            }
            _ => {}
        }
    }

    result
}

// ── Props ──

fn extract_options_props(
    value: &Expression<'_>,
    source: &str,
    comments: &[Comment],
    binding_index: &RootBindingIndex,
) -> Vec<AnalyzedOptionsProp> {
    match value {
        // props: ['foo', 'bar']
        Expression::ArrayExpression(arr) => arr
            .elements
            .iter()
            .filter_map(|elem| {
                if let ArrayExpressionElement::StringLiteral(s) = elem {
                    Some(AnalyzedOptionsProp {
                        name: s.value.to_string(),
                        span: Span::new(s.span.start, s.span.end),
                        type_constructor: None,
                        is_required: false,
                        has_default: false,
                        default_value: None,
                        type_annotation: None,
                        payload: None,
                        type_expr_scope: None,
                        description: None,
                        tags: Vec::new(),
                        constructor_bindings: Vec::new(),
                    })
                } else {
                    None
                }
            })
            .collect(),

        // props: { foo: String, bar: { type: Number, required: true } }
        Expression::ObjectExpression(obj) => obj
            .properties
            .iter()
            .filter_map(|prop| {
                let ObjectPropertyKind::ObjectProperty(p) = prop else {
                    return None;
                };
                let name = static_key_name(&p.key)?;
                let span = key_span(&p.key);
                let (description, tags) = extract_jsdoc_for(comments, p.key.span().start, source);

                match &p.value {
                    // Shorthand: `foo: String`
                    Expression::Identifier(id) => {
                        let (_display, entry) =
                            resolve_runtime_constructor_identifier(id, binding_index);
                        // `type_constructor` carries the DISPLAY spelling of
                        // the producer-minted identity (unlike the macro
                        // path's `type_annotation`, which carries the
                        // display-mapped TS text) — gated the same way: only
                        // a `Global` resolution is a genuine runtime
                        // constructor name.
                        let type_constructor = matches!(
                            entry.resolution,
                            verter_type_expr::ConstructorBindingOutcome::Global
                        )
                        .then(|| entry.identity.spelling())
                        .flatten()
                        .map(str::to_string);
                        Some(AnalyzedOptionsProp {
                            name,
                            span,
                            type_constructor,
                            is_required: false,
                            has_default: false,
                            default_value: None,
                            type_annotation: None,
                            payload: None,
                            type_expr_scope: None,
                            description,
                            tags,
                            constructor_bindings: vec![entry],
                        })
                    }
                    // Full object: `foo: { type: String, required: true, default: 'x' }`
                    Expression::ObjectExpression(sub_obj) => {
                        let mut type_constructor = None;
                        let mut type_annotation: Option<String> = None;
                        let mut is_required = false;
                        let mut has_default = false;
                        let mut default_value = None;
                        let mut constructor_bindings: Vec<
                            verter_type_expr::ConstructorBindingEntry,
                        > = Vec::new();

                        for sub_prop in &sub_obj.properties {
                            let ObjectPropertyKind::ObjectProperty(sp) = sub_prop else {
                                continue;
                            };
                            let Some(sub_key) = static_key_name(&sp.key) else {
                                continue;
                            };
                            match sub_key.as_str() {
                                "type" => {
                                    // Unwrap `X as PropType<T>` to get the base identifier
                                    let expr = match &sp.value {
                                        Expression::TSAsExpression(ts_as) => {
                                            // Extract PropType<T> type argument as
                                            // (display string, lowered typed form).
                                            if let Some(text) = extract_prop_type_annotation(
                                                &ts_as.type_annotation,
                                                source,
                                            ) {
                                                type_annotation = Some(text);
                                            }
                                            &ts_as.expression
                                        }
                                        other => other,
                                    };
                                    match expr {
                                        Expression::Identifier(id) => {
                                            let (_display, entry) =
                                                resolve_runtime_constructor_identifier(
                                                    id,
                                                    binding_index,
                                                );
                                            // Identity display spelling,
                                            // gated the same way as the
                                            // shorthand form above.
                                            type_constructor = matches!(
                                                entry.resolution,
                                                verter_type_expr::ConstructorBindingOutcome::Global
                                            )
                                            .then(|| entry.identity.spelling())
                                            .flatten()
                                            .map(str::to_string);
                                            constructor_bindings = vec![entry];
                                        }
                                        Expression::ArrayExpression(arr) => {
                                            constructor_bindings =
                                                resolve_runtime_constructor_array(
                                                    arr,
                                                    binding_index,
                                                );
                                        }
                                        _ => {}
                                    }
                                }
                                "required" => {
                                    is_required = is_true_literal(&sp.value);
                                }
                                "default" => {
                                    has_default = true;
                                    default_value = default_value_source_text(&sp.value, source);
                                }
                                _ => {}
                            }
                        }

                        // An Options-API `PropType<T>` annotation is not a
                        // macro-anchored payload position, so no locator is
                        // mintable by the flat macro-field vocabulary: the
                        // typed channel is host-raised; the display text is
                        // preserved on `type_annotation`.
                        Some(AnalyzedOptionsProp {
                            name,
                            span,
                            type_constructor,
                            is_required,
                            has_default,
                            default_value,
                            type_annotation,
                            payload: None,
                            type_expr_scope: None,
                            description,
                            tags,
                            constructor_bindings,
                        })
                    }
                    // Array form for multiple types: `foo: [String, Number]` —
                    // never a single constructor; each element is gated
                    // independently through the binding index.
                    Expression::ArrayExpression(arr) => Some(AnalyzedOptionsProp {
                        name,
                        span,
                        type_constructor: None,
                        is_required: false,
                        has_default: false,
                        default_value: None,
                        type_annotation: None,
                        payload: None,
                        type_expr_scope: None,
                        description,
                        tags,
                        constructor_bindings: resolve_runtime_constructor_array(arr, binding_index),
                    }),
                    _ => Some(AnalyzedOptionsProp {
                        name,
                        span,
                        type_constructor: None,
                        is_required: false,
                        has_default: false,
                        default_value: None,
                        type_annotation: None,
                        payload: None,
                        type_expr_scope: None,
                        description,
                        tags,
                        constructor_bindings: Vec::new(),
                    }),
                }
            })
            .collect(),

        _ => Vec::new(),
    }
}

// ── Emits ──

fn extract_options_emits(value: &Expression<'_>, source: &str) -> Vec<AnalyzedEmitField> {
    match value {
        // emits: ['click', 'update']
        Expression::ArrayExpression(arr) => arr
            .elements
            .iter()
            .filter_map(|elem| {
                if let ArrayExpressionElement::StringLiteral(s) = elem {
                    Some(AnalyzedEmitField {
                        name: s.value.to_string(),
                        span: Span::new(s.span.start, s.span.end),
                        call_signature_span: None,
                        payload_type: None,
                        description: None,
                        tags: Vec::new(),
                        payload: None,
                        payload_expr_scope: None,
                    })
                } else {
                    None
                }
            })
            .collect(),

        // emits: { click: null, update: (val) => true }
        Expression::ObjectExpression(obj) => obj
            .properties
            .iter()
            .filter_map(|prop| {
                let ObjectPropertyKind::ObjectProperty(p) = prop else {
                    return None;
                };
                let name = static_key_name(&p.key)?;
                let payload_type = extract_validator_payload_type(&p.value, source);
                Some(AnalyzedEmitField {
                    name,
                    span: key_span(&p.key),
                    call_signature_span: None,
                    payload_type,
                    description: None,
                    tags: Vec::new(),
                    payload: None,
                    payload_expr_scope: None,
                })
            })
            .collect(),

        _ => Vec::new(),
    }
}

/// Extract payload type from an emit validator function.
///
/// For `(item: string) => ...` returns `Some("[item: string]")`.
/// For `() => true` returns `Some("[]")`.
/// For `null` or non-function values returns `None`.
fn extract_validator_payload_type(value: &Expression<'_>, source: &str) -> Option<String> {
    let params = match value {
        Expression::ArrowFunctionExpression(f) => &f.params,
        Expression::FunctionExpression(f) => &f.params,
        _ => return None,
    };

    if params.items.is_empty() {
        return Some("[]".to_string());
    }

    let parts: Vec<String> = params
        .items
        .iter()
        .map(|p| {
            let start = p.span().start as usize;
            let end = p.span().end as usize;
            if end <= source.len() {
                source[start..end].to_string()
            } else {
                "unknown".to_string()
            }
        })
        .collect();

    Some(format!("[{}]", parts.join(", ")))
}

// ── Data ──

/// The keys of the object literal a function returns (`data()`, `setup()`).
fn extract_returned_fields(value: &Expression<'_>) -> Vec<AnalyzedOptionsField> {
    match value {
        // data() { return { ... } }
        Expression::FunctionExpression(func) => {
            if let Some(body) = &func.body {
                extract_return_object_keys(&body.statements)
            } else {
                Vec::new()
            }
        }
        // data: () => ({ ... })
        Expression::ArrowFunctionExpression(arrow) => {
            if let Some(expression) = arrow.get_expression() {
                // Expression body: data: () => ({ count: 0 })
                let inner = unwrap_parens(expression);
                if let Expression::ObjectExpression(obj) = inner {
                    return extract_fields_from_object(obj);
                }
                Vec::new()
            } else if let Some(body) = arrow.get_function_body() {
                extract_return_object_keys(&body.statements)
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

fn extract_return_object_keys(stmts: &[Statement<'_>]) -> Vec<AnalyzedOptionsField> {
    for stmt in stmts {
        if let Statement::ReturnStatement(ret) = stmt {
            if let Some(expr) = &ret.argument {
                let inner = unwrap_parens(expr);
                if let Expression::ObjectExpression(obj) = inner {
                    return extract_fields_from_object(obj);
                }
            }
        }
    }
    Vec::new()
}

// ── Object key extractors ──

fn extract_object_keys(value: &Expression<'_>) -> Vec<AnalyzedOptionsField> {
    if let Expression::ObjectExpression(obj) = value {
        extract_fields_from_object(obj)
    } else {
        Vec::new()
    }
}

fn extract_fields_from_object(obj: &ObjectExpression<'_>) -> Vec<AnalyzedOptionsField> {
    obj.properties
        .iter()
        .filter_map(|prop| {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                return None;
            };
            let name = static_key_name(&p.key)?;
            Some(AnalyzedOptionsField {
                name,
                span: key_span(&p.key),
            })
        })
        .collect()
}

/// A string literal value, addressed by the literal's span.
pub(crate) fn extract_string_as_field(value: &Expression<'_>) -> Option<AnalyzedOptionsField> {
    let Expression::StringLiteral(literal) = value else {
        return None;
    };
    Some(AnalyzedOptionsField {
        name: literal.value.to_string(),
        span: Span::new(literal.span.start, literal.span.end),
    })
}

// ── String array → fields ──

fn extract_string_array_as_fields(value: &Expression<'_>) -> Vec<AnalyzedOptionsField> {
    if let Expression::ArrayExpression(arr) = value {
        arr.elements
            .iter()
            .filter_map(|elem| {
                if let ArrayExpressionElement::StringLiteral(s) = elem {
                    Some(AnalyzedOptionsField {
                        name: s.value.to_string(),
                        span: Span::new(s.span.start, s.span.end),
                    })
                } else {
                    None
                }
            })
            .collect()
    } else {
        Vec::new()
    }
}

// ── Provide ──

fn extract_provide_keys(value: &Expression<'_>) -> Vec<AnalyzedOptionsField> {
    match value {
        // provide: { key: value }
        Expression::ObjectExpression(obj) => extract_fields_from_object(obj),
        // provide() { return { ... } }
        Expression::FunctionExpression(func) => {
            if let Some(body) = &func.body {
                extract_return_object_keys(&body.statements)
            } else {
                Vec::new()
            }
        }
        // provide: () => ({ ... })
        Expression::ArrowFunctionExpression(arrow) => {
            if let Some(expression) = arrow.get_expression() {
                let inner = unwrap_parens(expression);
                if let Expression::ObjectExpression(obj) = inner {
                    return extract_fields_from_object(obj);
                }
                Vec::new()
            } else if let Some(body) = arrow.get_function_body() {
                extract_return_object_keys(&body.statements)
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

// ── Inject ──

fn extract_inject_keys(value: &Expression<'_>) -> Vec<AnalyzedOptionsField> {
    match value {
        // inject: ['key1', 'key2']
        Expression::ArrayExpression(arr) => arr
            .elements
            .iter()
            .filter_map(|elem| {
                if let ArrayExpressionElement::StringLiteral(s) = elem {
                    Some(AnalyzedOptionsField {
                        name: s.value.to_string(),
                        span: Span::new(s.span.start, s.span.end),
                    })
                } else {
                    None
                }
            })
            .collect(),
        // inject: { key: { from: '...', default: ... } }
        Expression::ObjectExpression(obj) => extract_fields_from_object(obj),
        _ => Vec::new(),
    }
}

// ── Components ──

fn extract_components(
    value: &Expression<'_>,
    import_sources: &rustc_hash::FxHashMap<String, String>,
) -> Vec<AnalyzedOptionsComponent> {
    let Expression::ObjectExpression(obj) = value else {
        return Vec::new();
    };

    obj.properties
        .iter()
        .filter_map(|prop| {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                return None;
            };
            let name = static_key_name(&p.key)?;
            let span = key_span(&p.key);

            // Resolve import source from the value binding
            let import_source = if p.shorthand {
                // { MyComp } — shorthand, value name == key name
                import_sources.get(&name).cloned()
            } else if let Expression::Identifier(id) = &p.value {
                // { Alias: MyComp } — explicit value
                import_sources.get(id.name.as_str()).cloned()
            } else {
                None
            };

            Some(AnalyzedOptionsComponent {
                name,
                span,
                import_source,
            })
        })
        .collect()
}

// ── Helpers ──

fn static_key_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::StringLiteral(s) => Some(s.value.to_string()),
        _ => None,
    }
}

fn key_span(key: &PropertyKey<'_>) -> Span {
    match key {
        PropertyKey::StaticIdentifier(id) => Span::new(id.span.start, id.span.end),
        PropertyKey::StringLiteral(s) => Span::new(s.span.start, s.span.end),
        _ => Span::default(),
    }
}

fn is_false_literal(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::BooleanLiteral(b) if !b.value)
}

fn is_true_literal(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::BooleanLiteral(b) if b.value)
}

fn unwrap_parens<'a>(expr: &'a Expression<'a>) -> &'a Expression<'a> {
    match expr {
        Expression::ParenthesizedExpression(p) => unwrap_parens(&p.expression),
        _ => expr,
    }
}

/// Extract the type argument from `PropType<T>` in a TSAsExpression as both
/// a display string AND a typed `TypeExpr` lowered directly from the OXC
/// `TSType<'_>` AST node.
///
/// Typed-IR-Only Resolver Rule (CLAUDE.md): the analyzer is the producer-side
/// site that has the OXC AST in scope. The previous string-only return value
/// forced downstream consumers to wrap the raw text in `TypeExpr::Unknown
/// { raw }`, silently masking a producer-chain gap (W2.5 follow-up debt).
/// Lower here so the published surface carries the structured form.
fn extract_prop_type_annotation(ts_type: &TSType<'_>, source: &str) -> Option<String> {
    if let TSType::TSTypeReference(ref_type) = ts_type {
        let name = match &ref_type.type_name {
            TSTypeName::IdentifierReference(id) => id.name.as_str(),
            _ => return None,
        };
        if name == "PropType" {
            if let Some(ref type_args) = ref_type.type_arguments {
                if let Some(first) = type_args.params.first() {
                    let start = first.span().start as usize;
                    let end = first.span().end as usize;
                    if end <= source.len() {
                        return Some(source[start..end].to_string());
                    }
                }
            }
        }
    }
    None
}
