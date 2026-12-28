//! Which ranges of a source hold one whole name, so that replacing the range
//! changes that name and nothing else.
//!
//! A range counts only where a parser found the name. What looks like one in
//! a comment, in text or in a longer string is none.

use std::collections::HashSet;
use std::path::Path;

use verter_css_syntax::{CssDialect, CssSource, Lexer, SyntaxToken, TokenFlags, TokenKind};
use verter_parser::utils::oxc::names::{is_name, names_of_scripts, Names as ScriptNames};
use verter_span::Span;

use crate::blocks::{blocks, ParsedBlock};
use crate::model::{Block, BlockKind, ByteRange};
use crate::session::{byte_range, Session};
use crate::surface::generic_parameters;
use crate::template::Template;

/// The places of one source that hold one whole name standing for one thing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Names(HashSet<ByteRange>);

impl Names {
    /// The names of the component itself.
    pub(crate) fn of_component(session: &Session) -> Self {
        let source = &*session.source;
        let blocks = blocks(session);
        let mut names = HashSet::new();
        for ParsedBlock { block, external } in &blocks {
            if *external {
                continue;
            }
            if block.kind == BlockKind::Style {
                let dialect = match block.lang() {
                    None | Some("postcss" | "pcss") => Some(CssDialect::Css),
                    Some(lang) => CssDialect::from_lang(lang),
                };
                if let Some(dialect) = dialect {
                    names.extend(style_names(source, block.content_range, dialect));
                }
            }
        }
        let scripts = names_in_scripts(session, &blocks).single;
        names.extend(scripts.into_iter().map(byte_range));
        let template = Template::read(session);
        let template = template.iter().flat_map(Template::names);
        names.extend(template.copied().map(byte_range));
        Self(names)
    }

    /// The names of the script or style file at `path`.
    pub(crate) fn of_file(path: &str, text: &str) -> Self {
        let extension = Path::new(path).extension().and_then(|it| it.to_str());
        let whole = ByteRange::new(0, text.len());
        Self(match extension {
            Some("ts" | "mts" | "cts") => script_names(text, false).collect(),
            Some("js" | "mjs" | "cjs" | "jsx" | "tsx") => script_names(text, true).collect(),
            Some("pcss" | "postcss") => style_names(text, whole, CssDialect::Css).collect(),
            Some(extension) => CssDialect::from_lang(extension)
                .map(|dialect| style_names(text, whole, dialect).collect())
                .unwrap_or_default(),
            None => HashSet::new(),
        })
    }

    /// Whether `range` is one name, all of it, that stands for one thing. What
    /// cannot be told is denied.
    pub(crate) fn holds_one(&self, range: ByteRange) -> bool {
        self.0.contains(&range)
    }
}

/// The names of the component's scripts that are not only what stands there.
pub(crate) fn shared_in_scripts(session: &Session) -> Vec<Span> {
    names_in_scripts(session, &blocks(session)).shared
}

fn names_in_scripts(session: &Session, blocks: &[ParsedBlock]) -> ScriptNames {
    let written = blocks.iter().filter(|parsed| !parsed.external);
    let scripts = written.map(|parsed| &parsed.block).filter(|block| {
        matches!(
            block.kind,
            BlockKind::Script | BlockKind::ScriptSetup | BlockKind::ScriptModule
        )
    });
    // What is read as JavaScript may hold tags.
    let is_jsx = |block: &Block| !matches!(block.lang(), Some("ts" | "typescript"));
    let scripts: Vec<_> = scripts
        .map(|block| (span(block.content_range), is_jsx(block)))
        .collect();
    let generics = generic_parameters(session, blocks.iter().map(|parsed| &parsed.block));
    names_of_scripts(&session.source, &scripts, generics.map(span))
}

fn span(range: ByteRange) -> Span {
    let offset = |at| u32::try_from(at).expect("the source is smaller than 4 GiB");
    Span::new(offset(range.start), offset(range.end))
}

fn script_names(source: &str, jsx: bool) -> impl Iterator<Item = ByteRange> {
    let whole = ByteRange::new(0, source.len());
    let names = names_of_scripts(source, &[(span(whole), jsx)], None);
    names.single.into_iter().map(byte_range)
}

