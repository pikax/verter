//! Generated text that carries which parts of it repeat the author's text.

use std::ops::Range;

use super::script_setup::SourceRange;
use crate::emission::note_map_capture;

/// One part of a [`GeneratedText`] that repeats authored text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark {
    /// Start byte in the generated text.
    pub(crate) start: u32,
    /// End byte in the generated text, exclusive.
    pub(crate) end: u32,
    /// What it repeats, in the carrier.
    pub(crate) source: SourceRange,
}

impl Mark {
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
        self.mark(Mark { start, end, source });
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
