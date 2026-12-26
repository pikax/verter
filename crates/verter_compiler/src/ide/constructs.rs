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
pub struct Constructs(Vec<Part>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Part {
    generated: MappingSpan,
    stands_for: StandsFor,
    /// How many parts there are up to the nearest earlier one that ends behind
    /// this one. No part between the two reaches as far as this one.
    before: usize,
}

#[cfg(test)]
thread_local! {
    /// How many parts were looked at to build and to answer.
    static PARTS_VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Constructs {
    /// Of parts with the same range the first one decides.
    pub(crate) fn new(mut recorded: Vec<(MappingSpan, StandsFor)>) -> Self {
        recorded.sort_by_key(|(generated, _)| generated.start);
        let mut constructs = Self(Vec::with_capacity(recorded.len()));
        for (generated, stands_for) in recorded {
            let mut before = constructs.0.len();
            while let Some(part) = constructs.last_of(before) {
                if part.generated.end > generated.end {
                    break;
                }
                before = part.before;
            }
            constructs.0.push(Part {
                generated,
                stands_for,
                before,
            });
        }
        constructs
    }

    /// What the synthesized `generated` span stands for. The narrowest part
    /// around the span decides.
    #[must_use]
    pub fn of(&self, generated: MappingSpan) -> StandsFor {
        let mut count = self
            .0
            .partition_point(|part| part.generated.start <= generated.start);
        let mut narrowest: Option<&Part> = None;
        while let Some(part) = self.last_of(count) {
            if part.generated.end < generated.end {
                count = part.before;
                continue;
            }
            count -= 1;
            let width = |part: &Part| part.generated.end - part.generated.start;
            if narrowest.is_none_or(|narrowest| width(part) <= width(narrowest)) {
                narrowest = Some(part);
            }
        }
        narrowest.map_or(StandsFor::Unknown, |part| part.stands_for)
    }

    /// The last of the first `count` parts.
    fn last_of(&self, count: usize) -> Option<&Part> {
        let part = self.0.get(count.checked_sub(1)?);
        #[cfg(test)]
        PARTS_VISITED.set(PARTS_VISITED.get() + 1);
        part
    }
}

#[cfg(test)]
mod tests {
    use super::{ConstructKind, Constructs, MappingSpan, StandsFor, PARTS_VISITED};

    fn span(start: u32, end: u32) -> MappingSpan {
        MappingSpan { start, end }
    }

    /// Tells the parts apart by the source offset they stand for.
    fn part(start: u32, end: u32, source: u32) -> (MappingSpan, StandsFor) {
        let kind = ConstructKind::TemplateExpression;
        let stands_for = StandsFor::construct(kind, span(source, source));
        (span(start, end), stands_for)
    }

    #[test]
    fn the_narrowest_part_around_a_span_decides() {
        // Inner parts are recorded before the ones around them.
        let parts = [
            part(10, 14, 0),
            part(16, 18, 1),
            part(16, 24, 2),
            part(10, 30, 3),
            part(10, 30, 4),
            part(40, 50, 5),
            part(45, 60, 6),
        ];
        let constructs = Constructs::new(parts.to_vec());
        for (start, end, expected) in [
            (10, 14, Some(0)),
            (12, 13, Some(0)),
            (12, 15, Some(3)),
            (16, 18, Some(1)),
            (17, 19, Some(2)),
            (25, 26, Some(3)),
            (10, 30, Some(3)),
            (46, 50, Some(5)),
            (46, 51, Some(6)),
            (44, 51, None),
            (9, 12, None),
            (30, 31, None),
            (60, 61, None),
        ] {
            let expected = expected.map_or(StandsFor::Unknown, |at: usize| parts[at].1);
            let found = constructs.of(span(start, end));
            assert_eq!(found, expected, "{start}..{end}");
        }
        assert_eq!(Constructs::default().of(span(0, 0)), StandsFor::Unknown);
    }

    /// Asking for every part of a module must not compare each with all.
    #[test]
    fn the_work_for_all_parts_grows_with_their_number() {
        let visited = |count: u32| {
            let mut parts: Vec<_> = (0..count).map(|at| part(at * 4, at * 4 + 3, at)).collect();
            parts.push(part(0, count * 4, count));
            PARTS_VISITED.set(0);
            let constructs = Constructs::new(parts.clone());
            for (generated, stands_for) in parts {
                assert_eq!(constructs.of(generated), stands_for);
            }
            PARTS_VISITED.get()
        };
        let (small, middle, large) = (visited(100), visited(200), visited(300));
        assert!(small > 0);
        assert_eq!(middle - small, large - middle);
    }
}
