//! Vue macro processing for `<script setup>` and companion `<script>` blocks.
//!
//! Handles `defineProps`, `defineEmits`, `defineModel`, `defineOptions`,
//! `defineExpose`, `defineSlots`, and `withDefaults`. Each macro is replaced
//! with its runtime equivalent and its metadata is accumulated in [`MacroState`]
//! for the component definition builder.
//!
//! Also processes companion `<script>` blocks to extract `export default`
//! options and type declarations for cross-block type resolution.

use oxc_ast::ast::Expression;
use oxc_span::GetSpan;
use rustc_hash::FxHashMap;
use verter_macro_dto::{
    MacroRuntimeBundle, MacroRuntimeOutcome, MacroRuntimeShape, ModelRuntimeShape,
    PropsRuntimeShape, RuntimeConstructor, RuntimeProp,
};

use super::prepared::PreparedCompanion;
use super::props_destructure::PropsDestructure;
use crate::common::Span;
use crate::template::code_gen::types::CodeGenOutput;
use crate::template::code_gen::vdom::props::needs_quoted_key;
use crate::template::vue_syntax::escape_js_string_into;
use crate::utils::oxc::vue::{MacroObjectArg, MacroProperty};
use crate::utils::oxc::vue::{ScriptItem, ScriptMacro};

use super::ScriptContext;

/// Emit a runtime props object key, quoting when the name is not a bare JS
/// identifier (e.g. `onUpdate:visible`, `aria-label`). Unquoted colon keys
/// are a parse error in the generated module (element-plus tooltip, etc.).
pub(super) fn push_js_string_literal(buf: &mut String, value: &str) {
    buf.push('"');
    escape_js_string_into(buf, value);
    buf.push('"');
}

pub(super) fn js_string_literal(value: &str) -> String {
    let mut literal = String::with_capacity(value.len().saturating_add(2));
    push_js_string_literal(&mut literal, value);
    literal
}

pub(super) fn push_runtime_prop_key(buf: &mut String, name: &str) {
    if needs_quoted_key(name) {
        push_js_string_literal(buf, name);
    } else {
        buf.push_str(name);
    }
}

fn runtime_shape(
    bundle: Option<&MacroRuntimeBundle>,
    syntax_index: u32,
) -> Option<&MacroRuntimeShape> {
    let entry = bundle?
        .entries
        .iter()
        .find(|entry| entry.syntax_index == syntax_index)?;
    match &entry.outcome {
        MacroRuntimeOutcome::Complete(shape) => Some(shape),
        MacroRuntimeOutcome::Partial(_)
        | MacroRuntimeOutcome::Unresolved(_)
        | MacroRuntimeOutcome::Unsupported(_)
        | MacroRuntimeOutcome::Invalid(_) => None,
    }
}

#[derive(Clone, Copy)]
struct RuntimePropProfile {
    is_production: bool,
    custom_element: bool,
}

fn runtime_type_expression(prop: &RuntimeProp) -> (Vec<RuntimeConstructor>, String) {
    let constructors = prop
        .type_shape
        .constructors()
        .map(verter_macro_dto::OrderedRuntimeConstructors::as_slice)
        .unwrap_or_default()
        .to_vec();
    let runtime_expressions: Vec<&str> = constructors
        .iter()
        .filter_map(|constructor| constructor.as_runtime_expression())
        .collect();
    let runtime_type = match runtime_expressions.as_slice() {
        [] => "null".to_string(),
        [constructor] => (*constructor).to_string(),
        constructors => format!("[{}]", constructors.join(", ")),
    };
    (constructors, runtime_type)
}

fn render_runtime_prop_options(
    prop: &RuntimeProp,
    profile: RuntimePropProfile,
    retain_function_in_production: bool,
    static_default: Option<&str>,
) -> String {
    let (constructors, runtime_type) = runtime_type_expression(prop);

    if profile.is_production {
        let retains_type = constructors.contains(&RuntimeConstructor::Boolean)
            || (retain_function_in_production
                && constructors.contains(&RuntimeConstructor::Function));
        if retains_type {
            let mut fields = vec![format!("type: {runtime_type}")];
            fields.extend(static_default.map(str::to_owned));
            return format!("{{ {} }}", fields.join(", "));
        }
        if profile.custom_element {
            let mut fields = Vec::with_capacity(2);
            fields.extend(static_default.map(str::to_owned));
            fields.push(format!("type: {runtime_type}"));
            return format!("{{ {} }}", fields.join(", "));
        }
        return static_default
            .map(|default| format!("{{ {default} }}"))
            .unwrap_or_else(|| "{}".to_owned());
    }

    let mut fields = vec![format!("type: {runtime_type}")];
    fields.push(format!("required: {}", !prop.optional));
    if prop.type_shape.skip_check() {
        fields.push("skipCheck: true".to_owned());
    }
    fields.extend(static_default.map(str::to_owned));
    format!("{{ {} }}", fields.join(", "))
}

