//! Authored text the public constructor repeats.
//!
//! The public declaration of a component repeats the author's macro arguments
//! at module scope, where importers read them: `defineProps<{ label: string }>()`
//! stands once in the setup scope and again inside the props alias. Only the
//! first of the two is in the module's correspondence, because an error in a
//! repetition is not one the author made. A declaration in it is the author's
//! all the same, and importers are sent there. This says where it is written.

use super::public_constructor::PUBLIC_COMPONENT;
use super::script_setup::SourceRange;
use crate::code_transform::MappingSpan;

/// One authored text the public declaration repeats.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Restatement {
    /// The generated text each repetition follows.
    pub(super) lead: &'static str,
    /// The repetition as the declaration spells it.
    pub(super) text: String,
    /// What it repeats, in the carrier.
    pub(super) source: SourceRange,
}

/// The authored texts one component's public declaration repeats.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Restatements(Vec<Restatement>);

impl Restatements {
    pub(super) fn push(&mut self, lead: &'static str, text: String, source: SourceRange) {
        self.0.push(Restatement { lead, text, source });
    }

    /// What the synthesized `generated` span of the checking text `module`
    /// repeats of the carrier `source`, or `None` when it repeats nothing.
    /// A repetition that is spelled another way is answered as a whole.
    #[must_use]
    pub fn authored(
        &self,
        module: &str,
        source: &str,
        generated: MappingSpan,
    ) -> Option<MappingSpan> {
        // Only the public declaration repeats, and its export ends it.
        let end = module.rfind(&format!("export default {PUBLIC_COMPONENT};"))?;
        let declaration = module.get(..end)?;
        let (start, stop) = (generated.start as usize, generated.end as usize);
        let holding = |restated: &Restatement| {
            let written = format!("{}{}", restated.lead, restated.text);
            let at = declaration
                .match_indices(&written)
                .map(|(at, _)| at + restated.lead.len())
                .find(|at| *at <= start && stop <= at + restated.text.len())?;
            Some((start - at) as u32)
        };
        // The longest lead names the repetition most precisely.
        let (restated, offset) = self
            .0
            .iter()
            .filter_map(|restated| Some((restated, holding(restated)?)))
            .max_by_key(|(restated, _)| restated.lead.len())?;
        let whole = MappingSpan {
            start: restated.source.start,
            end: restated.source.end,
        };
        let verbatim =
            source.get(whole.start as usize..whole.end as usize) == Some(restated.text.as_str());
        if !verbatim {
            return Some(whole);
        }
        let start = whole.start + offset;
        Some(MappingSpan {
            start,
            end: start + (generated.end - generated.start),
        })
    }
}
