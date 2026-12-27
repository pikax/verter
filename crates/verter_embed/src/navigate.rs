//! From a position in a template to what is named there.

use std::sync::Arc;

use verter_parser::utils::oxc::names::is_name;
use verter_session::NativeExportRead;
use verter_session_query::analysis::component_contract::{
    contract_use_at, declarations, listener_prop_candidates, name_match_rank, slot_local_at,
    ContractMember,
};
use verter_session_query::analysis::file_analysis::FileAnalysisSnapshot;
use verter_session_query::analysis::template_directives;
use verter_session_query::analysis::types::{
    AnalyzedImportBinding, AnalyzedMacroKind, ImportBindingKind,
};
use verter_session_query::retention::heap_size::OwnedValue;
use verter_span::Span;

use crate::blocks::blocks;
use crate::input::{AnalyzeError, ComponentInput, FileAccess, RequestedFile};
use crate::location::Location;
use crate::model::{
    BindingKind, Block, ByteRange, ComponentSurface, ComponentTarget, ComponentUsage,
    ReferenceTarget, ScriptBinding,
};
use crate::paths::ProjectPaths;
use crate::references::Scope;
use crate::session::{byte_range, Session};
use crate::support::ComponentLanguage;
use crate::surface::surface;
use crate::template::Template;
use crate::type_host::{
    Answer, Declaration, Query, RequestOptions, TypeHost, TypeHostError, Unavailable,
};
use crate::usages::usages;

/// What [`navigate`] may use beside the files.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct NavigateOptions<'a> {
    types: Option<&'a TypeHost>,
    request: RequestOptions,
}

impl<'a> NavigateOptions<'a> {
    /// The component's own bindings and declarations only.
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask `host` as well. It must have the same project: a relative path of
    /// the component is taken as relative to the host's root, and a host with
    /// other text for the component answers [`Unavailable::OtherText`].
    #[must_use]
    pub fn with_types(mut self, host: &'a TypeHost) -> Self {
        self.types = Some(host);
        self
    }

    /// How long the type host may take.
    #[must_use]
    pub fn with_request(mut self, request: RequestOptions) -> Self {
        self.request = request;
        self
    }
}

/// What a position names.
///
/// Returned by [`navigate`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Navigation {
    /// The declarations, each once, nearest first. Empty when the position
    /// names nothing, or something whose declaration is not known.
    pub targets: Vec<NavigationTarget>,
    /// What came of asking the type host. Whatever it is, the targets found
    /// without it are among `targets`.
    pub types: TypeAnswer,
    /// Every path asked for through [`FileAccess`], in path order. What the
    /// type host asked its own files for is not among them.
    pub requested_files: Vec<RequestedFile>,
}

/// One declaration a position leads to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct NavigationTarget {
    pub kind: TargetKind,
    /// The declared name. A component has no name of its own in its file, so
    /// this is the empty range at the file's start.
    pub location: Location,
    /// The whole declaration, in the same file, where it is known. For a
    /// component, the whole file.
    pub extent: Option<ByteRange>,
    pub resolved_by: ResolvedBy,
}

/// What a [`NavigationTarget`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TargetKind {
    /// A name a script declares, in the component or in the module it is
    /// imported from.
    Binding,
    /// A name the template declares, such as a `v-for` alias.
    TemplateBinding,
    /// A component file.
    Component,
    Prop,
    Event,
    /// A prop and its `update:` event, declared as one.
    Model,
    Slot,
    /// A value a slot hands to its content.
    SlotProp,
    /// Something else: the macro call `$props`, `$emit` or `$slots` stands
    /// for, or a declaration only the type host knows.
    Declaration,
}

/// How a [`NavigationTarget`] was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ResolvedBy {
    /// By the names in scope, the imports, and what the components declare.
    Bindings,
    /// By the type host.
    TypeHost,
}

/// What came of asking the type host.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TypeAnswer {
    /// No type host was given.
    NotAsked,
    /// It answered; its targets are among the others.
    Answered,
    /// It does not answer for this language of components, or for what is at
    /// the position.
    Unsupported,
    /// It could not be asked about the position.
    Unavailable(Unavailable),
    /// The request failed.
    Failed(TypeHostError),
}

