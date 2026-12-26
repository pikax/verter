//! The module TypeScript checks in a component's place, and the way back from
//! it to what the component's author wrote.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

use verter_compiler::code_transform::{MappingSpan, ProjectedClass};
use verter_compiler::framework_common::vue_projection_backend::{
    self as backend, AuthoredRole, AuthoredRoles, CheckingDialect, Constructs, Restatements,
    PUBLIC_COMPONENT,
};
use verter_session::content_mapper::{CarrierAnswer, ContentMapper, Refusal};
use verter_session::sfc_projection_mapper::{
    ContentMapperProjectionAdapter, MapperDiagnostic, StandaloneTransform,
};
use verter_session::svelte_projection_mapper::{SvelteProjectionSeverity, SvelteProjector};

use crate::input::{AnalyzeError, ComponentInput, NoFiles};
use crate::location::{GeneratedLocation, Location};
use crate::model::{ByteRange, Diagnostic, Severity};
use crate::paths::ProjectPaths;
use crate::session::{self, Session};
use crate::template::Template;

/// Generate the module that stands for one component in a TypeScript program.
///
/// The document depends on the component's own bytes and path alone, so no
/// other file is needed. Code that does not parse is described by the
/// document's diagnostics.
///
/// # Errors
///
/// When the input is not a component Verter can read at all; see
/// [`AnalyzeError`].
pub fn virtual_document(input: &ComponentInput<'_>) -> Result<VirtualDocument, AnalyzeError> {
    let paths = ProjectPaths::new(input.path, input.root)?;
    let source: Arc<str> = input.text()?.into();
    let generator = Generator::new();
    if !generator.accepts(&paths.file) {
        return Err(input.unsupported());
    }
    Ok(generator.document(&paths, &paths.file, &source))
}

/// The path of the component a virtual file stands for, or `None` when
/// `file_name` is not the name of a virtual document.
///
/// The inverse of [`VirtualDocument::file_name`]. The name alone is looked at,
/// so a file of that name on disk is not told apart.
pub fn component_of_virtual_file(file_name: &str) -> Option<String> {
    let paths = ProjectPaths::new(file_name, None).ok()?;
    let component = Generator::new().component_of(&paths.file)?;
    paths.external(&component).map(str::to_owned)
}

/// The TypeScript or JavaScript module generated for one component.
///
/// It is one self-contained module: the component's script, its template as
/// type-checked expressions, and the component itself as the default export.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VirtualDocument {
    /// The component, spelled as [`ComponentAnalysis::path`] is.
    ///
    /// [`ComponentAnalysis::path`]: crate::ComponentAnalysis::path
    pub path: String,
    /// The name the document has in a TypeScript program: the component's path
    /// with the script's extension added, so that TypeScript finds it for an
    /// import of the component.
    pub file_name: String,
    pub script_kind: ScriptKind,
    pub text: String,
    /// What each part of `text` stands for: in order, without gaps, covering
    /// all of it.
    pub segments: Vec<Segment>,
    /// Why the document may not say everything the component does, in source
    /// order. Type errors are TypeScript's to report.
    pub diagnostics: Vec<Diagnostic>,
    /// Whether the document covers the whole component. When it does not,
    /// `diagnostics` holds the reason, and TypeScript's own errors may be
    /// consequences of it.
    pub complete: bool,
    source: Arc<str>,
    map: Option<Arc<ContentMapper>>,
    roles: AuthoredRoles,
    restatements: Restatements,
    constructs: Constructs,
    shorthands: Shorthands,
}

/// The names of a component that stand for two things at once, found when they
/// are first asked for. They follow from the document's other fields.
#[derive(Debug, Clone, Default)]
struct Shorthands(Arc<OnceLock<HashSet<ByteRange>>>);

impl PartialEq for Shorthands {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for Shorthands {}

/// The language a virtual document is written in, as TypeScript's
/// `ScriptKind` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ScriptKind {
    Ts,
    Tsx,
    Js,
    Jsx,
}

/// One run of generated text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Segment {
    /// The run, in the document's text.
    pub generated: ByteRange,
    /// What it stands for. `None` for synthetic text, which nobody wrote.
    pub original: Option<Original>,
}

