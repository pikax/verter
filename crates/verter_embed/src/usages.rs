//! The components a template uses, and what each usage passes in.

use verter_compiler::svelte::template_inventory::{SvelteComponentUsage, SvelteUsageKind};
use verter_compiler::{builtin_component, camelize};
use verter_macro_dto::model_modifiers_prop_name;
use verter_session::SvelteMarkup;
use verter_session_query::analysis::file_analysis::FileAnalysisSnapshot;
use verter_session_query::analysis::template::{
    TemplateAnalysisSnapshot, TemplateDirective, TemplateElement, TemplateTextSegment,
};
use verter_span::Span;

use crate::model::{
    BindingKind, ByteRange, ComponentTarget, ComponentUsage, FilledSlot, UsedDirective, UsedEvent,
    UsedProp,
};
use crate::references::{spellings, template_binding, Scope};
use crate::session::{byte_range, Session};
use crate::template::Template;

pub(crate) fn usages(
    session: &Session,
    facts: &FileAnalysisSnapshot,
    template: &Template,
    scope: &Scope,
) -> Vec<ComponentUsage> {
    let mut usages = match template {
        Template::Vue(template) => of_vue(session, facts, template, scope),
        Template::Svelte(markup) => markup
            .inventory
            .usages
            .iter()
            .map(|usage| of_svelte(session, facts, markup, usage, scope))
            .collect(),
    };
    for usage in &mut usages {
        usage.props.sort_by_key(|prop| prop.range);
        usage.events.sort_by_key(|event| event.range);
        usage.slots.sort_by_key(|slot| slot.range);
        usage.directives.sort_by_key(|directive| directive.range);
    }
    usages.sort_by_key(|usage| usage.range);
    usages
}

fn of_svelte(
    session: &Session,
    facts: &FileAnalysisSnapshot,
    markup: &SvelteMarkup,
    usage: &SvelteComponentUsage,
    scope: &Scope,
) -> ComponentUsage {
    let target = match (markup.declaration_of(usage), usage.kind) {
        (Some(declaration), _) => ComponentTarget::Template(template_binding(&declaration)),
        (None, SvelteUsageKind::Dynamic) => ComponentTarget::Dynamic,
        (None, SvelteUsageKind::SelfReference) => ComponentTarget::SelfReference,
        (None, SvelteUsageKind::Component) => {
            bound_target(session, facts, scope, &usage.name).unwrap_or(ComponentTarget::Unresolved)
        }
    };
    ComponentUsage {
        name: usage.name.clone(),
        name_range: byte_range(usage.name_span),
        range: byte_range(usage.span),
        target,
        props: usage
            .props
            .iter()
            .map(|prop| UsedProp {
                name: Some(prop.name.clone()),
                name_range: byte_range(prop.name_span),
                range: byte_range(prop.span),
                value_range: prop.value_span.map(byte_range),
                bound: prop.bound,
            })
            .collect(),
        events: usage
            .events
            .iter()
            .map(|event| UsedEvent {
                name: Some(event.name.clone()),
                name_range: byte_range(event.name_span),
                range: byte_range(event.span),
                handler_range: event.handler_span.map(byte_range),
                modifiers: event.modifiers.clone(),
            })
            .collect(),
        slots: usage
            .contents
            .iter()
            .map(|content| FilledSlot {
                name: Some(content.name.clone()),
                range: byte_range(content.span),
                content_range: byte_range(content.content_span),
            })
            .collect(),
        directives: usage
            .directives
            .iter()
            .map(|directive| UsedDirective {
                name: directive.name.clone(),
                argument: directive.argument.clone(),
                modifiers: directive.modifiers.clone(),
                range: byte_range(directive.span),
                value_range: directive.value_span.map(byte_range),
            })
            .collect(),
    }
}

