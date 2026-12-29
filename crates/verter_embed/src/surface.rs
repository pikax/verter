//! The component's public surface.
//!
//! Which members exist, and whether they are required or have a default, is
//! the shared component metadata's answer. That answer has no source
//! positions, so each member is paired here with the place the script
//! analysis or the type resolver found it declared at.

use std::collections::HashMap;
use std::sync::Arc;

use oxc_allocator::Allocator;
use verter_compiler::svelte::template_inventory::SVELTE_UNSUPPORTED_CONSTRUCT;
use verter_macro_dto::model_modifiers_prop_name;
use verter_parser::utils::oxc::vue::parse_generic;
use verter_semantic::analysis::framework_facts::svelte::{
    SvelteScriptFacts, SvelteScriptSyntaxFacts,
};
use verter_session::framework::script_facts::ScriptFactEvidence;
use verter_session::typeinfo::{
    CanonicalSpan, TypeInfoQueryLevel, TypeInfoSurfaceMember, VueMacroSurfaceRequest,
};
use verter_session_query::analysis::component_meta::ComponentMetaAnalysis;
use verter_session_query::analysis::file_analysis::FileAnalysisSnapshot;
use verter_session_query::analysis::types::{
    AnalyzedMacro, AnalyzedMacroKind, AnalyzedPropField, AnalyzedSlotField,
};
use verter_span::{RelativeSpan, Span};
use verter_type_expr::facts::{ConstructorBindingEntry, RuntimeConstructorIdentity};
use verter_type_expr::MemberVisibility;

use crate::input::AnalyzeError;
use crate::location::Location;
use crate::model::{
    Block, BlockKind, ByteRange, ComponentName, ComponentSurface, DefaultValue, Diagnostic, Event,
    Exposed, Generic, Model, Prop, Severity, Slot, SlotProp,
};
use crate::session::{byte_range, internal, Session};
use crate::template::{Outlet, Template};

/// The surface, and what in the scripts keeps it from being complete.
pub(crate) fn surface(
    session: &Session,
    facts: &FileAnalysisSnapshot,
    blocks: &[Block],
    template: Option<&Template>,
) -> Result<(ComponentSurface, Vec<Diagnostic>), AnalyzeError> {
    let delivery = session
        .host
        .try_get_declared_component_meta(&session.paths.file)
        .map_err(|abort| internal(format!("component metadata: {abort:?}")))?;
    let mut surface = ComponentSurface {
        name: name(session, facts),
        models: models(session, facts),
        generics: generics(session, blocks),
        ..ComponentSurface::default()
    };
    let Some(delivery) = delivery else {
        return Ok((surface, Vec::new()));
    };
    let meta: &ComponentMetaAnalysis = delivery.analysis();
    let outlets = template.map_or_else(Vec::new, Template::outlets);
    let sites = if session.svelte {
        Sites::of_svelte(session, &outlets)
    } else {
        Sites::collect(session, facts, &outlets)
    };

    surface.complete = delivery.is_complete() && sites.open.is_empty();
    let problems = sites
        .open
        .iter()
        .map(|call| Diagnostic {
            severity: Severity::Error,
            code: SVELTE_UNSUPPORTED_CONSTRUCT.to_owned(),
            message: "neither a pattern nor a TypeScript type names every prop taken here"
                .to_owned(),
            range: byte_range(*call),
        })
        .collect();
    surface.props = meta
        .props
        .iter()
        .filter(|prop| !is_model_modifiers(&prop.name, &surface.models, &sites))
        .map(|prop| {
            let site = sites.props.get(&prop.name);
            Prop {
                name: prop.name.clone(),
                type_text: site.and_then(|site| site.type_text.clone()),
                required: prop.required,
                default: (prop.has_default || sites.defaults.contains_key(&prop.name)).then(|| {
                    DefaultValue {
                        text: prop
                            .default_value
                            .clone()
                            .or_else(|| sites.defaults.get(&prop.name).cloned()),
                    }
                }),
                declaration: site.and_then(Site::declaration),
            }
        })
        .collect();
    surface.events = meta
        .events
        .iter()
        .map(|event| {
            let site = sites.events.get(&event.name);
            Event {
                name: event.name.clone(),
                type_text: site.and_then(|site| site.type_text.clone()),
                declaration: site.and_then(Site::declaration),
            }
        })
        .collect();
    surface.slots = meta
        .slots
        .iter()
        .map(|slot| {
            let site = sites.slots.get(&slot.name);
            let types = sites.slot_props.get(&slot.name);
            Slot {
                name: slot.name.clone(),
                type_text: site.and_then(|site| site.type_text.clone()),
                required: slot.is_required,
                props: slot
                    .bindings
                    .iter()
                    .map(|binding| SlotProp {
                        name: binding.name.clone(),
                        type_text: types.and_then(|types| types.get(&binding.name).cloned()),
                    })
                    .collect(),
                declaration: site.and_then(Site::declaration),
            }
        })
        .collect();
    add_outlets(session, &outlets, &mut surface.slots);
    surface.exposed = meta
        .exposed
        .iter()
        .map(|member| {
            let site = sites.exposed.get(&member.name);
            Exposed {
                name: member.name.clone(),
                type_text: site.and_then(|site| site.type_text.clone()),
                declaration: site.and_then(Site::declaration),
            }
        })
        .collect();
    if surface.exposed.is_empty() {
        // The metadata lists `defineExpose` members only.
        surface.exposed = sites.exports;
    }
    if surface.exposed.is_empty() {
        surface.exposed = facts
            .options_api
            .iter()
            .flat_map(|options| &options.expose)
            .map(|field| Exposed {
                name: field.name.clone(),
                type_text: None,
                declaration: Some(session.own_location(field.span, &field.name)),
            })
            .collect();
    }
    Ok((surface, problems))
}