/// The original text a segment stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Original {
    /// The range, in the component as given.
    pub range: ByteRange,
    /// Whether the segment is a byte-for-byte copy, so that each position in
    /// it corresponds to one original position. Otherwise only the segment as
    /// a whole corresponds to the range, as `fooBar` does to `foo-bar`. The
    /// name a native element's attribute is checked under corresponds to the
    /// attribute's value, which is what an error on the name is about.
    pub exact: bool,
    pub origin: Origin,
}

/// The kind of construct an original range is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Origin {
    /// A script block.
    Script,
    /// An interpolation: `{{ … }}`, or in Svelte `{…}` and the tags, such as
    /// `{@render …}`.
    TemplateExpression,
    /// An attribute, static or bound: its name and its value.
    PropBinding,
    /// An event listener: its name and its handler.
    EventHandler,
    /// A slot outlet's tag and name, a `v-slot`, or a `{#snippet …}`.
    Slot,
    /// A component's tag, or the component `is` names.
    ComponentTag,
    /// A native element's tag.
    ElementTag,
    /// Any other directive, `{#if …}` and the other blocks among them.
    Directive,
    /// Text of the template that is part of no single construct above.
    Template,
}

/// What a declaration of the generated text was generated for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum StandsFor {
    /// A construct of the component.
    #[non_exhaustive]
    Construct {
        kind: ConstructKind,
        /// The construct, in the component as given.
        range: ByteRange,
    },
    /// No construct: other generated code needs it.
    Helper,
    /// Verter does not know.
    Unknown,
}

/// The kind of construct a generated declaration stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ConstructKind {
    /// The component or its instance. The range is that of the default export,
    /// or of the whole file when the component writes none. A component that
    /// declares no props, events, slots or exposed members has generated types
    /// for them all the same, and those stand for the component.
    Component,
    /// The `defineProps` call, one of the props in it, or the type written for
    /// `$props()`.
    Props,
    /// The `defineEmits` call, or one of the events in it.
    Emits,
    /// The `defineSlots` call, or one of the slots in it.
    Slots,
    /// The `defineExpose` call.
    Exposed,
    /// A `defineModel` call: its prop, its modifiers and its event.
    Model,
    /// A type parameter in the `generic` attribute.
    GenericParameter,
    /// A template reference: the script's name for it.
    TemplateRef,
    /// A name the script declares, the result of a macro included, as the
    /// template sees it.
    ScriptBinding,
    /// The use of a component in the template: its tag, or the value of `is`.
    ComponentUse,
    /// The use of a native element or a slot outlet: its tag.
    Element,
    /// The dynamic name of a slot given to a component.
    ProvidedSlot,
    /// An inline event handler, for its `$event`.
    EventHandler,
    /// Another expression of the template, such as the list of a `v-for` or a
    /// `{@const …}`.
    TemplateExpression,
}

/// Where a range of one text lies in the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct MappedRange {
    pub range: ByteRange,
    /// Whether both ranges hold the same text.
    pub exact: bool,
}

impl VirtualDocument {
    /// The original place a range of the generated text stands for.
    ///
    /// Synthetic text inside the range is passed over: the answer runs from
    /// the first original character to the last. Part of a segment that is not
    /// [`exact`](Original::exact) stands for all of it. An empty range is the
    /// position before the character at its offset.
    ///
    /// The place is [`Location::Generated`] when nobody wrote anything in the
    /// range: the nearest original text is never answered in its place. `None`
    /// when the parts of the range come from separate places, or when it is not
    /// a range of the text.
    pub fn to_original(&self, generated: ByteRange) -> Option<Location> {
        self.located(generated, self.source_of(generated))
    }

    /// Where a declaration TypeScript finds in the generated text is written.
    ///
    /// The part of the document that declares the component for its importers
    /// repeats the arguments of `defineProps` and the like. That part is
    /// synthetic, so [`to_original`](Self::to_original) finds no original text
    /// in it: an error there is not one the author made. A declaration there is
    /// the author's, and this answers where it was written. Everywhere else the
    /// two answer alike.
    pub fn to_declaration(&self, generated: ByteRange) -> Option<Location> {
        self.located(generated, self.declaration_source_of(generated))
    }