#[derive(Default)]
struct StaticPropDefaults {
    by_name: FxHashMap<String, String>,
    /// `Function` stays in production on every prop, not only on those with a
    /// default.
    keeps_functions: bool,
}

fn render_runtime_props(
    shape: &PropsRuntimeShape,
    profile: RuntimePropProfile,
    static_defaults: Option<&StaticPropDefaults>,
) -> String {
    let mut out = String::from("{\n");
    for prop in &shape.props {
        let static_default = static_defaults.and_then(|defaults| defaults.by_name.get(&prop.name));
        // Official Vue drops Function in production only for a row without a
        // default beside a static `withDefaults` object.
        let retain_function = static_defaults.is_none_or(|defaults| defaults.keeps_functions)
            || static_default.is_some();
        out.push_str("    ");
        push_runtime_prop_key(&mut out, &prop.name);
        out.push_str(": ");
        out.push_str(&render_runtime_prop_options(
            prop,
            profile,
            retain_function,
            static_default.map(String::as_str),
        ));
        out.push_str(",\n");
    }
    out.push('}');
    out
}

fn render_model_options(
    model: &ModelRuntimeShape,
    syntax_options: Option<&str>,
    is_production: bool,
) -> String {
    let (_, runtime_type) = runtime_type_expression(&model.prop);
    let constructors = model
        .prop
        .type_shape
        .constructors()
        .map(verter_macro_dto::OrderedRuntimeConstructors::as_slice)
        .unwrap_or_default();
    let keep_type = !is_production
        || constructors.contains(&RuntimeConstructor::Boolean)
        || (syntax_options.is_some() && constructors.contains(&RuntimeConstructor::Function));
    let mut type_fields = Vec::new();
    if keep_type {
        type_fields.push(format!("type: {runtime_type}"));
        if !is_production && model.prop.type_shape.skip_check() {
            type_fields.push("skipCheck: true".to_owned());
        }
    }
    let base = if type_fields.is_empty() {
        "{}".to_owned()
    } else {
        format!("{{ {} }}", type_fields.join(", "))
    };
    match syntax_options {
        Some(options) if base == "{}" => options.to_owned(),
        Some(options) => {
            let inner = base
                .strip_prefix('{')
                .and_then(|value| value.strip_suffix('}'))
                .unwrap_or(base.as_str())
                .trim();
            format!("{{ {inner}, ...({options}) }}")
        }
        None => base,
    }
}

fn render_static_defaults(
    defaults: &MacroObjectArg<'_>,
    content_str: &str,
    stripped: Option<&StrippedSections>,
) -> Option<StaticPropDefaults> {
    if !defaults.static_eligibility.is_eligible() {
        return None;
    }
    let mut rendered = StaticPropDefaults::default();
    for property in &defaults.properties {
        let value = render_static_default(property, content_str, stripped)?;
        // Official Vue selects the first matching default property.
        rendered
            .by_name
            .entry(property.name.to_owned())
            .or_insert(value);
    }
    Some(rendered)
}

/// The `get` and `set` of a `defineModel` options object. `useModel` runs
/// them in `setup()`; the other options describe the prop.
struct ModelAccessors<'m, 'a> {
    kept: Vec<Span>,
    others: Vec<&'m MacroProperty<'a>>,
}

impl<'m, 'a> ModelAccessors<'m, 'a> {
    /// Nothing without an accessor, or when a spread or a computed key hides
    /// which options there are.
    fn of(options: &'m MacroObjectArg<'a>) -> Option<Self> {
        if !options.static_eligibility.is_eligible() {
            return None;
        }
        let (accessors, others): (Vec<_>, Vec<_>) = options
            .properties
            .iter()
            .partition(|property| matches!(property.name, "get" | "set"));
        (!accessors.is_empty()).then(|| Self {
            kept: accessors
                .iter()
                .map(|property| property.property_span)
                .collect(),
            others,
        })
    }