/// Whether a prop is the record of modifiers Vue adds beside a model, which
/// nobody declared.
fn is_model_modifiers(prop: &str, models: &[Model], sites: &Sites) -> bool {
    !sites.props.contains_key(prop)
        && models
            .iter()
            .any(|model| model_modifiers_prop_name(&model.name) == prop)
}

/// The `<slot>` elements: slots nothing else declares, and what an undeclared
/// slot hands to its content.
fn add_outlets(session: &Session, outlets: &[Outlet<'_>], slots: &mut Vec<Slot>) {
    for outlet in outlets {
        let index = slots
            .iter()
            .position(|slot| slot.name == outlet.name)
            .unwrap_or_else(|| {
                slots.push(Slot {
                    name: outlet.name.to_owned(),
                    type_text: None,
                    required: false,
                    props: Vec::new(),
                    declaration: Some(session.written(outlet.span, false)),
                });
                slots.len() - 1
            });
        let slot = &mut slots[index];
        for name in &outlet.props {
            if !slot.props.iter().any(|prop| prop.name == *name) {
                slot.props.push(SlotProp {
                    name: (*name).to_owned(),
                    type_text: None,
                });
            }
        }
    }
}

/// The file's base name, by which Vue names a component without a name.
pub(crate) fn file_name(session: &Session) -> Option<&str> {
    let file = session.path().rsplit('/').next()?;
    let (stem, _) = file.rsplit_once('.')?;
    (!stem.is_empty()).then_some(stem)
}

fn name(session: &Session, facts: &FileAnalysisSnapshot) -> Option<ComponentName> {
    let declared = facts
        .macros
        .iter()
        .find_map(|call| call.component_name.as_ref())
        .or_else(|| facts.options_api.as_ref()?.name.as_ref());
    match declared {
        Some(field) => Some(ComponentName {
            name: field.name.clone(),
            declaration: Some(session.own_location(field.span, &field.name)),
        }),
        None => Some(ComponentName {
            name: file_name(session)?.to_owned(),
            declaration: None,
        }),
    }
}

const DEFAULT_MODEL: &str = "modelValue";

fn models(session: &Session, facts: &FileAnalysisSnapshot) -> Vec<Model> {
    facts
        .macros
        .iter()
        .filter(|call| call.kind == AnalyzedMacroKind::DefineModel)
        .map(|call| {
            let value = call.prop_fields.first();
            Model {
                name: model_name(call).to_owned(),
                type_text: value.and_then(prop_type),
                required: value.is_some_and(|value| !value.is_optional),
                default: (!call.default_keys.is_empty() || !call.default_values.is_empty()).then(
                    || DefaultValue {
                        text: call
                            .default_values
                            .first()
                            .map(|default| default.value.clone()),
                    },
                ),
                declaration: session.written(call.span, false),
            }
        })
        .collect()
}

fn model_name(call: &AnalyzedMacro) -> &str {
    call.model_name.as_deref().unwrap_or(DEFAULT_MODEL)
}

/// Where the component declares its type parameters, without angle brackets.
pub(crate) fn generic_parameters<'b>(
    session: &Session,
    blocks: impl IntoIterator<Item = &'b Block>,
) -> Option<ByteRange> {
    let (kind, attribute) = if session.svelte {
        (BlockKind::Script, "generics")
    } else {
        (BlockKind::ScriptSetup, "generic")
    };
    let mut blocks = blocks.into_iter();
    let block = blocks.find(|block| block.kind == kind)?;
    block.attribute(attribute)?.value_range
}

