//! Which declaration of a child component a use of it in a template means:
//! `:title` on a component tag means the child's prop `title`, `@save` its
//! event, `#header` its slot.
//!
//! Everything here reads per-file analysis records only. Finding the child's
//! file, and presenting the spans, is left to the caller.

use crate::analysis::file_analysis::FileAnalysisSnapshot;
use crate::analysis::template::{
    TemplateAnalysisSnapshot, TemplateComponentUsage, TemplateSlotName,
};
use crate::analysis::types::{AnalyzedMacro, AnalyzedMacroKind};
use verter_span::Span;

/// A place in a template that names a member of a child component.
#[derive(Debug, Clone, PartialEq)]
pub struct ContractUse<'a> {
    /// The use of the child component the member belongs to.
    pub component: &'a TemplateComponentUsage,
    pub member: ContractMember,
}

/// A member of a component's public contract, as a template names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractMember {
    Prop {
        /// The name in camel case.
        name: String,
        name_span: Span,
        /// `:title` without a value, which also reads a binding `title`.
        is_shorthand: bool,
    },
    Event {
        name: String,
    },
    /// The argument of a `v-model`, or `modelValue` for one without.
    Model {
        name: String,
    },
    Slot {
        name: String,
    },
    /// A property a slot hands to its content.
    SlotBinding {
        slot: String,
        name: String,
    },
}

/// The name of the model a `v-model` without an argument binds.
const DEFAULT_MODEL: &str = "modelValue";
/// The name of the slot content without a name goes to.
const DEFAULT_SLOT: &str = "default";

/// The member of a child component that is named at `offset`.
pub fn contract_use_at<'a>(
    template: &'a TemplateAnalysisSnapshot,
    offset: u32,
) -> Option<ContractUse<'a>> {
    let within = |span: Span| (span.start..span.end).contains(&offset);
    // Opening tags do not nest, so at most one holds the offset.
    let element = template
        .elements
        .iter()
        .find(|element| (element.span.start..element.tag_span_end).contains(&offset))?;
    // `<template #header>` names a slot of the component around it.
    let owner = if element.tag == "template" {
        template.elements.get(element.parent_index? as usize)?
    } else {
        element
    };
    let component = template
        .components
        .get(owner.component_usage_index? as usize)?;
    let used = |member| Some(ContractUse { component, member });

    if element.is_component {
        if let Some(prop) = component.props.iter().find(|prop| within(prop.name_span)) {
            return used(ContractMember::Prop {
                name: prop.name.clone(),
                name_span: prop.name_span,
                is_shorthand: prop.is_shorthand,
            });
        }
    }

    for directive in &element.directives {
        let on_argument = directive.arg_span.is_some_and(within);
        let argument_or = |default: &str| {
            directive
                .argument
                .clone()
                .unwrap_or_else(|| default.to_owned())
        };
        match directive.name.as_str() {
            "on" if on_argument => {
                let name = directive.argument.clone()?;
                return used(ContractMember::Event { name });
            }
            "model"
                if on_argument
                    || (directive.argument.is_none()
                        && (directive.span.start..directive.name_end).contains(&offset)) =>
            {
                return used(ContractMember::Model {
                    name: argument_or(DEFAULT_MODEL),
                });
            }
            "slot" if on_argument => {
                return used(ContractMember::Slot {
                    name: argument_or(DEFAULT_SLOT),
                });
            }
            "slot" => {
                if let Some(name) = slot_name_at(template, offset)
                    .filter(|_| directive.expression_span.is_some_and(within))
                    .and_then(|name| name.property.clone())
                {
                    return used(ContractMember::SlotBinding {
                        slot: argument_or(DEFAULT_SLOT),
                        name,
                    });
                }
            }
            _ => {}
        }
    }
    None
}

/// The name at `offset` that the parameter of a `v-slot` only declares, such
/// as `local` in `{ title: local }`: it is a name of this template and leads
/// to itself. `name` in `{ user: { name } }` also reads a property, whose
/// declaration only a type provider knows.
pub fn slot_local_at(template: &TemplateAnalysisSnapshot, offset: u32) -> Option<Span> {
    slot_name_at(template, offset)
        .filter(|name| name.property.is_none())
        .map(|name| name.span)
        .filter(|name| template.names.contains(name))
}

fn slot_name_at(template: &TemplateAnalysisSnapshot, offset: u32) -> Option<&TemplateSlotName> {
    let mut names = template.slot_names.iter();
    names.find(|name| (name.span.start..name.span.end).contains(&offset))
}

/// Where `child` declares `member`, best match first. Empty when its own file
/// has no declaration of it.
pub fn declarations(child: &FileAnalysisSnapshot, member: &ContractMember) -> Vec<Span> {
    let mut found = match member {
        ContractMember::Prop { name, .. } => prop(child, name)
            .or_else(|| model(child, name))
            .into_iter()
            .collect(),
        ContractMember::Event { name } => event(child, name),
        ContractMember::Model { name } => match model(child, name) {
            Some(model) => vec![model],
            None => prop(child, name)
                .into_iter()
                .chain(best_match(&format!("update:{name}"), authored_emits(child)))
                .collect(),
        },
        ContractMember::Slot { name } => slot(child, name).into_iter().collect(),
        ContractMember::SlotBinding { slot, name } => {
            slot_binding(child, slot, name).into_iter().collect()
        }
    };
    let mut seen = Vec::with_capacity(found.len());
    found.retain(|span| {
        let new = is_written(*span) && !seen.contains(span);
        seen.push(*span);
        new
    });
    found
}

