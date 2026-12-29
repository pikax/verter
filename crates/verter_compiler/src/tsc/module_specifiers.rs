//! Structural inventory of the MODULE SPECIFIERS in a generated TypeScript
//! carrier.
//!
//! Consumers that need to rewrite a carrier's specifiers (verter-tsc lowers
//! them onto its in-memory stub carriers) must edit exactly the specifier
//! string literals and nothing else. Locating them by scanning for `import(`
//! or `from ` is not that: the same bytes occur inside authored string
//! literals, template literals, comments, and regular expressions, and the
//! Options-API stub passes the user's authored script body through verbatim.
//! A scan therefore rewrites
//!
//! ```ts
//! const marker = 'import("@/Child.vue")' as const
//! ```
//!
//! into a different literal — silently changing the user's type and the
//! diagnostics they see.
//!
//! This module answers the same question from the PARSED program: every span
//! below is the source range of a real specifier node, so a caller splicing by
//! span cannot reach anything else. It is the Typed-IR-Only rule applied to the
//! one place a consumer was tempted to text-scan.

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::Visit;
use oxc_sourcemap::SourceMap;
use oxc_span::SourceType;
use verter_parser::oxc_parse::{leased_program_walk, refusals_within, Parser, StackUnavailable};

use crate::code_transform::{CodeTransform, SourceMapChainError, SourceMapOptions};

/// One module specifier: the byte range of its whole string literal, the
/// DECODED specifier it denotes, and the quote character it was written with.
///
/// The range covers the QUOTES, and `text` is the literal's VALUE rather than
/// its bytes, so a caller that wants to replace a specifier re-emits a whole
/// literal instead of splicing into the middle of one. That is what makes an
/// escaped specifier — `'..\\x'` on Windows, or `'./Ch\u0069ld.vue'` —
/// rewritable at all: splicing over the interior would corrupt the escape,
/// and skipping it would silently leave a real import un-rewritten.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleSpecifierSpan {
    /// Byte offset of the opening quote.
    pub start: usize,
    /// Byte offset one past the closing quote.
    pub end: usize,
    /// The specifier the literal DENOTES, with escapes decoded.
    pub text: String,
    /// The quote character the literal was written with, so a replacement can
    /// keep the carrier's existing style.
    pub quote: char,
}

/// Render `specifier` as a string literal delimited by `quote`, escaping what
/// the delimiter requires. The inverse of [`ModuleSpecifierSpan::text`], so a
/// round-trip through it is always a valid literal denoting exactly
/// `specifier` — including a Windows path full of backslashes.
///
/// Escapes everything a JS/TS string literal cannot carry raw: the delimiter,
/// the backslash, and the FOUR characters the grammar treats as line
/// terminators — `\n`, `\r`, and the Unicode separators U+2028 / U+2029.
/// A specifier containing any of the latter is exotic but reachable (a POSIX
/// path component may legally contain a newline), and emitting one raw does
/// not produce a wrong specifier — it produces an UNTERMINATED literal and a
/// cascade of syntax errors through the rest of the carrier.
#[must_use]
pub fn quote_module_specifier(specifier: &str, quote: char) -> String {
    let mut out = String::with_capacity(specifier.len() + 2);
    out.push(quote);
    for ch in specifier.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => {
                if ch == quote || ch == '\\' {
                    out.push('\\');
                }
                out.push(ch);
            }
        }
    }
    out.push(quote);
    out
}

/// Every module specifier in `source`, in ascending source order.
///
/// Covers the four positions a carrier can name a module from:
///
/// * `import … from "x"` / `export … from "x"` / `export * from "x"` —
///   declaration sources;
/// * `import("x")` in VALUE position — a dynamic import expression;
/// * `import("x")` in TYPE position — a `TSImportType`, which is what the
///   fallthrough widening emits (`typeof import("./Child.vue")["default"]`);
/// * `import x = require("y")` — a TS import-equals declaration.
///
/// The source is parsed as TSX so both the generated `.tsx` validation carriers
/// and the `.ts` public-API stubs are handled by one entry point, and as plain
/// TypeScript where that fails: `<T>(value: T) => value` is an element in TSX.
///
/// Returns `None` when the parse was not CLEAN — either the parser gave up
/// (`panicked`) or it recovered but reported diagnostics. Both mean "this
/// inventory has no answer", which is not the same as "there are no
/// specifiers"; a caller that conflated them would silently leave every
/// specifier in a broken carrier un-rewritten while believing it had done its
/// job, so a caller receiving `None` must fail closed VISIBLY.
///
/// Recovered errors are excluded deliberately, not incidentally: `panicked` is
/// false for a good many malformed sources (a duplicate `public public`
/// modifier, for one), and a recovering parser is free to synthesise nodes at
/// positions the author never wrote. Splicing on a span recovered from a source
/// we could not fully parse risks corrupting the carrier; declining to splice
/// at worst leaves a specifier un-absolutized, which surfaces as a
/// module-resolution diagnostic beside the syntax error that caused it.
///
/// A parse or walk-stack lease refused its stack is the typed
/// [`StackUnavailable`]: the inventory is not known, and neither is the
/// parse's cleanliness.
pub fn collect_module_specifier_spans(
    source: &str,
) -> Result<Option<Vec<ModuleSpecifierSpan>>, StackUnavailable> {
    match refusals_within(|| collect_unrecorded(source)) {
        (spans, None) => Ok(spans),
        (_, Some(unavailable)) => Err(unavailable),
    }
}