fn generics(session: &Session, blocks: &[Block]) -> Vec<Generic> {
    let Some(range) = generic_parameters(session, blocks) else {
        return Vec::new();
    };
    let text = range.slice(&session.source);
    let allocator = Allocator::default();
    let slice = |span: RelativeSpan| text[span.start as usize..span.end as usize].to_owned();
    let offset = u32::try_from(range.start).expect("the source is smaller than 4 GiB");
    parse_generic(&allocator, text, offset)
        .params
        .iter()
        .map(|parameter| Generic {
            name: slice(parameter.name_span),
            constraint: parameter.constraint_span.map(slice),
            default: parameter.default_span.map(slice),
            declaration: session.written(
                Span::new(
                    offset + parameter.name_span.start,
                    offset + parameter.name_span.end,
                ),
                true,
            ),
        })
        .collect()
}

/// Where a member is written and with which type.
#[derive(Default)]
struct Site {
    location: Option<Location>,
    type_text: Option<String>,
    /// Whether another declaration makes the same member.
    is_shared: bool,
}

impl Site {
    fn declaration(&self) -> Option<Location> {
        let location = self.location.clone()?;
        Some(if self.is_shared {
            location.inexact()
        } else {
            location
        })
    }
}

type SiteMap = HashMap<String, Site>;

#[derive(Default)]
struct Sites {
    props: SiteMap,
    events: SiteMap,
    slots: SiteMap,
    exposed: SiteMap,
    /// Slot name to slot prop name to the prop's type.
    slot_props: HashMap<String, HashMap<String, String>>,
    /// The members a Svelte component exports, in source order.
    exports: Vec<Exposed>,
    /// Prop name to the default's text, where the metadata has none.
    defaults: HashMap<String, String>,
    /// The `$props()` calls that take props nothing names.
    open: Vec<Span>,
}

/// Earlier sources win; later ones fill what is still missing.
fn add(sites: &mut SiteMap, name: &str, site: Site) {
    let known = sites.entry(name.to_owned()).or_default();
    known.is_shared |= site.is_shared;
    if known.location.is_none() {
        known.location = site.location;
    }
    if known.type_text.is_none() {
        known.type_text = site.type_text;
    }
}