/// `member` of a slot under the name `child` has for a slot that differs from
/// it in spelling only, such as `rowItem` for `row-item`.
///
/// To Vue these are two slots, and content for one never shows in the other. It
/// is likely what was meant, which is enough to lead a reader there, and never
/// enough to call it the declaration or to rename it.
pub fn slot_spelled_alike(
    child: &FileAnalysisSnapshot,
    member: &ContractMember,
) -> Option<ContractMember> {
    let requested = match member {
        ContractMember::Slot { name } => name,
        ContractMember::SlotBinding { slot, .. } => slot,
        _ => return None,
    };
    let alike = |(name, span): (&str, Span)| {
        (name_match_rank(requested, name) == Some(1)).then(|| (1, span, name.to_owned()))
    };
    let (_, _, found) = select_best_ranked_candidate(typed_slots(child).filter_map(alike))
        .or_else(|| select_best_ranked_candidate(slot_outlets(child).filter_map(alike)))?;
    Some(match member {
        ContractMember::SlotBinding { name, .. } => ContractMember::SlotBinding {
            slot: found,
            name: name.clone(),
        },
        _ => ContractMember::Slot { name: found },
    })
}

/// Where a macro of `child` declares the prop `name`.
///
/// Unlike [`declarations`], this never answers with a derived record: it is
/// the declaration a rename of the prop may rewrite.
pub fn macro_prop_declaration(child: &FileAnalysisSnapshot, name: &str) -> Option<Span> {
    best_match(
        name,
        child
            .macros
            .iter()
            .flat_map(|mac| &mac.prop_fields)
            .map(|field| (field.name.as_str(), field.span)),
    )
}

fn prop(child: &FileAnalysisSnapshot, name: &str) -> Option<Span> {
    macro_prop_declaration(child, name)
        .or_else(|| {
            let props = child.options_api.iter().flat_map(|options| &options.props);
            best_match(name, props.map(|prop| (prop.name.as_str(), prop.span)))
        })
        .or_else(|| best_match(name, template_props(child)))
}

fn model(child: &FileAnalysisSnapshot, name: &str) -> Option<Span> {
    best_match(
        name,
        macros_of(child, AnalyzedMacroKind::DefineModel)
            .map(|mac| (mac.model_name.as_deref().unwrap_or(DEFAULT_MODEL), mac.span)),
    )
}

/// The emits that declare the event, then the props that take a listener of it.
fn event(child: &FileAnalysisSnapshot, name: &str) -> Vec<Span> {
    let declared = child
        .template
        .iter()
        .flat_map(|template| &template.emit_definitions)
        .filter(|emit| emit.is_declared)
        .map(|emit| (emit.event_name.as_str(), emit.span));
    let mut emits: Vec<(u8, u32, u32)> = authored_emits(child)
        .chain(declared)
        .filter_map(|(emitted, span)| {
            name_match_rank(name, emitted).map(|rank| (rank, span.start, span.end))
        })
        .collect();
    emits.sort_unstable();

    let listeners = listener_prop_candidates(name);
    let mut props: Vec<(usize, u32, u32)> = child
        .macros
        .iter()
        .flat_map(|mac| &mac.prop_fields)
        .map(|field| (field.name.as_str(), field.span))
        .chain(template_props(child))
        .filter_map(|(prop, span)| {
            let rank = listeners.iter().position(|listener| listener == prop)?;
            Some((rank, span.start, span.end))
        })
        .collect();
    props.sort_unstable();

    // `defineModel` declares its event without writing its name.
    let updated = name
        .strip_prefix("update:")
        .and_then(|model_name| model(child, model_name));

    emits
        .into_iter()
        .map(|(_, start, end)| Span { start, end })
        .chain(updated)
        .chain(props.into_iter().map(|(_, start, end)| Span { start, end }))
        .collect()
}

fn slot(child: &FileAnalysisSnapshot, name: &str) -> Option<Span> {
    let first = |slots: &mut dyn Iterator<Item = (&str, Span)>| {
        let named = slots.filter(|(slot, span)| *slot == name && is_written(*span));
        named
            .map(|(_, span)| span)
            .min_by_key(|span| (span.start, span.end))
    };
    first(&mut typed_slots(child)).or_else(|| first(&mut slot_outlets(child)))
}

/// A slot and a name it hands over are keys of a type and match exactly.
fn slot_binding(child: &FileAnalysisSnapshot, slot: &str, name: &str) -> Option<Span> {
    let field = macros_of(child, AnalyzedMacroKind::DefineSlots)
        .flat_map(|mac| &mac.slot_fields)
        .filter(|field| field.name == slot)
        .min_by_key(|field| (field.span.start, field.span.end))?;
    let binding = field.bindings.iter().find(|binding| binding.name == name)?;
    Some(binding.span)
}