fn of_vue(
    session: &Session,
    facts: &FileAnalysisSnapshot,
    template: &TemplateAnalysisSnapshot,
    scope: &Scope,
) -> Vec<ComponentUsage> {
    template
        .elements
        .iter()
        .enumerate()
        .filter(|(_, element)| element.component_usage_index.is_some())
        .map(|(index, element)| {
            let name_start = element.span.start as usize + 1;
            let mut usage = ComponentUsage {
                name: element.tag.clone(),
                name_range: ByteRange::new(name_start, name_start + element.tag.len()),
                range: byte_range(element.span),
                target: target(session, facts, scope, &element.tag),
                props: Vec::new(),
                events: Vec::new(),
                slots: filled_slots(session, template, index),
                directives: Vec::new(),
            };
            pass_in(&mut usage, element);
            usage
        })
        .collect()
}

fn target(
    session: &Session,
    facts: &FileAnalysisSnapshot,
    scope: &Scope,
    tag: &str,
) -> ComponentTarget {
    if matches!(tag, "component" | "Component") {
        return ComponentTarget::Dynamic;
    }
    if builtin_component(tag).is_some() {
        return ComponentTarget::Builtin;
    }
    if let Some(bound) = bound_target(session, facts, scope, tag) {
        return bound;
    }
    let names = spellings(tag);
    if let Some(registered) = facts.options_api.as_ref().and_then(|options| {
        names.iter().find_map(|name| {
            options
                .components
                .iter()
                .find(|component| component.name == *name)
        })
    }) {
        return ComponentTarget::Registered {
            name: registered.name.clone(),
            declaration: session.own_location(registered.span),
            path: registered
                .import_source
                .as_deref()
                .and_then(|specifier| resolved_path(session, facts, specifier)),
            specifier: registered.import_source.clone(),
        };
    }
    if scope.is_own_name(tag) {
        return ComponentTarget::SelfReference;
    }
    ComponentTarget::Unresolved
}

/// The file the module `specifier` was found at.
fn resolved_path(
    session: &Session,
    facts: &FileAnalysisSnapshot,
    specifier: &str,
) -> Option<String> {
    let id = facts
        .imports
        .iter()
        .find(|import| import.source == specifier)?
        .resolved_canonical_id
        .as_deref()?;
    session.paths.external(id).map(str::to_owned)
}

fn pass_in(usage: &mut ComponentUsage, element: &TemplateElement) {
    for attribute in &element.attributes {
        usage.props.push(UsedProp {
            name: Some(attribute.name.clone()),
            name_range: byte_range(Span::new(attribute.span.start, attribute.name_end)),
            range: byte_range(attribute.span),
            value_range: attribute.value_span.map(byte_range),
            bound: attribute.is_dynamic,
        });
    }
    for directive in &element.directives {
        let range = byte_range(directive.span);
        let value_range = directive.expression_span.map(byte_range);
        match (directive.name.as_str(), directive.arg_span) {
            ("slot", _) => {}
            ("bind" | ".", Some(argument)) => usage.props.push(UsedProp {
                name: static_argument(directive),
                name_range: byte_range(argument),
                range,
                value_range,
                bound: true,
            }),
            ("on", Some(argument)) => usage.events.push(UsedEvent {
                name: static_argument(directive),
                name_range: byte_range(argument),
                range,
                handler_range: value_range,
                modifiers: directive.modifiers.clone(),
            }),
            (name, _) => {
                if name == "model" {
                    pass_in_model(usage, directive);
                }
                usage.directives.push(UsedDirective {
                    name: name.to_owned(),
                    argument: directive.argument.clone(),
                    modifiers: directive.modifiers.clone(),
                    range,
                    value_range,
                });
            }
        }
    }
}