fn style_names(
    source: &str,
    content: ByteRange,
    dialect: CssDialect,
) -> impl Iterator<Item = ByteRange> {
    let origin = span(content).start;
    let style = CssSource::new(content.slice(source).into(), origin)
        .expect("the source is smaller than 4 GiB");
    let tokens: Vec<SyntaxToken> = Lexer::new(&style, dialect).collect();

    let mut names = Vec::new();
    // For each open brace whether it is that of an interpolation.
    let mut braces = Vec::new();
    // Whether the token before leaves the name that follows it unfinished, as
    // in `&-active` and `#{$side}-width`.
    let mut continues = false;
    for (at, token) in tokens.iter().enumerate() {
        let range = ByteRange::new(token.start as usize, token.end as usize);
        let text = range.slice(source);
        let next = tokens.get(at + 1).map(|token| token.kind());
        let unfinished = continues || next.is_some_and(is_interpolation);
        let inner = |before: usize, after: usize| {
            (range.end - range.start >= before + after)
                .then(|| ByteRange::new(range.start + before, range.end - after))
        };
        // Not all of it is there, or not as it is spelled: an unfinished string
        // has no closing quote to leave out.
        let doubtful = token.contains_escape() || token.flags & TokenFlags::UNTERMINATED != 0;
        let name = match token.kind() {
            _ if unfinished || doubtful => None,
            TokenKind::Ident | TokenKind::ScssVariable => Some(range),
            TokenKind::Function => inner(0, 1),
            TokenKind::AtKeyword | TokenKind::Hash | TokenKind::LessVariable => inner(1, 0),
            TokenKind::String => inner(1, 1).filter(|content| is_name(content.slice(source))),
            _ => None,
        };
        names.extend(name);

        continues = match token.kind() {
            TokenKind::Delim => matches!(text, "&" | "$"),
            TokenKind::RightBrace => braces.pop() == Some(true),
            _ => false,
        };
        match token.kind() {
            TokenKind::LeftBrace => braces.push(false),
            kind if is_interpolation(kind) => braces.push(true),
            _ => {}
        }
    }
    names.into_iter()
}

fn is_interpolation(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::ScssInterpolationStart
            | TokenKind::LessInterpolationStart
            | TokenKind::StylusInterpolationStart
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names of a style sheet, in the order of the text.
    fn names<'s>(source: &'s str, path: &str) -> Vec<&'s str> {
        let mut names: Vec<_> = Names::of_file(path, source).0.into_iter().collect();
        names.sort_by_key(|range| range.start);
        names.iter().map(|range| range.slice(source)).collect()
    }

    #[test]
    fn a_style_sheet_holds_the_names_its_parser_finds() {
        let css =
            "/* red */ .card#main { color: rgb(1px 2px); --max-w: \"a b\" 'one' } @media x {}";
        let found = [
            "card", "main", "color", "rgb", "--max-w", "one", "media", "x",
        ];
        assert_eq!(names(css, "a.css"), found);
        assert_eq!(names(css, "a.txt"), [""; 0]);

        // A name an interpolation or the parent selector completes is not all
        // of it.
        let scss = "$side: left; // side\n.a { &-active { margin-#{$side}-width: $side } }";
        assert_eq!(
            names(scss, "a.scss"),
            ["$side", "left", "a", "$side", "$side"]
        );
        let less = "@side: left; .box-@{side}-end { color: @side }";
        assert_eq!(
            names(less, "a.less"),
            ["side", "left", "side", "color", "side"]
        );
    }

    /// A string the end of the file cuts off has no quote at its end.
    #[test]
    fn a_string_that_is_not_finished_holds_no_name() {
        for (css, found) in [
            ("a { b: \"é", ["a", "b"].as_slice()),
            ("a { b: 'one", &["a", "b"]),
            ("a { b: \"", &["a", "b"]),
            ("a { b: \"é\" \"c\"", &["a", "b", "é", "c"]),
        ] {
            for path in ["a.css", "a.scss", "a.less", "a.styl"] {
                assert_eq!(names(css, path), found, "{path}: {css}");
            }
        }
    }

    #[test]
    fn a_script_file_holds_the_names_its_parser_finds() {
        let script = "const a = 'x.y' // b";
        assert_eq!(names(script, "a.ts"), ["a"]);
        assert_eq!(names("const a = <b>c</b>", "a.jsx"), ["a", "b", "b"]);
    }
}
