//! Which ranges of a source hold one whole name, so that replacing the range
//! changes that name and nothing else.

use std::collections::HashSet;

use crate::blocks::blocks;
use crate::model::{BlockKind, ByteRange};
use crate::session::{byte_range, Session};
use crate::template::Template;

/// What is needed to tell a whole name in one source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Names {
    /// The names that stand for two things at once.
    shorthands: HashSet<ByteRange>,
    /// The names the template's expressions use.
    references: HashSet<ByteRange>,
    /// The content of the scripts and the styles.
    blocks: Vec<(ByteRange, Syntax)>,
    /// How the text outside them is read.
    around: Syntax,
}

/// What a name is made of, beside the characters of an identifier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Syntax {
    /// Nothing, but a string may hold a name with `-` and `:`.
    Script,
    /// `-`, as in `background-color`.
    #[default]
    Style,
    /// `-` and `:`. A directive is no part of the name it is given.
    Markup {
        /// Whether any word before a `:` is a directive, as in `bind:value`.
        svelte: bool,
    },
}

impl Names {
    /// The names of the component itself.
    pub(crate) fn of_component(session: &Session) -> Self {
        let script = session.host.scheduler_script_analysis(&session.paths.file);
        let script = script.iter().flat_map(|script| &script.shorthand_names);
        let template = Template::read(session);
        let template = template.iter();
        let around = Syntax::Markup {
            svelte: session.svelte,
        };
        let blocks = blocks(session).into_iter().filter_map(|parsed| {
            let syntax = match parsed.block.kind {
                BlockKind::Script | BlockKind::ScriptSetup | BlockKind::ScriptModule => {
                    // JSX has tags and attributes among the expressions.
                    match parsed.block.lang() {
                        Some("tsx" | "jsx") => around,
                        _ => Syntax::Script,
                    }
                }
                BlockKind::Style => Syntax::Style,
                _ => return None,
            };
            Some((parsed.block.content_range, syntax))
        });
        Self {
            shorthands: script
                .copied()
                .chain(template.clone().flat_map(Template::shorthand_names))
                .map(byte_range)
                .collect(),
            references: template
                .flat_map(Template::references)
                .map(|reference| byte_range(reference.span))
                .collect(),
            blocks: blocks.collect(),
            around,
        }
    }

    /// Whether `range` of `source` is one name, all of it, that stands for one
    /// thing. What cannot be told is denied.
    pub(crate) fn holds_one(&self, source: &str, range: ByteRange) -> bool {
        let Some(name) = source.get(range.start..range.end) else {
            return false;
        };
        if name.is_empty() || self.shorthands.contains(&range) {
            return false;
        }
        let mut blocks = self.blocks.iter();
        let block = blocks.find(|(block, _)| block.start <= range.start && range.end <= block.end);
        match block.map_or(self.around, |(_, syntax)| *syntax) {
            Syntax::Script => {
                let run = run_around(source, range, |c| {
                    in_identifier(c) || matches!(c, '-' | ':')
                });
                let quote = source[..run.start].chars().next_back();
                let quoted = quote.is_some_and(|quote| {
                    matches!(quote, '\'' | '"' | '`') && source[run.end..].starts_with(quote)
                });
                if quoted {
                    return run == range;
                }
                // `#` is part of a private name.
                let identifier = name.strip_prefix('#').unwrap_or(name);
                !identifier.is_empty()
                    && identifier.chars().all(in_identifier)
                    && !source[..range.start].ends_with('#')
                    && run_around(source, range, in_identifier) == range
            }
            Syntax::Style => {
                name.chars().all(in_style_name) && run_around(source, range, in_style_name) == range
            }
            Syntax::Markup { svelte } => {
                if self.references.contains(&range) {
                    return run_around(source, range, in_identifier) == range;
                }
                let run = run_around(source, range, |c| {
                    in_identifier(c) || matches!(c, '-' | ':')
                });
                attribute_name(source, run, svelte) == range
            }
        }
    }
}

fn in_identifier(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '$') || (!c.is_ascii() && !c.is_whitespace())
}

fn in_style_name(c: char) -> bool {
    in_identifier(c) || c == '-'
}

/// `range` with every character that `belongs` directly before and after it.
fn run_around(source: &str, range: ByteRange, belongs: impl Fn(char) -> bool) -> ByteRange {
    let before = source[..range.start].trim_end_matches(&belongs);
    let after = source[range.end..].trim_start_matches(&belongs);
    ByteRange::new(before.len(), source.len() - after.len())
}

/// The name in `run`, without the directive it is given to: the `max-size` of
/// `:max-size` and of `v-bind:max-size`.
fn attribute_name(source: &str, run: ByteRange, svelte: bool) -> ByteRange {
    let text = run.slice(source);
    let name = text.trim_start_matches(':');
    // `@update:title` is the name of one event.
    let event = source[..run.start].ends_with('@');
    let given = match name.split_once(':') {
        Some((directive, name)) if !event && (svelte || directive.starts_with("v-")) => name,
        _ => name,
    };
    let start = run.end - given.len();
    ByteRange::new(start, start + given.trim_end_matches(':').len())
}
