//! Authored text the public constructor repeats.
//!
//! The public declaration of a component repeats the author's macro arguments
//! at module scope, where importers read them: `defineProps<{ label: string }>()`
//! stands once in the setup scope and again inside the props alias. Only the
//! first of the two is in the module's correspondence, because an error in a
//! repetition is not one the author made. A declaration in it is the author's
//! all the same, and importers are sent there. This says where it is written:
//! every repetition is recorded with its range as the module is written.

use super::script_setup::SourceRange;
use crate::code_transform::MappingSpan;

/// One repetition of authored text in the checking module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Restatement {
    /// Where the module repeats it.
    generated: MappingSpan,
    /// What it repeats, in the carrier.
    source: MappingSpan,
    /// Whether the repetition is spelled as the author wrote it.
    verbatim: bool,
}

/// The authored texts one checking module repeats, by generated range.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Restatements(Vec<Restatement>);

impl Restatements {
    /// Record that `text`, written at `start` in the module, repeats the
    /// carrier text at `range` in `source`.
    pub(super) fn record(&mut self, start: u32, text: &str, range: SourceRange, source: &str) {
        self.0.push(Restatement {
            generated: MappingSpan {
                start,
                end: start + text.len() as u32,
            },
            source: MappingSpan {
                start: range.start,
                end: range.end,
            },
            verbatim: source.get(range.start as usize..range.end as usize) == Some(text),
        });
    }

    /// What the synthesized `generated` span of the module repeats of the
    /// carrier, or `None` when it repeats nothing. A repetition that is
    /// spelled another way is answered as a whole.
    #[must_use]
    pub fn authored(&self, generated: MappingSpan) -> Option<MappingSpan> {
        // The narrowest repetition around the span says most precisely where
        // it is written.
        let restated = self
            .0
            .iter()
            .filter(|restated| {
                restated.generated.start <= generated.start
                    && generated.end <= restated.generated.end
            })
            .min_by_key(|restated| restated.generated.end - restated.generated.start)?;
        if !restated.verbatim {
            return Some(restated.source);
        }
        let start = restated.source.start + (generated.start - restated.generated.start);
        Some(MappingSpan {
            start,
            end: start + (generated.end - generated.start),
        })
    }
}
