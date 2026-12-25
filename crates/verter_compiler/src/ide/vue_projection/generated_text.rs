//! Generated text that carries what its parts repeat of the author's text,
//! and what they stand for in it.

use std::ops::Range;

use super::script_setup::SourceRange;
use crate::code_transform::MappingSpan;
use crate::emission::note_map_capture;
use crate::ide::constructs::{ConstructKind, StandsFor};

/// What one part of a [`GeneratedText`] has to do with the carrier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Meaning {
    /// It repeats the authored text of this range.
    Repeats(SourceRange),
    /// The generator wrote it for this.
    StandsFor(StandsFor),
}

/// One part of a [`GeneratedText`] whose meaning is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    /// Start byte in the generated text.
    pub(crate) start: u32,
    /// End byte in the generated text, exclusive.
    pub(crate) end: u32,
    pub(crate) meaning: Meaning,
}

impl Mark {
    /// The part `start..end`, which repeats the authored text at `source`.
    pub(crate) fn repeats(start: u32, end: u32, source: SourceRange) -> Self {
        Self {
            start,
            end,
            meaning: Meaning::Repeats(source),
        }
    }

    /// The part `start..end`, which the generator wrote for `stands_for`.
    pub(crate) fn stands_for(start: u32, end: u32, stands_for: StandsFor) -> Self {
        Self {
            start,
            end,
            meaning: Meaning::StandsFor(stands_for),
        }
    }

    /// The same mark, `by` bytes further on.
    pub(crate) fn shifted(self, by: u32) -> Self {
        Self {
            start: self.start + by,
            end: self.end + by,
            ..self
        }
    }
}

/// Text under construction, with the marks recorded as it is written.
///
/// An unmarked text (the default) records nothing: it is for a consumer that
/// has no use for the correspondence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct GeneratedText {
    text: String,
    marks: Option<Vec<Mark>>,
}

impl GeneratedText {
    /// An empty text that records no marks.
    pub(crate) fn unmarked() -> Self {
        Self::default()
    }

    /// An empty text that records its marks.
    pub(crate) fn marked() -> Self {
        Self {
            text: String::new(),
            marks: Some(Vec::new()),
        }
    }

    /// An empty text that records marks when this one does.
    pub(crate) fn like(&self) -> Self {
        Self {
            text: String::new(),
            marks: self.marks.as_ref().map(|_| Vec::new()),
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.text
    }

    pub(crate) fn into_string(self) -> String {
        self.text
    }

    pub(crate) fn len(&self) -> u32 {
        self.text.len() as u32
    }

    pub(crate) fn marks(&self) -> &[Mark] {
        self.marks.as_deref().unwrap_or_default()
    }

    pub(crate) fn push_str(&mut self, text: &str) {
        self.text.push_str(text);
    }

    /// Append another text with its marks.
    pub(crate) fn push(&mut self, other: &GeneratedText) {
        let base = self.len();
        self.text.push_str(&other.text);
        if let Some(marks) = &mut self.marks {
            marks.extend(other.marks().iter().map(|mark| mark.shifted(base)));
        }
    }

    /// Append `text`, which repeats the authored text at `source`.
    pub(crate) fn restate(&mut self, text: &str, source: SourceRange) {
        let start = self.len();
        self.text.push_str(text);
        let end = self.len();
        self.mark(Mark::repeats(start, end, source));
    }

    /// Append `text`, which stands for `stands_for`.
    pub(crate) fn push_for(&mut self, text: &str, stands_for: StandsFor) {
        let start = self.len();
        self.push_str(text);
        self.stands_for_since(start, stands_for);
    }

    /// Record that everything written since `start` stands for `stands_for`,
    /// except where a narrower part says otherwise.
    pub(crate) fn stands_for_since(&mut self, start: u32, stands_for: StandsFor) {
        let end = self.len();
        if start < end {
            self.mark(Mark::stands_for(start, end, stands_for));
        }
    }

    /// Append `text`, whose authored parts are `authored`.
    pub(crate) fn push_authored(&mut self, text: &str, authored: &[Mark]) {
        let base = self.len();
        self.text.push_str(text);
        for mark in authored {
            self.mark(mark.shifted(base));
        }
    }

    /// Record `mark` over text that is already written.
    pub(crate) fn mark(&mut self, mark: Mark) {
        if let Some(marks) = &mut self.marks {
            note_map_capture();
            marks.push(mark);
        }
    }

    /// Every part in turn, with `separator` between two.
    pub(crate) fn push_joined(&mut self, parts: &[GeneratedText], separator: &str) {
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                self.push_str(separator);
            }
            self.push(part);
        }
    }

    /// The text of `range`, with the marks that lie wholly inside it.
    pub(crate) fn slice(&self, range: Range<u32>) -> Self {
        Self {
            text: self.text[range.start as usize..range.end as usize].to_owned(),
            marks: self.marks.as_ref().map(|marks| {
                marks
                    .iter()
                    .filter(|mark| range.start <= mark.start && mark.end <= range.end)
                    .map(|mark| Mark {
                        start: mark.start - range.start,
                        end: mark.end - range.start,
                        ..*mark
                    })
                    .collect()
            }),
        }
    }
}

/// The construct of `kind` at `range`.
pub(crate) fn construct(kind: ConstructKind, range: SourceRange) -> StandsFor {
    StandsFor::construct(
        kind,
        MappingSpan {
            start: range.start,
            end: range.end,
        },
    )
}

impl From<String> for GeneratedText {
    fn from(text: String) -> Self {
        Self { text, marks: None }
    }
}

impl From<&str> for GeneratedText {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}
