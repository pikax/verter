//! The way back from compiled text to what was written, by its source map.

use std::collections::HashSet;
use std::sync::Arc;

use verter_compiler::oxc_sourcemap::OwnedSourceMap;
use verter_span::Span;

use crate::location::{GeneratedLocation, Location};
use crate::model::ByteRange;
use crate::offsets::Utf16Offsets;
use crate::session::Session;
use crate::template::Template;

/// A source map with byte offsets in place of lines and columns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OutputMap {
    document: String,
    component: String,
    sources: Vec<MappedSource>,
    /// By where they start in the output.
    segments: Vec<MappedSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MappedSource {
    path: String,
    text: Arc<str>,
    /// The names in it that stand for two things at once.
    shorthands: HashSet<Span>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MappedSegment {
    start: usize,
    /// The source, and the offset in it; `None` for text that has none.
    source: Option<(usize, usize)>,
}

impl OutputMap {
    /// The map `json` of `code`, which is known as `document`.
    pub(crate) fn read(
        session: &Session,
        document: &str,
        code: &str,
        json: &str,
    ) -> Result<Self, String> {
        let map = OwnedSourceMap::from_json_string(json).map_err(|error| error.to_string())?;
        let sources: Vec<MappedSource> = map
            .get_sources()
            .zip(map.get_source_contents())
            .map(|(name, content)| MappedSource::new(session, name, content.unwrap_or_default()))
            .collect();
        let lines = Lines::of(code);
        let source_lines: Vec<Lines> = sources
            .iter()
            .map(|source| Lines::of(&source.text))
            .collect();
        let mut segments: Vec<MappedSegment> = map
            .get_tokens()
            .filter_map(|token| {
                let source = |id: usize| {
                    let line = source_lines.get(id)?;
                    Some((id, line.offset(token.get_src_line(), token.get_src_col())?))
                };
                Some(MappedSegment {
                    start: lines.offset(token.get_dst_line(), token.get_dst_col())?,
                    source: token.get_source_id().and_then(|id| source(id as usize)),
                })
            })
            .collect();
        segments.sort_by_key(|segment| segment.start);
        Ok(Self {
            document: document.to_owned(),
            component: session.path().to_owned(),
            sources,
            segments,
        })
    }

    /// The map of a copy of `content`, a part of the component.
    pub(crate) fn copy(session: &Session, document: &str, content: ByteRange) -> Self {
        let text = content.slice(&session.source);
        let lines = text.match_indices('\n').map(|(end, _)| end + 1);
        let segments = std::iter::once(0).chain(lines).map(|start| MappedSegment {
            start,
            source: Some((0, content.start + start)),
        });
        Self {
            document: document.to_owned(),
            component: session.path().to_owned(),
            segments: segments.collect(),
            sources: vec![MappedSource::new(session, session.path(), "")],
        }
    }

    /// Where the text at `range` of `code` was written.
    pub(crate) fn locate(&self, code: &str, range: ByteRange) -> Option<Location> {
        let text = code.get(range.start..range.end)?;
        let after = self.segments.partition_point(|it| it.start <= range.start);
        // A line says anew what it stands for.
        let line = code[..range.start].rfind('\n').map_or(0, |end| end + 1);
        let covering = self.segments[..after]
            .last()
            .filter(|segment| segment.start >= line);
        let Some((segment, (id, offset))) =
            covering.and_then(|segment| Some((segment, segment.source?)))
        else {
            return Some(Location::Generated(GeneratedLocation {
                document: self.document.clone(),
                component: self.component.clone(),
                construct: None,
            }));
        };
        let source = &self.sources[id];
        let before = &code[segment.start..range.start];
        let written = &source.text[offset..];
        if !written.starts_with(before) {
            return Some(source.at(ByteRange::new(offset, offset), false));
        }
        let start = offset + before.len();
        let follows = self.segments[after..]
            .iter()
            .take_while(|it| it.start < range.end)
            .all(|it| it.source == Some((id, start + (it.start - range.start))));
        if text.is_empty() || !follows || !source.text[start..].starts_with(text) {
            return Some(source.at(ByteRange::new(start, start), false));
        }
        let end = start + text.len();
        let alone = !source
            .shorthands
            .contains(&Span::new(start as u32, end as u32));
        Some(source.at(ByteRange::new(start, end), alone))
    }
}

impl MappedSource {
    fn new(session: &Session, name: &str, content: &str) -> Self {
        if name == session.path() {
            let script = session.host.scheduler_script_analysis(&session.paths.file);
            let mut shorthands: HashSet<Span> = script
                .iter()
                .flat_map(|script| script.shorthand_names.iter().copied())
                .collect();
            let template = Template::read(session);
            shorthands.extend(template.iter().flat_map(Template::shorthand_names));
            return Self {
                path: name.to_owned(),
                text: Arc::clone(&session.source),
                shorthands,
            };
        }
        Self {
            path: session.paths.external(name).unwrap_or(name).to_owned(),
            text: content.into(),
            shorthands: HashSet::new(),
        }
    }

    fn at(&self, range: ByteRange, exact: bool) -> Location {
        Location::at(&self.path, range, exact)
    }
}

/// The lines of a text. They end at `\n` alone, as the compiler counts them.
struct Lines {
    offsets: Utf16Offsets,
    /// Where each starts, in UTF-16 units.
    starts: Vec<usize>,
}

impl Lines {
    fn of(text: &str) -> Self {
        let offsets = Utf16Offsets::new(text);
        let ends = text.match_indices('\n').map(|(end, _)| end + 1);
        let starts = std::iter::once(0).chain(ends);
        Self {
            starts: starts.filter_map(|start| offsets.to_utf16(start)).collect(),
            offsets,
        }
    }

    /// The byte offset of a column counted in UTF-16 units.
    fn offset(&self, line: u32, column: u32) -> Option<usize> {
        let start = self.starts.get(line as usize)?;
        self.offsets.to_byte(start + column as usize)
    }
}