fn collect_unrecorded(source: &str) -> Option<Vec<ModuleSpecifierSpan>> {
    inventory_unrecorded(source, false).map(|inventory| inventory.specifiers)
}

/// A source's module specifiers and the `/// <reference path="…" />` files
/// its program reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleInventory {
    pub specifiers: Vec<ModuleSpecifierSpan>,
    /// `/// <reference path="…" />` values, each as the span of its quoted
    /// literal, from the shared program-reference inventory
    /// (`triple_slash_path_references`). They are file paths, not module
    /// names; a rewrite treats them as such.
    pub reference_paths: Vec<ModuleSpecifierSpan>,
}

/// [`collect_module_specifier_spans`] and the source's `path` references,
/// from one parse. `None` and `Err` exactly as there.
pub fn collect_module_inventory(source: &str) -> Result<Option<ModuleInventory>, StackUnavailable> {
    match refusals_within(|| inventory_unrecorded(source, true)) {
        (inventory, None) => Ok(inventory),
        (_, Some(unavailable)) => Err(unavailable),
    }
}

fn inventory_unrecorded(source: &str, references: bool) -> Option<ModuleInventory> {
    let allocator = Allocator::default();
    let parsed = [SourceType::tsx(), SourceType::ts()]
        .into_iter()
        .map(|source_type| Parser::new(&allocator, source, source_type).parse())
        .find(|parsed| !parsed.fatal_error && parsed.diagnostics.is_empty())?;
    let specifiers = collect_module_specifier_spans_from_program(source, &parsed.program)?;
    let reference_paths = if references {
        verter_parser::utils::oxc::script::route_inventory::triple_slash_path_references(
            &parsed.program,
        )
        .into_iter()
        .filter_map(|(range, text)| {
            let quote = source.get(range.clone())?.chars().next()?;
            Some(ModuleSpecifierSpan {
                start: range.start,
                end: range.end,
                text,
                quote,
            })
        })
        .collect()
    } else {
        Vec::new()
    };
    Some(ModuleInventory {
        specifiers,
        reference_paths,
    })
}

/// A source whose module specifiers were replaced through [`CodeTransform`].
#[derive(Debug, Clone)]
pub struct RewrittenSpecifiers {
    pub text: String,
    /// Each replaced specifier as `(new, old)` values, in text order.
    pub replaced: Vec<(String, String)>,
    /// The map of `text`: back to the source, or, when the rewrite carried
    /// a map whose generated text is the source, that map's positions.
    pub map: SourceMap<'static>,
}

/// Replace each specifier of `spans` (the inventory of `source`) that
/// `rewrite` answers `Some` for, re-emitting the whole literal in its quote
/// style. `carried` is a map whose generated text is `source`; the result's
/// map then answers that map's positions for the rewritten text
/// ([`CodeTransform::chain_source_map`]).
///
/// # Errors
///
/// [`SourceMapChainError`] when `carried` names a position `source` does
/// not have.
pub fn rewrite_module_specifiers(
    source: &str,
    spans: &[ModuleSpecifierSpan],
    rewrite: impl Fn(&str) -> Option<String>,
    carried: Option<&SourceMap<'_>>,
) -> Result<RewrittenSpecifiers, SourceMapChainError> {
    let allocator = Allocator::default();
    let mut transform = CodeTransform::new(source, &allocator);
    let mut replaced = Vec::new();
    for span in spans {
        let Some(replacement) = rewrite(&span.text) else {
            continue;
        };
        transform.overwrite(
            span.start as u32,
            span.end as u32,
            &quote_module_specifier(&replacement, span.quote),
        );
        replaced.push((replacement, span.text.clone()));
    }
    let map = match carried {
        Some(map) => transform.chain_source_map(map)?,
        // The map's one source is `source`; a map without a source row
        // carries no source positions.
        None => transform
            .generate_map(
                SourceMapOptions::new()
                    .with_source("source")
                    .include_content(false),
            )
            .map_err(|_| SourceMapChainError::MapNotCaptured)?,
    };
    Ok(RewrittenSpecifiers {
        text: transform.build_string(),
        replaced,
        map,
    })
}