impl Sites {
    fn collect(session: &Session, facts: &FileAnalysisSnapshot, outlets: &[Outlet<'_>]) -> Self {
        let mut sites = Self::default();
        for call in facts.macros.iter() {
            sites.add_written_members(session, call);
        }
        for (index, call) in facts.macros.iter().enumerate() {
            if call.is_type_based {
                sites.add_resolved_members(session, index, call);
            }
        }
        if let Some(options) = &facts.options_api {
            for prop in &options.props {
                let type_text = prop
                    .type_annotation
                    .clone()
                    .or_else(|| constructors(&prop.constructor_bindings))
                    .or_else(|| prop.type_constructor.clone());
                add(
                    &mut sites.props,
                    &prop.name,
                    here(session, prop.span, &prop.name, type_text),
                );
            }
            for event in &options.emits {
                let site = here(session, event.span, &event.name, event.payload_type.clone());
                add(&mut sites.events, &event.name, site);
            }
        }
        // A model declares its prop and event at its call, beside a declaration
        // that the props or the emits have for them.
        for call in facts.macros.iter() {
            if call.kind == AnalyzedMacroKind::DefineModel {
                let name = model_name(call);
                let type_text = call.prop_fields.first().and_then(prop_type);
                let declare = |sites: &mut SiteMap, name: &str, type_text| {
                    let site = Site {
                        location: Some(session.written(call.span, false)),
                        type_text,
                        is_shared: sites.contains_key(name),
                    };
                    add(sites, name, site);
                };
                declare(&mut sites.props, name, type_text);
                declare(&mut sites.events, &format!("update:{name}"), None);
                // Vue declares a prop for its modifiers. The model called `model`
                // also gets the one of the default model.
                let default = (name == "model").then_some(DEFAULT_MODEL);
                for model in std::iter::once(name).chain(default) {
                    let modifiers = model_modifiers_prop_name(model);
                    if let Some(site) = sites.props.get_mut(&modifiers) {
                        site.is_shared = true;
                    }
                }
            }
        }
        for outlet in outlets {
            add(&mut sites.slots, outlet.name, outlet_site(session, outlet));
        }
        sites
    }

    fn of_svelte(session: &Session, outlets: &[Outlet<'_>]) -> Self {
        let mut sites = Self::default();
        let file = &session.paths.file;
        let mut takes_any_name = false;
        let mut declared_props = 0;
        if let Ok(declared) = session.host.svelte_declared_surfaces(file) {
            let props = declared.props.as_ref();
            takes_any_name = props.is_some_and(|props| props.has_index_signature);
            declared_props = props.map_or(0, |props| props.members.len());
            for member in declared.props.iter().flat_map(|props| props.members.iter()) {
                if let Some(name) = member.published_name() {
                    // A snippet is a prop, a callback prop an event: the
                    // metadata says which of them a member is.
                    add(&mut sites.props, &name, member_site(session, member, &name));
                    add(&mut sites.slots, &name, member_site(session, member, &name));
                    add(
                        &mut sites.events,
                        &name,
                        member_site(session, member, &name),
                    );
                }
            }
            for member in declared
                .events
                .iter()
                .flat_map(|events| events.members.iter())
            {
                if let Some(name) = member.published_name() {
                    add(
                        &mut sites.events,
                        &name,
                        member_site(session, member, &name),
                    );
                }
            }
        }
        if let Some(syntax) = svelte_syntax(&session.host.resolve_svelte_script_facts(file)) {
            for default in syntax.prop_defaults.iter() {
                sites
                    .defaults
                    .insert(default.key.clone(), default.value.clone());
            }
            // A type that lists no name (`Record<string, unknown>`) says as
            // little about the rest as no type.
            let names_none = syntax.props_type.is_none() || declared_props == 0;
            for call in syntax.props_calls().iter() {
                if takes_any_name || call.has_rest && names_none {
                    sites.open.push(call.call_span);
                }
                for key in &call.public_keys {
                    let mut site = here(session, key.span, &key.name, None);
                    // The type declares the name as well, only not known where.
                    let typed = sites.props.get(&key.name);
                    site.is_shared = typed.is_some_and(|site| site.location.is_none());
                    add(&mut sites.props, &key.name, site);
                }
            }
            for prop in syntax.legacy_props.iter() {
                let site = here(session, prop.name_span, &prop.name, prop.type_text.clone());
                add(&mut sites.props, &prop.name, site);
                if let Some(text) = &prop.default_value {
                    sites.defaults.insert(prop.name.clone(), text.clone());
                }
            }
            for export in syntax.instance_exports.iter() {
                sites.exports.push(Exposed {
                    name: export.exported_name.clone(),
                    type_text: export.type_text.clone(),
                    declaration: Some(
                        session.own_location(export.source_span, &export.exported_name),
                    ),
                });
            }
        }
        for outlet in outlets {
            add(&mut sites.slots, outlet.name, outlet_site(session, outlet));
        }
        sites
    }

    /// Members spelled out in the macro call or in a type of the same file.
    fn add_written_members(&mut self, session: &Session, call: &AnalyzedMacro) {
        if call.kind == AnalyzedMacroKind::DefineProps {
            for prop in &call.prop_fields {
                let site = here(session, prop.span, &prop.name, prop_type(prop));
                add(&mut self.props, &prop.name, site);
            }
        }
        for event in &call.emit_fields {
            let site = here(session, event.span, &event.name, event.payload_type.clone());
            add(&mut self.events, &event.name, site);
        }
        for slot in &call.slot_fields {
            let site = here(session, slot.span, &slot.name, None);
            add(&mut self.slots, &slot.name, site);
        }
        self.add_slot_props(&call.slot_fields);
        for member in &call.expose_fields {
            let site = here(session, member.span.unwrap_or_default(), &member.name, None);
            add(&mut self.exposed, &member.name, site);
        }
    }

    /// Members the type resolver finds, in this file or another.
    fn add_resolved_members(&mut self, session: &Session, index: usize, call: &AnalyzedMacro) {
        let request = VueMacroSurfaceRequest {
            owner_canonical: Arc::from(session.paths.file.as_str()),
            macro_index: index,
            macro_kind: call.kind,
            root_identity: Default::default(),
            level: TypeInfoQueryLevel::FullMetadata,
        };
        let sites = match call.kind {
            AnalyzedMacroKind::DefineProps => &mut self.props,
            AnalyzedMacroKind::DefineEmits => &mut self.events,
            AnalyzedMacroKind::DefineSlots => &mut self.slots,
            AnalyzedMacroKind::DefineExpose => &mut self.exposed,
            _ => return,
        };
        let Ok(Some(resolved)) = session.host.resolve_vue_macro_surface(&request) else {
            return;
        };
        for member in resolved.surface.members.iter() {
            if member.visibility != MemberVisibility::Public {
                continue;
            }
            if let Some(name) = member.published_name() {
                add(sites, &name, member_site(session, member, &name));
            }
        }
        match call.kind {
            AnalyzedMacroKind::DefineEmits => {
                let Ok(rows) = session.host.vue_macro_dtos(&request) else {
                    return;
                };
                for event in rows.emit_fields() {
                    // A row names its signature by span only; the signature
                    // says which file that is.
                    let signature = resolved
                        .surface
                        .call_signatures
                        .iter()
                        .filter_map(|signature| signature.signature_span.as_ref())
                        .find(|signature| signature.span == event.span);
                    let site = Site {
                        location: signature
                            .and_then(|at| session.location(&at.file, at.span, &event.name)),
                        type_text: event.payload_type.clone(),
                        is_shared: false,
                    };
                    add(&mut self.events, &event.name, site);
                }
            }
            AnalyzedMacroKind::DefineSlots => {
                if let Ok(rows) = session.host.vue_macro_dtos(&request) {
                    self.add_slot_props(rows.slot_fields());
                }
            }
            _ => {}
        }
    }

    fn add_slot_props(&mut self, slots: &[AnalyzedSlotField]) {
        for slot in slots {
            for binding in &slot.bindings {
                if let Some(text) = &binding.type_annotation {
                    self.slot_props
                        .entry(slot.name.clone())
                        .or_default()
                        .entry(binding.name.clone())
                        .or_insert_with(|| text.clone());
                }
            }
        }
    }
}

fn here(session: &Session, span: Span, name: &str, type_text: Option<String>) -> Site {
    Site {
        // The empty default span stands for "not written in this file".
        location: (span != Span::default()).then(|| session.own_location(span, name)),
        type_text,
        is_shared: false,
    }
}

/// A `<slot>` element, which declares its slot as a whole.
fn outlet_site(session: &Session, outlet: &Outlet<'_>) -> Site {
    Site {
        location: Some(session.written(outlet.span, false)),
        type_text: None,
        is_shared: false,
    }
}

fn member_site(session: &Session, member: &TypeInfoSurfaceMember, name: &str) -> Site {
    let text = |at: &CanonicalSpan| {
        let text = session.text_of(&at.file)?;
        text.get(at.span.start as usize..at.span.end as usize)
            .map(str::to_owned)
    };
    let type_text = match &member.type_annotation_span {
        Some(at) => text(at),
        None => method_signature(member).as_ref().and_then(text),
    };
    Site {
        location: member
            .name_span
            .as_ref()
            .and_then(|at| session.location(&at.file, at.span, name)),
        type_text: type_text.map(|text| {
            let text = text.trim();
            let text = text.strip_prefix('?').unwrap_or(text);
            text.trim_end_matches([';', ',']).trim().to_owned()
        }),
        is_shared: member.origin.is_shared,
    }
}

/// `(id: number): void` of the method member `select(id: number): void`.
fn method_signature(member: &TypeInfoSurfaceMember) -> Option<CanonicalSpan> {
    member.method_kind.as_ref()?;
    let name = member.name_span.as_ref()?;
    let whole = member.origin.declaration_span.as_ref()?;
    (name.file == whole.file && name.span.end < whole.span.end).then(|| CanonicalSpan {
        file: Arc::clone(&whole.file),
        span: Span::new(name.span.end, whole.span.end),
    })
}

fn prop_type(prop: &AnalyzedPropField) -> Option<String> {
    // Beside constructors, the annotation is their TypeScript equivalent and
    // not what the author wrote.
    constructors(&prop.constructor_bindings).or_else(|| prop.type_annotation.clone())
}

/// `String` or `[String, Number]`; `None` unless every entry is a name.
fn constructors(entries: &[ConstructorBindingEntry]) -> Option<String> {
    let names = entries
        .iter()
        .map(|entry| {
            Some(match &entry.identity {
                RuntimeConstructorIdentity::String => "String",
                RuntimeConstructorIdentity::Number => "Number",
                RuntimeConstructorIdentity::Boolean => "Boolean",
                RuntimeConstructorIdentity::Array => "Array",
                RuntimeConstructorIdentity::Object => "Object",
                RuntimeConstructorIdentity::Function => "Function",
                RuntimeConstructorIdentity::Symbol => "Symbol",
                RuntimeConstructorIdentity::Date => "Date",
                RuntimeConstructorIdentity::RegExp => "RegExp",
                RuntimeConstructorIdentity::Promise => "Promise",
                RuntimeConstructorIdentity::NullLiteral => "null",
                RuntimeConstructorIdentity::Other(name) => name,
                RuntimeConstructorIdentity::Unclassifiable => return None,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    match names.as_slice() {
        [] => None,
        [name] => Some((*name).to_owned()),
        names => Some(format!("[{}]", names.join(", "))),
    }
}

/// What the scripts of a Svelte component say, where all of it was read.
pub(crate) fn svelte_syntax(
    evidence: &ScriptFactEvidence<SvelteScriptFacts>,
) -> Option<&SvelteScriptSyntaxFacts> {
    match evidence {
        ScriptFactEvidence::Exact(exact) => Some(exact.facts().syntax()),
        ScriptFactEvidence::Partial(partial) => partial.exact_syntax(),
        ScriptFactEvidence::Unavailable(_) | ScriptFactEvidence::NotApplicable(_) => None,
    }
}