fn typed_slots(child: &FileAnalysisSnapshot) -> impl Iterator<Item = (&str, Span)> {
    macros_of(child, AnalyzedMacroKind::DefineSlots)
        .flat_map(|mac| &mac.slot_fields)
        .map(|slot| (slot.name.as_str(), slot.span))
}

/// The `<slot>` elements in the template of `child`.
fn slot_outlets(child: &FileAnalysisSnapshot) -> impl Iterator<Item = (&str, Span)> {
    child
        .template
        .iter()
        .flat_map(|template| &template.defined_slots)
        .map(|slot| (slot.name.as_str(), slot.span))
}

fn macros_of(
    child: &FileAnalysisSnapshot,
    kind: AnalyzedMacroKind,
) -> impl Iterator<Item = &AnalyzedMacro> {
    child.macros.iter().filter(move |mac| mac.kind == kind)
}

/// The events the script declares, in `defineEmits` or the `emits` option.
fn authored_emits(child: &FileAnalysisSnapshot) -> impl Iterator<Item = (&str, Span)> {
    let options = child.options_api.iter().flat_map(|options| &options.emits);
    macros_of(child, AnalyzedMacroKind::DefineEmits)
        .flat_map(|mac| &mac.emit_fields)
        .chain(options)
        .map(|emit| (emit.name.as_str(), emit.span))
}

fn template_props(child: &FileAnalysisSnapshot) -> impl Iterator<Item = (&str, Span)> {
    child
        .template
        .iter()
        .flat_map(|template| &template.prop_definitions)
        .map(|prop| (prop.name.as_str(), prop.span))
}

/// An empty span at the start of the file stands for "not in this file".
fn is_written(span: Span) -> bool {
    span.start != 0 || span.end != 0
}

fn best_match<'a>(
    name: &str,
    candidates: impl IntoIterator<Item = (&'a str, Span)>,
) -> Option<Span> {
    select_best_ranked_candidate(
        candidates
            .into_iter()
            .filter(|(_, span)| is_written(*span))
            .filter_map(|(candidate, span)| {
                name_match_rank(name, candidate).map(|rank| (rank, span, ()))
            }),
    )
    .map(|(_, span, ())| span)
}

/// Rank an authored template attribute / directive arg name against a declaration
/// name. Exact match wins; otherwise kebab ↔ camel equivalence (Vue's HTML-case
/// contract) ranks as a secondary hit. This holds for props and events; a slot
/// is matched by its exact name, see [`slot_spelled_alike`].
pub fn name_match_rank(requested: &str, candidate: &str) -> Option<u8> {
    if requested == candidate {
        return Some(0);
    }

    (camelized(requested) == camelized(candidate)).then_some(1)
}

/// Select the best-matching candidate by `(rank, span)`: lowest rank wins and
/// equal ranks fall to the earliest span. The candidate `value` rides along so
/// a caller can keep a borrowed field instead of re-looking it up.
pub fn select_best_ranked_candidate<T>(
    candidates: impl IntoIterator<Item = (u8, Span, T)>,
) -> Option<(u8, Span, T)> {
    // Of equal candidates `min_by_key` keeps the first.
    candidates
        .into_iter()
        .min_by_key(|(rank, span, _)| (*rank, span.start, span.end))
}

/// The props that take a listener of `event`, best match first: `onSave` for
/// `save`, and `onRowSelect` and `onRow-select` for `row-select`.
pub fn listener_prop_candidates(event: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    for variant in [event.to_owned(), camelized(event), hyphenated(event)] {
        let mut chars = variant.chars();
        let Some(first) = chars.next() else { continue };
        let candidate = format!("on{}{}", first.to_uppercase(), chars.as_str());
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }
    candidates
}

/// `row-select` as `rowSelect`. In `update:row-id` the two sides are separate
/// names; what follows a second colon belongs to the second.
pub(crate) fn camelized(name: &str) -> String {
    per_segment(name, |segment, out| {
        let mut capitalize_next = false;
        for ch in segment.chars() {
            if ch == '-' {
                capitalize_next = true;
            } else if std::mem::take(&mut capitalize_next) {
                out.extend(ch.to_uppercase());
            } else {
                out.push(ch);
            }
        }
    })
}

/// `rowSelect` as `row-select`, likewise.
fn hyphenated(name: &str) -> String {
    per_segment(name, |segment, out| {
        for (index, ch) in segment.chars().enumerate() {
            if ch.is_ascii_uppercase() && index > 0 {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        }
    })
}

fn per_segment(name: &str, write: impl Fn(&str, &mut String)) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (index, segment) in name.splitn(2, ':').enumerate() {
        if index > 0 {
            out.push(':');
        }
        write(segment, &mut out);
    }
    out
}

#[cfg(test)]
#[path = "component_contract_tests.rs"]
mod tests;
