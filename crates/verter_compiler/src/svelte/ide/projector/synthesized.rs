//! What the text the projector synthesizes stands for.

use verter_span::Span;

use crate::code_transform::{CodeTransform, MappingSpan};
use crate::ide::constructs::{ConstructKind, Constructs, StandsFor};
use crate::ide::vue_projection::generated_text::{GeneratedText, Mark, Meaning};

/// The synthesized texts placed so far, with what their parts stand for.
/// It keeps nothing when no caller asked for it.
pub(super) struct Synthesized<'a> {
    placed: Option<Vec<(&'a str, Vec<Mark>)>>,
}

impl<'a> Synthesized<'a> {
    pub(super) fn new(asked: bool) -> Self {
        Self {
            placed: asked.then(Vec::new),
        }
    }

    /// An empty text to write into and then [`Self::place`].
    pub(super) fn text(&self) -> GeneratedText {
        if self.placed.is_some() {
            GeneratedText::marked()
        } else {
            GeneratedText::unmarked()
        }
    }

    /// The content of `text` for one insertion into `ct`.
    pub(super) fn place<M: verter_audit::observe::ObserveExec>(
        &mut self,
        ct: &CodeTransform<'a, M>,
        text: &GeneratedText,
    ) -> &'a str {
        let content = ct.alloc_str(text.as_str());
        if let Some(placed) = &mut self.placed {
            placed.push((content, text.marks().to_vec()));
        }
        content
    }

    /// `text`, all of which stands for `stands_for`, for one insertion into
    /// `ct`.
    pub(super) fn whole<M: verter_audit::observe::ObserveExec>(
        &mut self,
        ct: &CodeTransform<'a, M>,
        text: &str,
        stands_for: StandsFor,
    ) -> &'a str {
        let mut whole = self.text();
        whole.push_for(text, stands_for);
        self.place(ct, &whole)
    }

    /// Where the placed parts stand in the output of `ct`, after its helper
    /// preamble of `preamble` bytes.
    pub(super) fn located<M: verter_audit::observe::ObserveExec>(
        self,
        ct: &CodeTransform<'a, M>,
        preamble: u32,
    ) -> Constructs {
        let mut constructs = Constructs::default();
        let placed = self.placed.unwrap_or_default();
        constructs.record(
            MappingSpan {
                start: 0,
                end: preamble,
            },
            StandsFor::Helper,
        );
        let contents: Vec<&'a str> = placed.iter().map(|(content, _)| *content).collect();
        let starts = ct.generated_content_starts(&contents);
        for ((_, marks), start) in placed.iter().zip(starts) {
            let Some(start) = start else { continue };
            for mark in marks {
                if let Meaning::StandsFor(stands_for) = mark.meaning {
                    constructs.record(
                        MappingSpan {
                            start: start + mark.start,
                            end: start + mark.end,
                        },
                        stands_for,
                    );
                }
            }
        }
        constructs
    }
}

/// The construct of `kind` at `span`.
pub(super) fn construct(kind: ConstructKind, span: Span) -> StandsFor {
    StandsFor::construct(
        kind,
        MappingSpan {
            start: span.start,
            end: span.end,
        },
    )
}
