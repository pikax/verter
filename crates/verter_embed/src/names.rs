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
    /// `-` and `:`, for the attributes among the expressions.
    Jsx,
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
                    match parsed.block.lang() {
                        Some("tsx" | "jsx") => Syntax::Jsx,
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
        if self.shorthands.contains(&range) {
            return false;
        }
        let mut blocks = self.blocks.iter();
        let block = blocks.find(|(block, _)| block.start <= range.start && range.end <= block.end);
        let syntax = block.map_or(self.around, |(_, syntax)| *syntax);
        let before = &source[..range.start];
        let identifier = run_around(source, range, in_identifier) == range;
        match syntax {
            Syntax::Script | Syntax::Jsx => {
                let run = run_around(source, range, in_attribute);
                if is_quoted(source, run) {
                    return run == range && is_name(name);
                }
                // `#` is part of a private name.
                let public = name.strip_prefix('#').unwrap_or(name);
                if before.ends_with('#') || !is_name(public) || starts_with_digit(public) {
                    return false;
                }
                if syntax == Syntax::Script {
                    return identifier && public.chars().all(in_identifier);
                }
                attribute_name(source, run, false) == range
                    && (public.chars().all(in_identifier) || is_given_a_value(source, range))
            }
            Syntax::Style => {
                !name.is_empty()
                    && name.chars().all(in_style_name)
                    && run_around(source, range, in_style_name) == range
            }
            Syntax::Markup { svelte } => {
                if self.references.contains(&range) {
                    return identifier;
                }
                let run = run_around(source, range, in_attribute);
                if !is_name(name)
                    || starts_with_digit(name)
                    || attribute_name(source, run, svelte) != range
                {
                    return false;
                }
                // `max-size` is a name in one place and a subtraction in
                // another, where the names the template uses are in it.
                name.chars().all(in_identifier)
                    || (is_quoted(source, range)
                        || is_given_a_value(source, range)
                        || (!svelte && before.ends_with(['<', '/', '@', '#', ':'])))
                        && !self.uses_any_in(range)
            }
        }
    }

    /// Whether a name the template's expressions use is in `range`.
    fn uses_any_in(&self, range: ByteRange) -> bool {
        let mut references = self.references.iter();
        references.any(|used| used.start < range.end && range.start < used.end)
    }
}

/// Whether `text` is made as a name is, with `-` and `:` only between others.
fn is_name(text: &str) -> bool {
    text.starts_with(in_identifier)
        && text.ends_with(in_identifier)
        && text.chars().all(in_attribute)
}

/// Whether `text` is a number where no string or attribute holds it.
fn starts_with_digit(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
}

/// Whether `range` is all that stands between two quotes.
fn is_quoted(source: &str, range: ByteRange) -> bool {
    let quote = source[..range.start].chars().next_back();
    quote.is_some_and(|quote| {
        matches!(quote, '\'' | '"' | '`') && source[range.end..].starts_with(quote)
    })
}

/// Whether `range` is followed by the `=` of an attribute.
fn is_given_a_value(source: &str, range: ByteRange) -> bool {
    let value = source[range.end..].strip_prefix('=');
    value.is_some_and(|value| !value.starts_with(['=', '>']))
}

fn in_attribute(c: char) -> bool {
    in_identifier(c) || matches!(c, '-' | ':')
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