    fn located(
        &self,
        generated: ByteRange,
        source: Result<MappedRange, Refusal>,
    ) -> Option<Location> {
        match source {
            Ok(found) => {
                let exact = found.exact && !self.stands_for_two(found.range);
                Some(Location::at(&self.path, found.range, exact))
            }
            Err(Refusal::NoCarrierPreimage) => {
                self.text.get(generated.start..generated.end)?;
                Some(self.generated(generated))
            }
            Err(_) => None,
        }
    }

    /// The place of `generated`, which nobody wrote.
    pub(crate) fn generated(&self, generated: ByteRange) -> Location {
        let construct = match mapping_span(generated).map(|asked| self.constructs.of(asked)) {
            Some(backend::StandsFor::Construct(construct)) => Some(construct_kind(construct.kind)),
            _ => None,
        };
        Location::Generated(GeneratedLocation {
            document: self.file_name.clone(),
            component: self.path.clone(),
            construct,
        })
    }

    /// Whether the author wrote a name at `original` for two things at once.
    fn stands_for_two(&self, original: ByteRange) -> bool {
        let names = self.shorthands.0.get_or_init(|| {
            let input = ComponentInput::new(&self.path, self.source.as_bytes());
            let Ok(session) = Session::open(&input, Arc::new(NoFiles)) else {
                return HashSet::new();
            };
            let script = session.host.scheduler_script_analysis(&session.paths.file);
            let script = script.iter().flat_map(|script| &script.shorthand_names);
            let template = Template::read(&session);
            let template = template.iter().flat_map(Template::shorthand_names);
            script
                .copied()
                .chain(template)
                .map(session::byte_range)
                .collect()
        });
        names.contains(&original)
    }

    /// The original range `generated` stands for, which is exact when both hold
    /// the same text.
    pub(crate) fn source_of(&self, generated: ByteRange) -> Result<MappedRange, Refusal> {
        let map = self.map.as_ref().ok_or(Refusal::NoCarrierPreimage)?;
        let asked = mapping_span(generated).ok_or(Refusal::OutOfRange)?;
        let answer = match map.to_authored(asked) {
            CarrierAnswer::Refused(_) if !generated.is_empty() => {
                map.to_authored(self.whole_segments(asked).unwrap_or(asked))
            }
            answer => answer,
        };
        let range = match answer {
            CarrierAnswer::Span(span) => byte_range(span),
            CarrierAnswer::Point(at) if generated.is_empty() => {
                byte_range(MappingSpan { start: at, end: at })
            }
            CarrierAnswer::Point(at) => written_from(&self.roles, at),
            CarrierAnswer::Refused(refusal) => return Err(refusal),
        };
        Ok(self.mapped(range, generated, range))
    }

    /// The same for a declaration, which generated code may repeat.
    pub(crate) fn declaration_source_of(
        &self,
        generated: ByteRange,
    ) -> Result<MappedRange, Refusal> {
        self.source_of(generated).or_else(|refusal| {
            let repeated = mapping_span(generated)
                .and_then(|asked| self.restatements.authored(asked))
                .ok_or(refusal)?;
            let range = byte_range(repeated);
            Ok(self.mapped(range, generated, range))
        })
    }

    /// What a declaration in the synthetic text was generated for. Ask with the
    /// range of the declaration's name.
    ///
    /// The generator recorded the answer when it wrote the declaration; what it
    /// did not record is [`StandsFor::Unknown`]. A declaration that repeats the
    /// author's, as the type of a prop does, answers with the range of the one
    /// repeated.
    ///
    /// `None` when the author wrote the text, so that
    /// [`to_original`](Self::to_original) answers where, or when it is not a
    /// range of the text.
    pub fn stands_for(&self, generated: ByteRange) -> Option<StandsFor> {
        self.text.get(generated.start..generated.end)?;
        if self.source_of(generated).is_ok() {
            return None;
        }
        let asked = mapping_span(generated)?;
        Some(match self.constructs.of(asked) {
            backend::StandsFor::Construct(construct) => {
                let repeated = self.restatements.authored(asked);
                StandsFor::Construct {
                    kind: construct_kind(construct.kind),
                    range: byte_range(repeated.unwrap_or(construct.range)),
                }
            }
            backend::StandsFor::Helper => StandsFor::Helper,
            backend::StandsFor::Unknown => StandsFor::Unknown,
        })
    }