    fn other_options(
        &self,
        content_str: &str,
        stripped: Option<&StrippedSections>,
    ) -> Option<String> {
        let texts: Vec<_> = self
            .others
            .iter()
            .map(|property| {
                let whole = property.property_span;
                match property.value_span {
                    Some(value) => format!(
                        "{}{}",
                        &content_str[whole.start as usize..value.start as usize],
                        section_text(value.start, value.end, content_str, stripped)
                    ),
                    None => content_str[whole.start as usize..whole.end as usize].to_string(),
                }
            })
            .collect();
        (!texts.is_empty()).then(|| format!("{{ {} }}", texts.join(", ")))
    }
}

/// The `default` of every declared prop whose destructured name has one.
fn destructured_prop_defaults(
    shape: &PropsRuntimeShape,
    destructure: &PropsDestructure<'_>,
    text: SectionText<'_>,
) -> StaticPropDefaults {
    let by_name = shape
        .props
        .iter()
        .filter_map(|prop| {
            let (types, _) = runtime_type_expression(prop);
            let default = destructure.typed_default(&prop.name, &types, text)?;
            Some((prop.name.clone(), default))
        })
        .collect();
    StaticPropDefaults {
        by_name,
        keeps_functions: true,
    }
}

fn render_static_default(
    property: &MacroProperty<'_>,
    content_str: &str,
    stripped: Option<&StrippedSections>,
) -> Option<String> {
    if !property.is_method {
        let value = match property.value_span {
            Some(span) => section_text(span.start, span.end, content_str, stripped),
            None => section_text(
                property.name_span.start,
                property.name_span.end,
                content_str,
                stripped,
            ),
        };
        return Some(format!("default: {value}"));
    }

    let value_span = property.value_span?;
    if property.property_span.start > property.name_span.start
        || property.name_span.end > value_span.start
        || value_span.end > property.property_span.end
    {
        return None;
    }
    let prefix = content_str
        .get(property.property_span.start as usize..property.name_span.start as usize)?;
    let between = content_str.get(property.name_span.end as usize..value_span.start as usize)?;
    let function = section_text(value_span.start, value_span.end, content_str, stripped);
    // A quoted key is valid for every object-method kind (`async`, getter,
    // setter, generator) and avoids reinterpreting computed-key punctuation.
    Some(format!("{prefix}\"default\"{between}{function}"))
}

/// Force-js-stripped text for a macro-argument expression, keyed by its
/// content-local `(start, end)` span. Built once per setup parse (see
/// [`super::process`]); `None` when TS types are kept.
pub(super) type StrippedSections = FxHashMap<(u32, u32), String>;

/// Return the section source for the macro-argument expression spanning
/// `[start, end)` (content-local): the force-js-stripped text when the caller
/// supplied a stripped-sections map containing it, otherwise the raw slice.
///
/// The synthesized props/emits sections copy macro arguments verbatim, and the
/// macro call range is overwritten before the whole-program force-js pass runs,
/// so a section is stripped here — at the point it is produced — keyed by the
/// exact span the synthesis slices.
fn section_text<'a>(
    start: u32,
    end: u32,
    content_str: &'a str,
    stripped: Option<&'a StrippedSections>,
) -> &'a str {
    stripped
        .and_then(|m| m.get(&(start, end)))
        .map(String::as_str)
        .unwrap_or(&content_str[start as usize..end as usize])
}

/// [`section_text`] of one component's setup script, by expression.
#[derive(Clone, Copy)]
pub(super) struct SectionText<'t> {
    content_str: &'t str,
    stripped: Option<&'t StrippedSections>,
}