/// Find the declarations of what stands at byte `offset` of the component.
///
/// In a template that is an identifier, a component's tag, a prop, an event, a
/// slot, or the name or argument of a directive. Each leads to the binding of
/// the script or the template, or to the component, prop, event or slot in the
/// file that declares it. A name in a script is looked up by the type host
/// only.
///
/// ```
/// use verter_embed::{navigate, ComponentInput, NavigateOptions, NoFiles, TargetKind};
///
/// let source = "<script setup>\nconst msg = 'hi'\n</script>\n<template>{{ msg }}</template>\n";
/// let offset = source.rfind("msg").unwrap();
/// let input = ComponentInput::new("Hello.vue", source);
/// let found = navigate(&input, offset, NoFiles, &NavigateOptions::new())?;
///
/// assert_eq!(found.targets[0].kind, TargetKind::Binding);
/// let declared = found.targets[0].location.original().unwrap();
/// assert_eq!(declared.range.start, source.find("msg").unwrap());
/// # Ok::<(), verter_embed::AnalyzeError>(())
/// ```
///
/// # Errors
///
/// When the input is not a component Verter can read, or no character of it
/// starts at `offset`. A type host that fails is no error: see
/// [`Navigation::types`].
pub fn navigate(
    input: &ComponentInput<'_>,
    offset: usize,
    files: impl FileAccess + 'static,
    options: &NavigateOptions<'_>,
) -> Result<Navigation, AnalyzeError> {
    let session = Session::open(input, Arc::new(files))?;
    if offset >= session.source.len() || !session.source.is_char_boundary(offset) {
        return Err(AnalyzeError::InvalidOffset { offset });
    }
    let component = Component::read(session)?;
    let mut targets = Vec::new();
    for target in component.targets_at(offset) {
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    let types = match options.types {
        Some(host) => ask(
            &component.session,
            offset,
            host,
            &options.request,
            &mut targets,
        ),
        None => TypeAnswer::NotAsked,
    };
    Ok(Navigation {
        targets,
        types,
        // Last: every step above may ask for a file.
        requested_files: component.session.requested_files(),
    })
}

/// Add what `host` knows about the position to `targets`.
fn ask(
    session: &Session,
    offset: usize,
    host: &TypeHost,
    request: &RequestOptions,
    targets: &mut Vec<NavigationTarget>,
) -> TypeAnswer {
    let query = Query::definition(session.path(), offset).of_source(Arc::clone(&session.source));
    let declared = match host.query_one(&query, request) {
        Ok(Answer::Definition(declared)) => declared,
        Ok(Answer::Unavailable(why)) => return TypeAnswer::Unavailable(why),
        Ok(_) => return TypeAnswer::Unsupported,
        Err(error) => return TypeAnswer::Failed(error),
    };
    for Declaration { name, range } in declared {
        let location = respelled(session, host, name);
        let known = targets.iter().any(|target| same_place(target, &location));
        if known {
            continue;
        }
        let is_component = location.original().is_some_and(|at| {
            at.range == ByteRange::new(0, 0) && ComponentLanguage::of_path(&at.path).is_some()
        });
        targets.push(NavigationTarget {
            kind: if is_component {
                TargetKind::Component
            } else {
                TargetKind::Declaration
            },
            location,
            extent: range,
            resolved_by: ResolvedBy::TypeHost,
        });
    }
    TypeAnswer::Answered
}

fn same_place(target: &NavigationTarget, location: &Location) -> bool {
    match (target.location.original(), location.original()) {
        (Some(known), Some(found)) => known.path == found.path && known.range == found.range,
        _ => target.location == *location,
    }
}

/// `location` with its path spelled as the component's own is: a type host
/// spells every path in full, and so stays the one of a file outside its root.
fn respelled(session: &Session, host: &TypeHost, location: Location) -> Location {
    if !session.paths.is_relative() {
        return location;
    }
    let Location::Original(mut original) = location else {
        return location;
    };
    if let Ok(root) = ProjectPaths::at_root(host.root()) {
        let found = root.internal(&original.path);
        if let Some(id) = found.filter(|id| root.holds(id)) {
            original.path = id[root.root.len()..].trim_start_matches('/').to_owned();
        }
    }
    Location::Original(original)
}

/// A component with all that is known about its names.
struct Component {
    session: Session,
    /// With its own template filled in.
    facts: FileAnalysisSnapshot,
    template: Option<Template>,
    blocks: Vec<Block>,
    surface: ComponentSurface,
}

/// What a name of a script stands for.
enum Meaning {
    /// The component at this canonical id.
    Component(String),
    Name(Location),
}

impl Component {
    fn read(session: Session) -> Result<Self, AnalyzeError> {
        let mut facts = session.facts()?;
        let template = Template::read(&session);
        if let Some(Template::Vue(template)) = &template {
            facts.template = Some(OwnedValue::new((**template).clone()));
        }
        let blocks: Vec<Block> = blocks(&session)
            .into_iter()
            .map(|parsed| parsed.block)
            .collect();
        let (surface, _) = surface(&session, &facts, &blocks, template.as_ref())?;
        Ok(Self {
            session,
            facts,
            template,
            blocks,
            surface,
        })
    }

    fn targets_at(&self, offset: usize) -> Vec<NavigationTarget> {
        let Some(template) = &self.template else {
            return Vec::new();
        };
        let scope = Scope::new(&self.session, &self.facts, &self.blocks, &self.surface);
        let usages = usages(&self.session, &self.facts, template, &scope);

        // `:title` names the binding `title` and the child's prop.
        let mut targets = self.named_by_reference(template, &scope, offset);
        targets.extend(self.named_by_usage(template, &usages, offset));
        if targets.is_empty() {
            targets = self.named_by_directive(template, &scope, offset);
        }
        targets
    }

    fn named_by_reference(
        &self,
        template: &Template,
        scope: &Scope,
        offset: usize,
    ) -> Vec<NavigationTarget> {
        let Some(reference) = template
            .references()
            .iter()
            .find(|reference| holds(byte_range(reference.span), offset))
        else {
            return Vec::new();
        };
        match scope.target(&self.session, reference) {
            ReferenceTarget::Script(binding) => self.bound(&binding),
            ReferenceTarget::Template(binding) => {
                vec![found(TargetKind::TemplateBinding, binding.declaration)]
            }
            ReferenceTarget::Builtin => self.macro_of(&reference.name).into_iter().collect(),
            ReferenceTarget::Unresolved => Vec::new(),
        }
    }

    /// The macro call that `$props`, `$emit` or `$slots` stands for.
    fn macro_of(&self, name: &str) -> Option<NavigationTarget> {
        let kind = match name {
            "$props" => AnalyzedMacroKind::DefineProps,
            "$emit" => AnalyzedMacroKind::DefineEmits,
            "$slots" => AnalyzedMacroKind::DefineSlots,
            _ => return None,
        };
        let call = self.facts.macros.iter().find(|mac| mac.kind == kind)?;
        Some(found(
            TargetKind::Declaration,
            self.session.written(call.span, false),
        ))
    }

    fn named_by_usage(
        &self,
        template: &Template,
        usages: &[ComponentUsage],
        offset: usize,
    ) -> Vec<NavigationTarget> {
        let names = |location: &Location| {
            let original = location.original();
            original.is_some_and(|original| holds(original.range, offset))
        };
        let tag = usages.iter().find_map(|usage| {
            let mut written = [
                Some(&usage.name_location),
                usage.closing_name_location.as_ref(),
            ]
            .into_iter()
            .flatten();
            let location = written.find(|location| names(location))?;
            Some((usage, location.original()?.range.start))
        });
        if let Some((usage, start)) = tag {
            // In `<Form.Input>` each word is a name of its own.
            let end = usage
                .name
                .get(offset - start..)
                .and_then(|rest| rest.find('.'));
            let word = match end {
                Some(end) => &usage.name[..offset - start + end],
                None => &usage.name,
            };
            return self.component_of(usage, word).into_iter().collect();
        }

        let asked = match template {
            Template::Vue(template) => contract_use_at(template, offset as u32).and_then(|asked| {
                let range = byte_range(asked.component.span);
                let usage = usages.iter().find(|usage| usage.range == range)?;
                Some((usage, asked.member))
            }),
            Template::Svelte(markup) => usages.iter().find_map(|usage| {
                let prop = usage.props.iter().find(|prop| names(&prop.name_location));
                let event = usage
                    .events
                    .iter()
                    .find(|event| names(&event.name_location));
                let slot = usage
                    .slots
                    .iter()
                    .find(|slot| slot.name_location.as_ref().is_some_and(names));
                let member = if let Some(prop) = prop {
                    ContractMember::Prop {
                        name: prop.name.clone()?,
                        name_span: Span::default(),
                        is_shorthand: false,
                    }
                } else if let Some(event) = event {
                    ContractMember::Event {
                        name: event.name.clone()?,
                    }
                } else {
                    let name = slot?.name.clone()?;
                    let contents = markup.inventory.usages.iter();
                    let is_snippet = contents.flat_map(|used| &used.contents).any(|content| {
                        let named = content.name_span.map(byte_range);
                        content.shorthand && named.is_some_and(|range| holds(range, offset))
                    });
                    match is_snippet {
                        // It is handed over as a property.
                        true => ContractMember::Prop {
                            name,
                            name_span: Span::default(),
                            is_shorthand: false,
                        },
                        false => ContractMember::Slot { name },
                    }
                };
                Some((usage, member))
            }),
        };
        let Some((usage, member)) = asked else {
            return Vec::new();
        };
        let Some(Meaning::Component(file)) = self.meaning_of(usage, &usage.name) else {
            return Vec::new();
        };
        let child = self.session.neighbour(&file);
        child
            .and_then(|child| Self::read(child).ok())
            .map_or_else(Vec::new, |child| child.declared(&member))
    }

    fn named_by_directive(
        &self,
        template: &Template,
        scope: &Scope,
        offset: usize,
    ) -> Vec<NavigationTarget> {
        let Template::Vue(analysis) = template else {
            return Vec::new();
        };
        if let Some(local) = slot_local_at(analysis, offset as u32) {
            let declaration = self.session.written(local, true);
            return vec![found(TargetKind::TemplateBinding, declaration)];
        }
        if let Some(directive) = template_directives::custom_directive_at(analysis, offset as u32) {
            let name = template_directives::binding_name(&directive.name);
            return scope
                .value(&name)
                .map_or_else(Vec::new, |binding| self.bound(binding));
        }
        // `@click="open"` on an element: the event has no declaration of its
        // own, and its handler is what the reader is after.
        template_directives::listener_at(analysis, offset as u32)
            .filter(|(element, _)| !element.is_component)
            .and_then(|(_, listener)| {
                template_directives::named_handler(&self.session.source, listener)
            })
            .map_or_else(Vec::new, |handler| {
                self.named_by_reference(template, scope, handler.start as usize)
            })
    }

    /// Where `binding` leads: an import to what it imports.
    fn bound(&self, binding: &ScriptBinding) -> Vec<NavigationTarget> {
        if binding.kind == BindingKind::Import {
            if let Some(meaning) = self.imported(&binding.name) {
                return vec![self.target(meaning)];
            }
        }
        let kind = match binding.kind {
            BindingKind::Prop => TargetKind::Prop,
            _ => TargetKind::Binding,
        };
        let declaration = binding.declaration.clone();
        declaration
            .map(|declaration| found(kind, declaration))
            .into_iter()
            .collect()
    }

    /// Where `word` leads, the tag of `usage` up to the end of one of its
    /// names.
    fn component_of(&self, usage: &ComponentUsage, word: &str) -> Option<NavigationTarget> {
        match &usage.target {
            ComponentTarget::Template(binding) => (!word.contains('.')).then(|| {
                let declaration = binding.declaration.clone();
                found(TargetKind::TemplateBinding, declaration)
            }),
            _ => {
                let meaning = self.meaning_of(usage, word);
                meaning.map(|meaning| self.target(meaning))
            }
        }
    }

    /// What `word` stands for, the tag of `usage` up to the end of one of its
    /// names.
    ///
    /// `Form.Input` is not what `Form` is. Only a whole module has members that
    /// are known by name; what any other value has is for a type host to say.
    fn meaning_of(&self, usage: &ComponentUsage, word: &str) -> Option<Meaning> {
        let member = word.split_once('.').map(|(_, member)| member);
        match &usage.target {
            ComponentTarget::Import { binding, .. } => match member {
                None => self
                    .imported(&binding.name)
                    .or_else(|| binding.declaration.clone().map(Meaning::Name)),
                Some(member) => self.exported_by_module(&binding.name, member),
            },
            ComponentTarget::Script(binding) if member.is_none() => {
                binding.declaration.clone().map(Meaning::Name)
            }
            ComponentTarget::Registered {
                name, declaration, ..
            } => {
                // `components: { 'cart-line': Line }` has another name.
                let registered = self.facts.options_api.as_ref().and_then(|options| {
                    options
                        .components
                        .iter()
                        .find(|component| component.name == *name)
                });
                registered
                    .and_then(|component| self.imported(component.binding.as_deref()?))
                    .or_else(|| Some(Meaning::Name(declaration.clone())))
            }
            ComponentTarget::SelfReference => {
                Some(Meaning::Component(self.session.paths.file.clone()))
            }
            _ => None,
        }
    }

    /// The import that declares `name`, with the module it was found at.
    fn import_of(&self, name: &str) -> Option<(&str, &AnalyzedImportBinding)> {
        self.facts.imports.iter().find_map(|import| {
            let mut bindings = import.bindings.iter();
            let binding = bindings.find(|binding| binding.name == name)?;
            Some((import.resolved_canonical_id.as_deref()?, binding))
        })
    }

    /// What the import `name` stands for, unless it is a whole module.
    fn imported(&self, name: &str) -> Option<Meaning> {
        let (file, binding) = self.import_of(name)?;
        let exported = match binding.kind {
            ImportBindingKind::Namespace => return None,
            ImportBindingKind::Default => "default",
            ImportBindingKind::Named => binding.imported_name.as_deref().unwrap_or(name),
        };
        self.exported(file, exported)
    }

    /// The export `member` of the module that is imported whole as `name`.
    fn exported_by_module(&self, name: &str, member: &str) -> Option<Meaning> {
        let (file, binding) = self.import_of(name)?;
        let known = binding.kind == ImportBindingKind::Namespace && !member.contains('.');
        known.then(|| self.exported(file, member)).flatten()
    }

    /// What `file` exports as `exported`.
    fn exported(&self, file: &str, exported: &str) -> Option<Meaning> {
        if exported == "default" && ComponentLanguage::of_path(file).is_some() {
            return Some(Meaning::Component(file.to_owned()));
        }
        let host = &self.session.host;
        if !host.ensure_loaded(file) {
            return None;
        }
        let NativeExportRead::Captured(captured) = host.capture_export_span(file, exported) else {
            return None;
        };
        let id = captured.canonical_id;
        let span = Span::new(captured.start, captured.end);
        if span == Span::default() {
            // The default export of a component file has no name in it.
            return ComponentLanguage::of_path(&id).map(|_| Meaning::Component(id));
        }
        let written = captured
            .source
            .get(span.start as usize..span.end as usize)
            .unwrap_or_default();
        // `export default …` names nothing: this is the keyword.
        let names = is_name(written) && written != "default";
        let declared = if names { written } else { "" };
        self.session
            .location(&id, span, declared)
            .map(Meaning::Name)
    }

    fn target(&self, meaning: Meaning) -> NavigationTarget {
        match meaning {
            Meaning::Name(location) => found(TargetKind::Binding, location),
            Meaning::Component(id) => {
                let path = self.session.paths.external(&id).unwrap_or(&id);
                let text = self.session.text_of(&id);
                NavigationTarget {
                    extent: text.map(|text| ByteRange::new(0, text.len())),
                    ..found(
                        TargetKind::Component,
                        Location::at(path, ByteRange::new(0, 0), false),
                    )
                }
            }
        }
    }

    /// Where this component declares `member`, best match first.
    fn declared(&self, member: &ContractMember) -> Vec<NavigationTarget> {
        let spans = declarations(&self.facts, member);
        if spans.is_empty() {
            return self.declared_elsewhere(member).into_iter().collect();
        }
        let named = |span| self.public_member_at(byte_range(span));
        spans
            .into_iter()
            .map(|span| named(span).unwrap_or_else(|| self.own_member(span, member)))
            .collect()
    }

    /// The member of the public surface that is declared at `range` of this
    /// component.
    fn public_member_at(&self, range: ByteRange) -> Option<NavigationTarget> {
        let surface = &self.surface;
        let models = surface.models.iter();
        let models = models.map(|model| (TargetKind::Model, Some(&model.declaration)));
        let props = surface.props.iter();
        let props = props.map(|prop| (TargetKind::Prop, prop.declaration.as_ref()));
        let events = surface.events.iter();
        let events = events.map(|event| (TargetKind::Event, event.declaration.as_ref()));
        let slots = surface.slots.iter();
        let slots = slots.map(|slot| (TargetKind::Slot, slot.declaration.as_ref()));
        models
            .chain(props)
            .chain(events)
            .chain(slots)
            .find_map(|(kind, declaration)| {
                let declaration = declaration?;
                let original = declaration.original()?;
                (original.range == range && original.path == self.session.path())
                    .then(|| found(kind, declaration.clone()))
            })
    }

    /// `member`, declared at `span`, where the public surface has it at
    /// another place or not at all.
    fn own_member(&self, span: Span, member: &ContractMember) -> NavigationTarget {
        let (kind, name) = match member {
            ContractMember::Prop { name, .. } => (TargetKind::Prop, name),
            ContractMember::Event { name } => (TargetKind::Event, name),
            ContractMember::Model { name } => (TargetKind::Model, name),
            ContractMember::Slot { name } => (TargetKind::Slot, name),
            ContractMember::SlotBinding { name, .. } => (TargetKind::SlotProp, name),
        };
        found(kind, self.session.own_location(span, name))
    }

    /// `member` as a type of another file declares it, or a component whose
    /// members are no macro's.
    fn declared_elsewhere(&self, member: &ContractMember) -> Option<NavigationTarget> {
        let surface = &self.surface;
        let svelte = self.session.svelte;
        let prop = |name: &str| {
            let props = surface.props.iter();
            let props = props.map(|prop| (prop.name.as_str(), prop.declaration.as_ref()));
            best(TargetKind::Prop, name, props, svelte)
        };
        let event = |name: &str| {
            let events = surface.events.iter();
            let events = events.map(|event| (event.name.as_str(), event.declaration.as_ref()));
            best(TargetKind::Event, name, events, svelte)
        };
        let slot = |name: &str| {
            let slots = surface.slots.iter();
            let slots = slots.map(|slot| (slot.name.as_str(), slot.declaration.as_ref()));
            // Another spelling of a slot is another slot.
            best(TargetKind::Slot, name, slots, true)
        };
        match member {
            // Svelte hands snippets and callbacks over as properties.
            ContractMember::Prop { name, .. } if svelte => {
                prop(name).or_else(|| event(name)).or_else(|| slot(name))
            }
            ContractMember::Prop { name, .. } => prop(name),
            ContractMember::Event { name } if svelte => event(name),
            // A Vue listener is the property `onSave` for the event `save`.
            ContractMember::Event { name } => event(name).or_else(|| {
                listener_prop_candidates(name)
                    .iter()
                    .find_map(|listener| prop(listener))
            }),
            ContractMember::Model { name } => {
                prop(name).or_else(|| event(&format!("update:{name}")))
            }
            ContractMember::Slot { name } => slot(name),
            ContractMember::SlotBinding { .. } => None,
        }
    }
}

fn holds(range: ByteRange, offset: usize) -> bool {
    (range.start..range.end).contains(&offset)
}

fn found(kind: TargetKind, location: Location) -> NavigationTarget {
    NavigationTarget {
        kind,
        location,
        extent: None,
        resolved_by: ResolvedBy::Bindings,
    }
}

/// The one of `declared` whose name matches `name` best: `exact`ly, or as Vue
/// matches `row-id` and `rowId`.
fn best<'a>(
    kind: TargetKind,
    name: &str,
    declared: impl Iterator<Item = (&'a str, Option<&'a Location>)>,
    exact: bool,
) -> Option<NavigationTarget> {
    declared
        .filter_map(|(declared, location)| Some((name_match_rank(name, declared)?, location?)))
        .filter(|(rank, _)| !exact || *rank == 0)
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, location)| found(kind, location.clone()))
}