    /// Whether `generated` is the name the document gives the component.
    pub(crate) fn names_component(&self, generated: ByteRange) -> bool {
        self.text.get(generated.start..generated.end) == Some(PUBLIC_COMPONENT)
    }

    /// Every range of the generated text that stands for an original range, in
    /// generated order.
    ///
    /// Generated code may repeat what is written once, so there can be
    /// several. Each accounts for all of `original`; synthetic text may stand
    /// between its parts. An empty range is the position before the character
    /// at its offset.
    ///
    /// Empty when the range, or a part of it, reaches no generated code.
    pub fn to_generated(&self, original: ByteRange) -> Vec<MappedRange> {
        let mut found = Vec::new();
        // The run of segments being put together, as (original, generated).
        let mut run: Option<(ByteRange, ByteRange)> = None;
        for segment in &self.segments {
            let Some(part) = segment
                .original
                .and_then(|written| overlap(segment.generated, &written, original))
            else {
                continue;
            };
            let joined = match run {
                Some((written, generated)) if written.end == part.0.start => (
                    ByteRange::new(written.start, part.0.end),
                    ByteRange::new(generated.start, part.1.end),
                ),
                _ => part,
            };
            run = Some(joined);
            let (written, generated) = joined;
            if written.start <= original.start && written.end >= original.end {
                found.push(self.mapped(generated, generated, written));
                run = None;
            }
        }
        found
    }

    /// Converts offsets of the document's text, as TypeScript reports them.
    pub fn offsets(&self) -> crate::Utf16Offsets {
        crate::Utf16Offsets::new(&self.text)
    }

    /// `asked` with each segment it touches that has no positions of its own
    /// taken whole.
    fn whole_segments(&self, asked: MappingSpan) -> Option<MappingSpan> {
        let widened = |offset: u32| {
            let after = self
                .segments
                .partition_point(|segment| segment.generated.end <= offset as usize);
            self.segments
                .get(after)
                .filter(|segment| segment.original.is_some_and(|original| !original.exact))
        };
        let start = widened(asked.start).map(|segment| segment.generated.start);
        let end = widened(asked.end.checked_sub(1)?).map(|segment| segment.generated.end);
        mapping_span(ByteRange::new(
            start.unwrap_or(asked.start as usize),
            end.unwrap_or(asked.end as usize),
        ))
    }

    fn mapped(&self, range: ByteRange, generated: ByteRange, original: ByteRange) -> MappedRange {
        let generated = self.text.get(generated.start..generated.end);
        let original = self.source.get(original.start..original.end);
        MappedRange {
            range,
            exact: generated.is_some() && generated == original,
        }
    }
}

/// The part of `asked` a segment stands for, as (original, generated).
fn overlap(
    generated: ByteRange,
    written: &Original,
    asked: ByteRange,
) -> Option<(ByteRange, ByteRange)> {
    let original = written.range;
    let touches = if asked.is_empty() {
        original.start == asked.start
            || (original.start < asked.start && asked.start < original.end)
    } else {
        original.start < asked.end && asked.start < original.end
    };
    if !touches {
        return None;
    }
    if !written.exact {
        // A position inside rewritten text has no counterpart; the one before
        // it does.
        return if !asked.is_empty() {
            Some((original, generated))
        } else if original.start == asked.start {
            Some((asked, ByteRange::new(generated.start, generated.start)))
        } else {
            None
        };
    }
    let part = ByteRange::new(original.start.max(asked.start), original.end.min(asked.end));
    let at = |offset: usize| generated.start + (offset - original.start);
    Some((part, ByteRange::new(at(part.start), at(part.end))))
}

