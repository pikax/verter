//! The components a template uses, and what each usage passes in.

use verter_compiler::builtin_component;
use verter_session_query::analysis::file_analysis::FileAnalysisSnapshot;
use verter_session_query::analysis::template::{
    TemplateAnalysisSnapshot, TemplateDirective, TemplateElement, TemplateTextSegment,
};
use verter_span::Span;

use crate::model::{
    BindingKind, ByteRange, ComponentTarget, ComponentUsage, FilledSlot, UsedDirective, UsedEvent,
    UsedProp,
};
use crate::references::{spellings, Scope};
use crate::session::{byte_range, Session};

pub(crate) fn usages(
    session: &Session,
    facts: &FileAnalysisSnapshot,
    template: &TemplateAnalysisSnapshot,
    scope: &Scope,
) -> Vec<ComponentUsage> {
    let mut usages: Vec<_> = template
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
        .collect();
    usages.sort_by_key(|usage| usage.range);
    usages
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
    // `<Form.Input>` reads a member of the binding `Form`.
    let name = tag.split('.').next().unwrap_or(tag);
    if let Some(binding) = scope.component(name) {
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
        return match import {
            Some(import) => ComponentTarget::Import {
                binding: binding.clone(),
                specifier: import.source.clone(),
                path: resolved_path(session, facts, &import.source),
            },
            None => ComponentTarget::Script(binding.clone()),
        };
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
            (name, _) => usage.directives.push(UsedDirective {
                name: name.to_owned(),
                argument: directive.argument.clone(),
                modifiers: directive.modifiers.clone(),
                range,
                value_range,
            }),
        }
    }
    usage.props.sort_by_key(|prop| prop.range);
    usage.events.sort_by_key(|event| event.range);
    usage.directives.sort_by_key(|directive| directive.range);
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
    slots.sort_by_key(|slot| slot.range);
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