/// Inventory an already-parsed generated contract without parsing it again.
pub(crate) fn collect_module_specifier_spans_from_program(
    source: &str,
    program: &Program<'_>,
) -> Option<Vec<ModuleSpecifierSpan>> {
    let mut collector = SpecifierCollector {
        source,
        spans: Vec::new(),
    };
    leased_program_walk(program, || collector.visit_program(program)).ok()?;
    collector.spans.sort_by_key(|span| span.start);
    collector.spans.dedup_by_key(|span| span.start);
    Some(collector.spans)
}

struct SpecifierCollector<'s> {
    source: &'s str,
    spans: Vec<ModuleSpecifierSpan>,
}

impl SpecifierCollector<'_> {
    /// Record a string-literal node as a specifier.
    ///
    /// Record a string-literal node as a specifier, taking its DECODED value
    /// and its quote character from the parsed node rather than from the bytes.
    fn record(&mut self, literal: &StringLiteral<'_>) {
        let start = literal.span.start as usize;
        let end = literal.span.end as usize;
        let quote = self
            .source
            .get(start..end)
            .and_then(|raw| raw.chars().next())
            .filter(|ch| *ch == '\'' || *ch == '"');
        let Some(quote) = quote else {
            return;
        };
        self.spans.push(ModuleSpecifierSpan {
            start,
            end,
            text: literal.value.as_str().to_string(),
            quote,
        });
    }

    /// Record a NO-SUBSTITUTION template literal as a specifier.
    ///
    /// The recorded quote is a double quote, not a backtick: a replacement is
    /// emitted as an ordinary string literal, which denotes the same specifier
    /// and keeps [`quote_module_specifier`] from having to reason about `${`
    /// interpolation syntax. The literal KIND therefore changes when — and only
    /// when — the specifier is actually rewritten.
    fn record_template(&mut self, template: &TemplateLiteral<'_>) {
        if !template.expressions.is_empty() {
            return;
        }
        let [quasi] = template.quasis.as_slice() else {
            return;
        };
        let Some(cooked) = quasi.value.cooked.as_ref() else {
            return;
        };
        self.spans.push(ModuleSpecifierSpan {
            start: template.span.start as usize,
            end: template.span.end as usize,
            text: cooked.as_str().to_string(),
            quote: '"',
        });
    }
}

impl<'a> Visit<'a> for SpecifierCollector<'_> {
    fn visit_import_declaration(&mut self, decl: &ImportDeclaration<'a>) {
        self.record(&decl.source);
        oxc_ast_visit::walk::walk_import_declaration(self, decl);
    }

    fn visit_export_from_declaration(&mut self, decl: &ExportFromDeclaration<'a>) {
        self.record(&decl.source);
        oxc_ast_visit::walk::walk_export_from_declaration(self, decl);
    }

    fn visit_export_all_declaration(&mut self, decl: &ExportAllDeclaration<'a>) {
        self.record(&decl.source);
        oxc_ast_visit::walk::walk_export_all_declaration(self, decl);
    }

    fn visit_import_expression(&mut self, expr: &ImportExpression<'a>) {
        match &expr.source {
            Expression::StringLiteral(literal) => self.record(literal),
            // A NO-SUBSTITUTION template literal is an ordinary static
            // specifier that happens to be written with backticks
            // (import(`./Child.vue`)), and a carrier that moves to another
            // directory needs it rewritten exactly as much as the quoted form.
            //
            // A template WITH substitutions is not statically knowable — its
            // specifier depends on runtime values — so it is deliberately left
            // alone rather than guessed at.
            Expression::TemplateLiteral(template) => self.record_template(template),
            _ => {}
        }
        oxc_ast_visit::walk::walk_import_expression(self, expr);
    }

    fn visit_ts_import_type(&mut self, ty: &TSImportType<'a>) {
        self.record(&ty.source);
        oxc_ast_visit::walk::walk_ts_import_type(self, ty);
    }

    fn visit_ts_import_equals_declaration(&mut self, decl: &TSImportEqualsDeclaration<'a>) {
        if let TSModuleReference::ExternalModuleReference(reference) = &decl.module_reference {
            self.record(&reference.expression);
        }
        oxc_ast_visit::walk::walk_ts_import_equals_declaration(self, decl);
    }
}

#[cfg(test)]
#[path = "module_specifiers_tests.rs"]
mod module_specifiers_tests;