/// What is written from `at` on, for generated text that stands at a point.
fn written_from(roles: &AuthoredRoles, at: u32) -> ByteRange {
    byte_range(
        roles
            .token_at(at)
            .unwrap_or(MappingSpan { start: at, end: at }),
    )
}

/// Generates the documents of one call.
pub(crate) struct Generator {
    adapter: ContentMapperProjectionAdapter,
    svelte: SvelteProjector,
}

impl Generator {
    pub(crate) fn new() -> Self {
        Self {
            adapter: ContentMapperProjectionAdapter::new(),
            svelte: SvelteProjector::new(),
        }
    }

    /// Whether the file at `canonical_id` is a component.
    pub(crate) fn accepts(&self, canonical_id: &str) -> bool {
        self.adapter.owns(canonical_id) || self.svelte.owns(canonical_id)
    }

    /// The component whose virtual file would be `canonical_id`.
    pub(crate) fn component_of(&self, canonical_id: &str) -> Option<String> {
        self.adapter
            .carrier_of_checking_module(canonical_id)
            .or_else(|| self.svelte.component_of_module(canonical_id))
    }

    /// Every name the document of the component at `canonical_id` can have,
    /// one for each script language, in the order TypeScript tries them.
    pub(crate) fn document_names<'a>(
        &'a self,
        canonical_id: &'a str,
    ) -> impl Iterator<Item = String> + 'a {
        let svelte = self.svelte.owns(canonical_id);
        self.adapter
            .checking_modules(canonical_id)
            .filter(move |_| !svelte)
            .chain(self.svelte.modules(canonical_id).filter(move |_| svelte))
    }

    /// The document of the component at `canonical_id`, spelled for `paths`.
    pub(crate) fn document(
        &self,
        paths: &ProjectPaths,
        canonical_id: &str,
        source: &Arc<str>,
    ) -> VirtualDocument {
        if self.svelte.owns(canonical_id) {
            return self.svelte_document(paths, canonical_id, source);
        }
        let StandaloneTransform { result, roles } =
            self.adapter.transform_standalone(canonical_id, source, &[]);
        let external = |id: &str| paths.external(id).unwrap_or(id).to_owned();
        let module = result.module.as_ref();
        let restatements = module.map(|module| module.restatements.clone());
        let constructs = module.map(|module| module.constructs.clone());
        VirtualDocument {
            path: external(canonical_id),
            file_name: external(&result.virtual_file),
            script_kind: match result.dialect {
                CheckingDialect::Ts => ScriptKind::Ts,
                CheckingDialect::Tsx => ScriptKind::Tsx,
                CheckingDialect::Js => ScriptKind::Js,
                CheckingDialect::Jsx => ScriptKind::Jsx,
            },
            segments: segments(&result.text, result.plane.as_deref(), &roles),
            text: result.text.to_string(),
            diagnostics: diagnostics(&result.diagnostics),
            complete: result.complete,
            source: Arc::clone(source),
            restatements: restatements.unwrap_or_default(),
            constructs: constructs.unwrap_or_default(),
            map: result.plane,
            roles,
            shorthands: Shorthands::default(),
        }
    }

    fn svelte_document(
        &self,
        paths: &ProjectPaths,
        canonical_id: &str,
        source: &Arc<str>,
    ) -> VirtualDocument {
        let made = self.svelte.transform(canonical_id, source);
        let external = |id: &str| paths.external(id).unwrap_or(id).to_owned();
        let mut diagnostics: Vec<Diagnostic> = made
            .diagnostics
            .into_iter()
            .map(|reported| Diagnostic {
                severity: match reported.severity {
                    SvelteProjectionSeverity::Error => Severity::Error,
                    SvelteProjectionSeverity::Information => Severity::Info,
                },
                code: reported.code.to_owned(),
                message: reported.message,
                range: ByteRange::new(reported.span.start as usize, reported.span.end as usize),
            })
            .collect();
        diagnostics.sort_by_key(|diagnostic| (diagnostic.range.start, diagnostic.range.end));
        VirtualDocument {
            path: external(canonical_id),
            file_name: external(&made.virtual_file),
            script_kind: if made.is_jsx {
                ScriptKind::Jsx
            } else {
                ScriptKind::Tsx
            },
            segments: segments(&made.text, made.plane.as_deref(), &made.roles),
            text: made.text,
            diagnostics,
            complete: made.complete,
            source: Arc::clone(source),
            restatements: Restatements::default(),
            constructs: made.constructs,
            map: made.plane,
            roles: made.roles,
            shorthands: Shorthands::default(),
        }
    }
}