impl<'t> SectionText<'t> {
    pub(super) fn of(self, expression: &Expression<'_>) -> &'t str {
        let span = expression.span();
        section_text(span.start, span.end, self.content_str, self.stripped)
    }
}

// ======================== Helpers ========================

// ======================== Macro state ========================

/// Accumulated macro data collected during item processing.
/// Used to build the component definition sections.
pub(super) struct MacroState {
    /// Props section text (e.g., `{ title: { type: String } }`).
    pub props_section: Option<String>,
    /// Emits section text (e.g., `['click', 'update']`).
    pub emits_section: Option<String>,
    /// Raw `defineOptions(...)` argument expression (e.g.,
    /// `{ inheritAttrs: false }` or an identifier), captured verbatim.
    /// Official spreads (TS) / Object.assigns (JS) this expression — it is
    /// never inlined property-by-property and never dropped for non-literals.
    pub options_expr: Option<String>,
    /// Whether a companion `<script>` carries an `export default <expr>`.
    /// The expression is rebound verbatim to `const __default__ = <expr>`
    /// (never dropped, never unwrapped) and merged into the component
    /// (spread for TS, first Object.assign target for JS).
    pub has_companion_default: bool,
    /// Whether `defineExpose` was used.
    pub has_expose: bool,
    /// Whether `defineEmits` was used (needs `__emit` in setup params).
    pub has_emit: bool,
    /// Authoritative model entries from the runtime semantic bundle.
    pub models: Vec<ModelSection>,
}

pub(super) struct ModelSection {
    pub prop_name: String,
    pub prop_options: String,
    pub modifiers_name: String,
    pub update_event: String,
}

impl MacroState {
    pub fn new() -> Self {
        Self {
            props_section: None,
            emits_section: None,
            options_expr: None,
            has_companion_default: false,
            has_expose: false,
            has_emit: false,
            models: Vec::new(),
        }
    }
}

// ======================== macro binding names ========================

/// The prop names a macro call binds for the template, in the order the
/// script lane records them: a `defineProps` object's keys or array's
/// string elements (from the macro AST of the single parse), then, for a
/// type-based `defineProps`, `defineModel` or `withDefaults` (with a
/// defaults argument), the names of its complete runtime shape.
pub(super) fn macro_binding_names(
    mac: &ScriptMacro<'_>,
    syntax_index: u32,
    runtime_bundle: Option<&MacroRuntimeBundle>,
    push: &mut dyn FnMut(&str),
) {
    match mac {
        ScriptMacro::DefineProps {
            object_arg,
            array_arg,
            type_params,
            ..
        } => {
            if let Some(obj) = object_arg {
                for prop in &obj.properties {
                    push(prop.name);
                }
            } else if let Some(arr) = array_arg {
                for name in arr.elements.iter().filter_map(|elem| elem.name) {
                    push(name);
                }
            }
            if type_params.is_some() {
                if let Some(shape @ MacroRuntimeShape::Props(_)) =
                    runtime_shape(runtime_bundle, syntax_index)
                {
                    super::visit_runtime_macro_binding_names(shape, |name| push(name));
                }
            }
        }
        ScriptMacro::DefineModel { type_params, .. } if type_params.is_some() => {
            if let Some(shape @ MacroRuntimeShape::Model(_)) =
                runtime_shape(runtime_bundle, syntax_index)
            {
                super::visit_runtime_macro_binding_names(shape, |name| push(name));
            }
        }
        ScriptMacro::WithDefaults {
            define_props_type_params,
            defaults_arg_span,
            ..
        } if define_props_type_params.is_some() && defaults_arg_span.is_some() => {
            if let Some(shape @ MacroRuntimeShape::Props(_)) =
                runtime_shape(runtime_bundle, syntax_index)
            {
                super::visit_runtime_macro_binding_names(shape, |name| push(name));
            }
        }
        _ => {}
    }
}

// ======================== process_macro_item ========================

/// Remove a macro call nothing is left of, with the parentheses and type
/// wrappers around it.
fn remove_expression(mac: &ScriptMacro<'_>, content_start: u32, ctx: &mut ScriptContext<'_>) {
    let whole = mac.expression();
    let (start, end) = (content_start + whole.start, content_start + whole.end);
    ctx.out.overwrite(start, end, "");
}

/// Process a single Vue macro call (defineProps, defineEmits, etc.).
///
/// Replaces the macro call with its runtime equivalent and accumulates
/// metadata in [`MacroState`] for later use in the component definition.
///
/// The prop names a macro binds are not recorded here: the script lane's
/// bindings come from [`macro_binding_names`], which reads them from the
/// macro AST surfaced by the single parse (object property keys and array
/// string-literal elements), not from `parse_result.bindings`, whose Props have
/// inconsistent span coordinate systems (object-syntax keys are SFC-absolute,
/// while array-syntax keys are content-relative).
#[cfg_attr(feature = "semantic-observe", hotpath::measure)]
#[allow(clippy::too_many_arguments)]
pub(super) fn process_macro_item<'a>(
    mac: &ScriptMacro<'a>,
    syntax_index: u32,
    content_start: u32,
    content_str: &'a str,
    ctx: &mut ScriptContext<'a>,
    state: &mut MacroState,
    stripped: Option<&StrippedSections>,
    runtime_bundle: Option<&MacroRuntimeBundle>,
    is_production: bool,
    custom_element: bool,
    props_destructure: Option<&PropsDestructure<'a>>,
) {
    let runtime_profile = RuntimePropProfile {
        is_production,
        custom_element,
    };
    match mac {
        ScriptMacro::DefineExpose { span, .. } => {
            state.has_expose = true;
            // Replace "defineExpose" (12 chars) with "__expose", keeping args
            let abs_start = content_start + span.start;
            ctx.out.overwrite(
                abs_start,
                abs_start + "defineExpose".len() as u32,
                "__expose",
            );
        }

        ScriptMacro::DefineSlots { span, .. } => {
            // Replace entire macro call with _useSlots()
            let abs_start = content_start + span.start;
            let abs_end = content_start + span.end;
            let call = format!("{}()", ctx.helpers.local("_useSlots"));
            ctx.out.overwrite(abs_start, abs_end, &call);
        }

        ScriptMacro::DefineProps {
            span,
            declarator,
            object_arg,
            array_arg,
            type_params,
            ..
        } => {
            let abs_start = content_start + span.start;
            let abs_end = content_start + span.end;
            let destructure = props_destructure.filter(|found| found.call == *span);
            let text = SectionText {
                content_str,
                stripped,
            };

            // Extract props section from runtime argument and prop names for
            // bindings. Prop names come from the macro AST surfaced by the single
            // parse — the object property keys and the array string-literal
            // elements — not from a second text reparse.
            if let Some(obj) = object_arg {
                let obj_text = section_text(obj.span.start, obj.span.end, content_str, stripped);
                state.props_section = Some(obj_text.to_string());
            } else if let Some(arr) = array_arg {
                let arr_text = section_text(arr.span.start, arr.span.end, content_str, stripped);
                state.props_section = Some(arr_text.to_string());
            }
            if let (Some(section), Some(defaults)) = (
                &mut state.props_section,
                destructure.and_then(|found| found.runtime_defaults(text)),
            ) {
                let merge = ctx.helpers.local("_mergeDefaults");
                *section = format!("/*@__PURE__*/{merge}({section}, {defaults})");
            }

            if type_params.is_some() {
                state.props_section = match runtime_shape(runtime_bundle, syntax_index) {
                    Some(MacroRuntimeShape::Props(shape)) => {
                        let defaults =
                            destructure.map(|found| destructured_prop_defaults(shape, found, text));
                        Some(render_runtime_props(
                            shape,
                            runtime_profile,
                            defaults.as_ref(),
                        ))
                    }
                    _ => None,
                };
            }

            // Replace macro call
            if destructure.is_some() {
                // The whole declaration goes with `PropsDestructure::rewrite`.
            } else if declarator.is_some() {
                // const props = defineProps({...}) → const props = __props
                ctx.out.overwrite(abs_start, abs_end, "__props");
            } else {
                // defineProps({...}) → (removed)
                remove_expression(mac, content_start, ctx);
            }
        }

        ScriptMacro::DefineEmits {
            span,
            declarator,
            object_arg,
            array_arg,
            type_params,
            ..
        } => {
            state.has_emit = true;
            let abs_start = content_start + span.start;
            let abs_end = content_start + span.end;

            // Extract emits section from runtime argument
            if let Some(obj) = object_arg {
                let obj_text = section_text(obj.span.start, obj.span.end, content_str, stripped);
                state.emits_section = Some(obj_text.to_string());
            } else if let Some(arr) = array_arg {
                let arr_text = section_text(arr.span.start, arr.span.end, content_str, stripped);
                state.emits_section = Some(arr_text.to_string());
            }

            if type_params.is_some() {
                state.emits_section = match runtime_shape(runtime_bundle, syntax_index) {
                    Some(MacroRuntimeShape::Emits(emits)) => Some(format!(
                        "[{}]",
                        emits
                            .iter()
                            .map(|emit| js_string_literal(&emit.name))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                    _ => None,
                };
            }

            // Replace macro call
            if declarator.is_some() {
                // const emit = defineEmits([...]) → const emit = __emit
                ctx.out.overwrite(abs_start, abs_end, "__emit");
            } else {
                // defineEmits([...]) → (removed)
                remove_expression(mac, content_start, ctx);
            }
        }

        ScriptMacro::DefineOptions {
            span, object_arg, ..
        } => {
            // Capture the RAW argument expression verbatim (official slices
            // `optionsRuntimeDecl` the same way). Object literals keep their
            // braces; non-literal args (identifiers, calls) are preserved
            // too — they are spread (TS) / Object.assign-ed (JS) as-is and
            // never dropped. The call text is `defineOptions(<arg>)`, so the
            // argument is between the first `(` and the last `)`.
            let call_text = &content_str[span.start as usize..span.end as usize];
            if let Some(object) = object_arg {
                let text = section_text(object.span.start, object.span.end, content_str, stripped);
                state.options_expr = Some(text.to_string());
            } else if let Some(arg_text) = slice_call_argument(call_text, "defineOptions") {
                if !arg_text.is_empty() {
                    state.options_expr = Some(arg_text.to_string());
                }
            }

            // Remove the entire macro call
            remove_expression(mac, content_start, ctx);
        }

        ScriptMacro::DefineModel {
            span,
            type_params,
            name,
            options_span,
            options_object,
            ..
        } => {
            let abs_start = content_start + span.start;
            let abs_end = content_start + span.end;

            // Public semantics use OXC's decoded string value. The authored
            // span is retained independently for diagnostics and source maps.
            let model_name = name.unwrap_or("modelValue");

            let accessors = options_object.as_ref().and_then(ModelAccessors::of);
            let prop_options = match (&accessors, options_span) {
                (Some(accessors), _) => accessors.other_options(content_str, stripped),
                (None, Some(span)) => {
                    Some(section_text(span.start, span.end, content_str, stripped).to_string())
                }
                (None, None) => None,
            };
            let options_src = prop_options.as_deref();

            if type_params.is_some() {
                if let Some(MacroRuntimeShape::Model(model)) =
                    runtime_shape(runtime_bundle, syntax_index)
                {
                    state.models.push(ModelSection {
                        prop_name: model.prop.name.clone(),
                        prop_options: render_model_options(model, options_src, is_production),
                        modifiers_name: model.modifiers_prop.name.clone(),
                        update_event: model.update_event.name.clone(),
                    });
                }
            } else {
                state.models.push(ModelSection {
                    prop_name: model_name.to_string(),
                    prop_options: options_src.unwrap_or("{}").to_string(),
                    modifiers_name: verter_macro_dto::model_modifiers_prop_name(model_name),
                    update_event: format!("update:{model_name}"),
                });
            }

            // The parts `useModel` reads stay where they are written, so they keep
            // their positions and every other edit of the setup script.
            let kept: Vec<Span> = match (&accessors, options_object, options_span) {
                (Some(accessors), ..) => accessors.kept.clone(),
                // Options read only at run time may hold accessors.
                (None, None, Some(span)) => vec![*span],
                (None, Some(object), _) if !object.static_eligibility.is_eligible() => {
                    vec![object.span]
                }
                _ => Vec::new(),
            };
            let call = format!(
                "{}(__props, {}",
                ctx.helpers.local("_useModel"),
                js_string_literal(model_name)
            );
            let (open, close) = match (kept.is_empty(), accessors.is_some()) {
                (true, _) => ("", ")"),
                (false, true) => (", { ", " })"),
                (false, false) => (", ", ")"),
            };
            let mut from = abs_start;
            let mut before = format!("{call}{open}");
            for span in &kept {
                ctx.out.overwrite(from, content_start + span.start, &before);
                from = content_start + span.end;
                before = ", ".to_string();
            }
            if kept.is_empty() {
                ctx.out
                    .overwrite(from, abs_end, &format!("{before}{close}"));
            } else {
                ctx.out.overwrite(from, abs_end, close);
            }
        }

        ScriptMacro::WithDefaults {
            span,
            declarator,
            define_props_type_params,
            defaults,
            defaults_arg_span,
            ..
        } => {
            let abs_start = content_start + span.start;
            let abs_end = content_start + span.end;

            if define_props_type_params.is_some() {
                state.props_section = match (
                    runtime_shape(runtime_bundle, syntax_index),
                    defaults_arg_span,
                ) {
                    (Some(MacroRuntimeShape::Props(shape)), Some(defaults_span)) => {
                        if let Some(static_defaults) = defaults.as_ref().and_then(|defaults| {
                            render_static_defaults(defaults, content_str, stripped)
                        }) {
                            Some(render_runtime_props(
                                shape,
                                runtime_profile,
                                Some(&static_defaults),
                            ))
                        } else {
                            let defaults = section_text(
                                defaults_span.start,
                                defaults_span.end,
                                content_str,
                                stripped,
                            );
                            Some(format!(
                                "{}({}, {})",
                                ctx.helpers.local("_mergeDefaults"),
                                render_runtime_props(shape, runtime_profile, None),
                                defaults
                            ))
                        }
                    }
                    _ => None,
                };
            }

            // Replace macro call
            if declarator.is_some() {
                ctx.out.overwrite(abs_start, abs_end, "__props");
            } else {
                remove_expression(mac, content_start, ctx);
            }
        }
    }
}

// ======================== Companion script processing ========================

/// Slice the single argument expression out of a macro call's source text,
/// e.g. `defineOptions({ inheritAttrs: false })` → `{ inheritAttrs: false }`.
/// The argument is the text between the first `(` and the last `)` of the
/// call, trimmed. Returns `None` when the call text has no parens (cannot
/// happen for a parsed macro call, but stay total).
pub(super) fn slice_call_argument<'a>(call_text: &'a str, _callee: &str) -> Option<&'a str> {
    let open = call_text.find('(')?;
    let close = call_text.rfind(')')?;
    if close <= open + 1 {
        return Some("");
    }
    Some(call_text[open + 1..close].trim())
}