/// `v-model` passes a prop and listens for its update, and passes what modifiers
/// it has in a second prop. One without an expression passes nothing, as in Vue.
fn pass_in_model(usage: &mut ComponentUsage, directive: &TemplateDirective) {
    let written = directive.expression.as_deref().unwrap_or_default();
    let Some(value) = directive
        .expression_span
        .filter(|_| !written.trim().is_empty())
    else {
        return;
    };
    let argument = directive.arg_span.filter(|argument| !argument.is_empty());
    let (name, event, name_span) = match argument {
        Some(argument) => {
            let name = static_argument(directive);
            let event = name
                .as_deref()
                .map(|name| format!("update:{}", camelize(name)));
            (name, event, argument)
        }
        None => (
            Some("modelValue".to_owned()),
            Some("update:modelValue".to_owned()),
            Span::new(directive.span.start, directive.name_end),
        ),
    };
    let name_range = byte_range(name_span);
    let range = byte_range(directive.span);
    let modifiers = directive.modifier_spans.first();
    if let Some((first, last)) = modifiers.zip(directive.modifier_spans.last()) {
        usage.props.push(UsedProp {
            name: name.as_deref().map(model_modifiers_prop_name),
            name_range: byte_range(Span::new(first.start, last.end)),
            range,
            value_range: None,
            bound: true,
        });
    }
    usage.props.push(UsedProp {
        name,
        name_range,
        range,
        value_range: Some(byte_range(value)),
        bound: true,
    });
    usage.events.push(UsedEvent {
        name: event,
        name_range,
        range,
        handler_range: None,
        modifiers: Vec::new(),
    });
}

/// The argument, unless an expression computes it.
fn static_argument(directive: &TemplateDirective) -> Option<String> {
    directive
        .argument
        .clone()
        .filter(|argument| !argument.starts_with('['))
}

fn filled_slots(
    session: &Session,
    template: &TemplateAnalysisSnapshot,
    index: usize,
) -> Vec<FilledSlot> {
    let element = &template.elements[index];
    if let Some(directive) = slot_directive(element) {
        return vec![filled_by(directive, element)];
    }
    let mut slots = Vec::new();
    let mut loose: Option<Span> = None;
    let mut add_loose = |span: Span| {
        loose = Some(loose.map_or(span, |so_far| {
            Span::new(so_far.start.min(span.start), so_far.end.max(span.end))
        }));
    };
    for child in &template.elements {
        if child.parent_index.map(|parent| parent as usize) != Some(index) {
            continue;
        }
        match slot_directive(child).filter(|_| child.tag == "template") {
            Some(directive) => slots.push(filled_by(directive, child)),
            None => add_loose(child.span),
        }
    }
    for segment in &element.text_children {
        match segment {
            TemplateTextSegment::Interpolation { span, .. } => add_loose(*span),
            TemplateTextSegment::Text { span, .. } => {
                let text = byte_range(*span).slice(&session.source);
                let kept = text.trim_start();
                if !kept.is_empty() {
                    let start = span.end - kept.len() as u32;
                    add_loose(Span::new(start, start + kept.trim_end().len() as u32));
                }
            }
        }
    }
    if let Some(content) = loose {
        slots.push(FilledSlot {
            name: Some("default".to_owned()),
            range: byte_range(content),
            content_range: byte_range(content),
        });
    }
    slots
}

fn slot_directive(element: &TemplateElement) -> Option<&TemplateDirective> {
    element
        .directives
        .iter()
        .find(|directive| directive.name == "slot")
}

fn filled_by(directive: &TemplateDirective, element: &TemplateElement) -> FilledSlot {
    FilledSlot {
        name: match directive.argument.as_deref() {
            None | Some("") => Some("default".to_owned()),
            Some(_) => static_argument(directive),
        },
        range: byte_range(directive.span),
        content_range: byte_range(Span::new(element.tag_span_end, element.content_end)),
    }
}

/// What the script binding a tag names refers to; `None` for a tag that names
/// none.
fn bound_target(
    session: &Session,
    facts: &FileAnalysisSnapshot,
    scope: &Scope,
    tag: &str,
) -> Option<ComponentTarget> {
    // `<Form.Input>` reads a member of the binding `Form`.
    let name = tag.split('.').next().unwrap_or(tag);
    let binding = scope.component(name)?;
    let import = facts
        .imports
        .iter()
        .filter(|_| binding.kind == BindingKind::Import)
        .find(|import| {
            import
                .bindings
                .iter()
                .any(|imported| imported.name == binding.name)
        });
    Some(match import {
        Some(import) => ComponentTarget::Import {
            binding: binding.clone(),
            specifier: import.source.clone(),
            path: resolved_path(session, facts, &import.source),
        },
        None => ComponentTarget::Script(binding.clone()),
    })
}