fn segments(text: &str, map: Option<&ContentMapper>, roles: &AuthoredRoles) -> Vec<Segment> {
    let Some(map) = map else {
        return vec![Segment {
            generated: ByteRange::new(0, text.len()),
            original: None,
        }];
    };
    map.product()
        .projected()
        .iter()
        .map(|region| Segment {
            generated: byte_range(region.generated),
            original: region
                .carrier
                .filter(|_| region.class != ProjectedClass::Synthesized)
                .map(|written| Original {
                    range: if written.is_empty() {
                        written_from(roles, written.start)
                    } else {
                        byte_range(written)
                    },
                    exact: region.class != ProjectedClass::Rewritten,
                    origin: origin(roles.role_of(written)),
                }),
        })
        .collect()
}

fn origin(role: Option<AuthoredRole>) -> Origin {
    match role {
        Some(AuthoredRole::Script) => Origin::Script,
        Some(AuthoredRole::TemplateExpression) => Origin::TemplateExpression,
        Some(AuthoredRole::PropBinding) => Origin::PropBinding,
        Some(AuthoredRole::EventHandler) => Origin::EventHandler,
        Some(AuthoredRole::Slot) => Origin::Slot,
        Some(AuthoredRole::ComponentTag) => Origin::ComponentTag,
        Some(AuthoredRole::ElementTag) => Origin::ElementTag,
        Some(AuthoredRole::Directive) => Origin::Directive,
        None => Origin::Template,
    }
}

fn diagnostics(reported: &[MapperDiagnostic]) -> Vec<Diagnostic> {
    let mut diagnostics: Vec<Diagnostic> = reported
        .iter()
        .map(|diagnostic| Diagnostic {
            severity: if diagnostic.code.is_warning() {
                Severity::Warning
            } else {
                Severity::Error
            },
            code: format!("{:?}", diagnostic.code),
            message: diagnostic.message.clone(),
            range: ByteRange::new(diagnostic.start as usize, diagnostic.end as usize),
        })
        .collect();
    diagnostics.sort_by_key(|diagnostic| (diagnostic.range.start, diagnostic.range.end));
    diagnostics
}

fn construct_kind(kind: backend::ConstructKind) -> ConstructKind {
    match kind {
        backend::ConstructKind::Component => ConstructKind::Component,
        backend::ConstructKind::Props => ConstructKind::Props,
        backend::ConstructKind::Emits => ConstructKind::Emits,
        backend::ConstructKind::Slots => ConstructKind::Slots,
        backend::ConstructKind::Exposed => ConstructKind::Exposed,
        backend::ConstructKind::Model => ConstructKind::Model,
        backend::ConstructKind::GenericParameter => ConstructKind::GenericParameter,
        backend::ConstructKind::TemplateRef => ConstructKind::TemplateRef,
        backend::ConstructKind::ScriptBinding => ConstructKind::ScriptBinding,
        backend::ConstructKind::ComponentUse => ConstructKind::ComponentUse,
        backend::ConstructKind::Element => ConstructKind::Element,
        backend::ConstructKind::ProvidedSlot => ConstructKind::ProvidedSlot,
        backend::ConstructKind::EventHandler => ConstructKind::EventHandler,
        backend::ConstructKind::TemplateExpression => ConstructKind::TemplateExpression,
    }
}

fn byte_range(span: MappingSpan) -> ByteRange {
    ByteRange::new(span.start as usize, span.end as usize)
}

fn mapping_span(range: ByteRange) -> Option<MappingSpan> {
    Some(MappingSpan {
        start: u32::try_from(range.start).ok()?,
        end: u32::try_from(range.end).ok()?,
    })
}