/// Apply the companion `<script>` codegen when `<script setup>` is present.
///
/// The companion script's tags are already stripped by `compile.rs`, so its
/// content remains in the output. This function rebinds `export default
/// <expr>` to `const __default__ = <expr>`: the FULL expression is preserved
/// verbatim (object literals, variable refs, `defineComponent(...)` / factory
/// calls, spreads — never dropped, never unwrapped). Official merges it into
/// the component: spread into `_defineComponent` (TS) or the first
/// `Object.assign` target (JS). The names the companion exposes to the
/// template are [`companion_binding_names`]'s.
///
/// The companion was parsed once when the prepared script was built, and its
/// type declarations were already folded into the setup parse, so this reads the
/// prepared parse facts rather than re-parsing.
pub(super) fn process_companion_script(
    prepared: &PreparedCompanion<'_>,
    out: &mut CodeGenOutput<'_>,
    macro_state: &mut MacroState,
) {
    let content_start = prepared.content_start();
    let parse_result = prepared.parse_result();

    for item in &parse_result.items {
        if let ScriptItem::DefaultExport(de) = item {
            // Rebind `export default` → `const __default__ =` (official
            // `normalScriptDefaultVar`), preserving the expression
            // verbatim — including `defineComponent(...)` / other calls.
            // The component wrapper merges `__default__` in (spread or
            // Object.assign target), so no companion option is ever lost.
            let abs_start = content_start + de.span.start;
            let export_default_text = "export default";
            let replace_end = abs_start + export_default_text.len() as u32;
            out.overwrite(abs_start, replace_end, "const __default__ =");
            macro_state.has_companion_default = true;
        }
    }
}

/// The names a companion `<script>` exposes to the template from setup, in
/// source order, and those of them Vue marks `setup-maybe-ref`:
///
/// - its value imports (type-only imports do not exist at runtime); an
///   inline template ref to a ref-bindable one binds `ref_key`/`ref`;
/// - its top-level runtime declarations (`const isNumber = …`,
///   `function f() {}`), which live in module scope and are re-exported from
///   setup for template access, like its imports.
pub(super) fn companion_binding_names<'a>(
    prepared: &PreparedCompanion<'a>,
) -> (Vec<&'a str>, Vec<&'a str>) {
    let mut names = Vec::new();
    let mut ref_bindable = Vec::new();
    for item in &prepared.parse_result().items {
        match item {
            ScriptItem::Import(imp) if !imp.is_type_only => {
                for binding in imp.bindings.iter().filter(|binding| !binding.is_type_only) {
                    names.push(binding.name);
                    if super::process::is_ref_bindable_import(imp.source, binding.import_kind) {
                        ref_bindable.push(binding.name);
                    }
                }
            }
            ScriptItem::Declaration(decl) => names.extend(decl.name),
            _ => {}
        }
    }
    (names, ref_bindable)
}
