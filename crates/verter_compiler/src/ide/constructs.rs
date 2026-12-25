//! What the text a checking module synthesizes stands for.
//!
//! TypeScript answers a question about a component with a declaration of the
//! checking module, and many of those declarations were written by the
//! generator: the type of the component's props, a view of a template
//! binding, a helper that infers a slot's type. The generator says what each
//! one stands for as it writes it. Nothing is read back from the finished
//! text, so what no generator said is not known.

use crate::code_transform::MappingSpan;

/// The kind of source construct a synthesized declaration stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ConstructKind {
    /// The component itself, or its instance.
    Component,
    /// The props: `defineProps`, one of the props, or the type a Svelte
    /// component gives `$props()`.
    Props,
    /// The events: `defineEmits`, or one of the events.
    Emits,
    /// The slots: `defineSlots`, or one of the slots.
    Slots,
    /// What `defineExpose` exposes, or one member of it.
    Exposed,
    /// A `defineModel`: its prop, its modifiers and its event.
    Model,
    /// A type parameter of the component.
    GenericParameter,
    /// A template `ref`: the script's name for it.
    TemplateRef,
    /// A name the script declares, as the template sees it.
    ScriptBinding,
    /// The use of a component in the template: its tag, or its `:is` value.
    ComponentUse,
    /// The use of a native element or a slot outlet: its tag.
    Element,
    /// The dynamic name of a slot the template provides.
    ProvidedSlot,
    /// An inline event handler of the template.
    EventHandler,
    /// Another expression of the template, such as the list of a loop or a
    /// `{@const}`.
    TemplateExpression,
}

/// A construct of the component's source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Construct {
    pub kind: ConstructKind,
    /// The construct, in the component's bytes.
    pub range: MappingSpan,
}

/// What one piece of synthesized text stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StandsFor {
    Construct(Construct),
    /// Nothing: it only serves other generated text.
    Helper,
    /// The generator does not say.
    Unknown,
}

impl StandsFor {
    pub(crate) fn construct(kind: ConstructKind, range: MappingSpan) -> Self {
        Self::Construct(Construct { kind, range })
    }
}

/// What the synthesized parts of one module stand for, by generated range.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Constructs(Vec<(MappingSpan, StandsFor)>);

impl Constructs {
    pub(crate) fn record(&mut self, generated: MappingSpan, stands_for: StandsFor) {
        self.0.push((generated, stands_for));
    }

    /// What the synthesized `generated` span stands for. The narrowest part
    /// around the span decides.
    #[must_use]
    pub fn of(&self, generated: MappingSpan) -> StandsFor {
        self.0
            .iter()
            .filter(|(part, _)| part.start <= generated.start && generated.end <= part.end)
            .min_by_key(|(part, _)| part.end - part.start)
            .map_or(StandsFor::Unknown, |&(_, stands_for)| stands_for)
    }
}
