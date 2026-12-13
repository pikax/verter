//! LEGACY_GATE_SELF — framework parse-carrier confinement guards.
//!
//! Two static architecture guards for the framework parse-artifact
//! substrate (`FrameworkParseArtifact` + `CarrierParse`). There is no
//! carrier-access-token model to guard anymore: typed-carrier recovery
//! is a monomorphic first-party opener installed at registry-build time
//! (`open_vue_carrier` / `open_svelte_carrier`, each confined by
//! construction to its own adapter's artifacts), not a remintable
//! adapter-id capability.
//!
//!  * Production references to
//!    BOTH Vue parse tokens — the `ParsedSfc` type AND the `parse_sfc`
//!    producer function (a type-inferred `let parsed = parse_sfc(…)`
//!    call carries no `ParsedSfc` token and would escape a
//!    type-reference-only scan) — appear ONLY in the Vue-owned bridge
//!    allowlist: `crates/verter_parser/**`, `crates/verter_compiler/**`
//!    (the Vue compiler home incl. `framework_common/vue_bridge.rs`),
//!    and the named `verter_session` Vue-bridge files (`parse.rs`,
//!    `host_resolve/vue_script_extract.rs`,
//!    `typeinfo/adapters/vue/**`). Everything else reaches Vue parse
//!    data through the blessed `vue_parse()` /
//!    `carrier_for::<VueParseCarrier>` accessors.
//!
//!  * The raw
//!    `#[doc(hidden)] __carrier_downcast_ref` / `__carrier_downcast_arc`
//!    helpers (the UNREGISTERED-artifact form — the registered-artifact
//!    form was deleted entirely; registered typed-carrier recovery goes
//!    through the `open_vue_carrier` / `open_svelte_carrier` openers
//!    instead) appear ONLY in `verter_language::parse_artifact` (the
//!    definition), `verter_language::lib` (the re-export), and each
//!    adapter's own bridge module and frontend
//!    (`verter_compiler/src/framework_common/{vue_bridge,vue_carrier_frontend}.rs`,
//!    `verter_compiler/src/svelte/{carrier,carrier_frontend}.rs`); typed carrier use
//!    (`VueParseCarrier`) only inside the owning adapter/compiler
//!    paths.
//!
//! Scanner discipline mirrors `no_legacy_walker.rs`: production
//! `crates/*/src/**/*.rs` only, comments + string literals + inline
//! `#[cfg(test)]` modules stripped, `LEGACY_GATE_SELF`-marked files
//! skipped, identifier-boundary token matching.

use super::production_source::{
    is_test_file, line_contains_identifier, strip_inline_test_modules, Source,
};
use std::path::Path;

// ───────────────────────────── allowlists ─────────────────────────────

/// The Vue-owned bridge allowlist for the `ParsedSfc` / `parse_sfc`
/// tokens (path prefixes relative to the workspace root, `/`-separated).
const VUE_BRIDGE_ALLOWLIST: &[&str] = &[
    // The parser crate owns the type.
    "crates/verter_parser/",
    // The Vue compiler home (incl. framework_common/vue_bridge.rs).
    "crates/verter_compiler/",
    // The named verter_session Vue-bridge files.
    "crates/verter_session/src/parse.rs",
    "crates/verter_session/src/host_resolve/vue_script_extract.rs",
    "crates/verter_session/src/typeinfo/adapters/vue/",
];

/// The blessed raw-downcast homes (`__carrier_downcast_ref` /
/// `__carrier_downcast_arc` may appear nowhere else). The owning
/// crate's `lib.rs` is allowlisted for its `pub use` export line only —
/// it is the definition's export surface, not a consumer. Only the
/// UNREGISTERED-artifact form still exists; each adapter's own bridge
/// module calls it directly to recover its own typed carrier out of its
/// own unregistered parse (registered-artifact recovery goes through the
/// `open_vue_carrier` / `open_svelte_carrier` openers instead, which
/// name neither raw helper).
const RAW_DOWNCAST_ALLOWLIST: &[&str] = &[
    "crates/verter_language/src/parse_artifact.rs",
    "crates/verter_language/src/lib.rs",
    "crates/verter_compiler/src/framework_common/vue_bridge.rs",
    "crates/verter_compiler/src/framework_common/vue_carrier_frontend.rs",
    "crates/verter_compiler/src/svelte/carrier.rs",
    "crates/verter_compiler/src/svelte/carrier_frontend.rs",
];

/// Typed Vue carrier (`VueParseCarrier`) use is confined to the owning
/// adapter/compiler paths.
const TYPED_CARRIER_ALLOWLIST: &[&str] = &[
    "crates/verter_compiler/src/framework_common/vue_bridge.rs",
    "crates/verter_compiler/src/framework_common/vue_carrier_frontend.rs",
    "crates/verter_session/src/typeinfo/adapters/vue/",
];

// ───────────────────────────── the guards ─────────────────────────────

pub(super) fn check(src: &Source<'_>, violations: &mut Vec<String>) {
    // This policy alone blanks string literals. Never use the language
    // classifier's literal-preserving view for the carrier identifiers.
    let mut processed = None;
    for (tokens, allowlist) in [
        (&["ParsedSfc", "parse_sfc"][..], VUE_BRIDGE_ALLOWLIST),
        (
            &["__carrier_downcast_ref", "__carrier_downcast_arc"][..],
            RAW_DOWNCAST_ALLOWLIST,
        ),
        (&["VueParseCarrier"][..], TYPED_CARRIER_ALLOWLIST),
    ] {
        if allowlist.iter().any(|prefix| src.rel.starts_with(prefix))
            || !tokens.iter().any(|token| src.raw.contains(token))
        {
            continue;
        }
        let source = processed.get_or_insert_with(|| preprocess(src.raw));
        for (idx, line) in source.lines().enumerate() {
            if let Some(token) = tokens.iter().find(|t| line_contains_identifier(line, t)) {
                violations.push(format!(
                    "{}:{}: {token} outside {allowlist:?}: `{}`",
                    src.rel,
                    idx + 1,
                    line.trim()
                ));
            }
        }
    }
}

// ─────────────────── negative self-tests (scanner discipline) ───────────────────

#[test]
fn scanner_detects_misplaced_parsed_sfc_type_reference() {
    // A `ParsedSfc` TYPE reference in synthetic production source must
    // be detected by the token scanner.
    let synthetic = "\
pub(crate) fn misplaced(parsed: &verter_compiler::parser::types::ParsedSfc) {\n\
    let _ = parsed;\n\
}\n";
    let processed = preprocess(synthetic);
    assert!(
        processed
            .lines()
            .any(|l| line_contains_identifier(l, "ParsedSfc")),
        "scanner must detect a misplaced ParsedSfc type reference"
    );
}

#[test]
fn scanner_detects_misplaced_bare_parse_sfc_call() {
    // A type-inferred `let parsed = parse_sfc(…)` call carries NO
    // `ParsedSfc` token — the scanner must catch the producer-call
    // token itself.
    let synthetic = "\
pub(crate) fn misplaced(source: &str) {\n\
    let parsed = verter_compiler::framework_common::vue_bridge::parse_sfc(source, None, None);\n\
    let _ = parsed;\n\
}\n";
    let processed = preprocess(synthetic);
    assert!(
        !processed
            .lines()
            .any(|l| line_contains_identifier(l, "ParsedSfc")),
        "the bare-call fixture must NOT carry the type token (that is its point)"
    );
    assert!(
        processed
            .lines()
            .any(|l| line_contains_identifier(l, "parse_sfc")),
        "scanner must detect a misplaced bare parse_sfc(…) producer call"
    );
}

#[test]
fn scanner_detects_misplaced_raw_downcast_and_typed_carrier() {
    let synthetic = "\
fn sneaky(artifact: &FrameworkParseArtifact) {\n\
    let _ = verter_language::__carrier_downcast_ref::<VueParseCarrier>(artifact);\n\
}\n";
    let processed = preprocess(synthetic);
    assert!(
        processed
            .lines()
            .any(|l| line_contains_identifier(l, "__carrier_downcast_ref")),
        "scanner must detect a misplaced raw __carrier_downcast_ref call"
    );
    assert!(
        processed
            .lines()
            .any(|l| line_contains_identifier(l, "VueParseCarrier")),
        "scanner must detect misplaced typed-carrier use"
    );
}

#[test]
fn scanner_ignores_tests_comments_and_identifier_extensions() {
    // Doc comments / line comments are stripped.
    let commented = "\
/// Mentions ParsedSfc and parse_sfc historically.\n\
// parse_sfc in a line comment.\n\
pub fn live() {}\n";
    let processed = preprocess(commented);
    assert!(
        !processed
            .lines()
            .any(|l| line_contains_identifier(l, "ParsedSfc")
                || line_contains_identifier(l, "parse_sfc")),
        "preprocess must erase comment references"
    );
    // Inline #[cfg(test)] modules are stripped.
    let inline_tests = "\
pub fn live() {}\n\
#[cfg(test)]\n\
mod tests {\n\
    fn touch() { let _ = parse_sfc(\"\", None, None); }\n\
}\n";
    assert!(
        !preprocess(inline_tests)
            .lines()
            .any(|l| line_contains_identifier(l, "parse_sfc")),
        "preprocess must erase #[cfg(test)] mod bodies"
    );
    // Identifier-boundary discipline: extended identifiers do not match.
    let extended = "let parse_sfc_artifact = build(); type ParsedSfcLike = ();\n";
    let processed = preprocess(extended);
    assert!(
        !processed
            .lines()
            .any(|l| line_contains_identifier(l, "parse_sfc")
                || line_contains_identifier(l, "ParsedSfc")),
        "identifier-boundary matcher must not match extended identifiers"
    );
    // Test files are excluded by path classification.
    assert!(is_test_file(Path::new("crates/x/src/foo_tests.rs")));
    assert!(is_test_file(Path::new("crates/x/tests/guard.rs")));
    assert!(!is_test_file(Path::new("crates/x/src/foo.rs")));
}

fn strip_comments_and_strings(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let n = bytes.len();
    let mut i = 0usize;
    while i < n {
        let c = bytes[i];
        // Raw string r"..." / r#"..."# — blank the contents.
        if c == b'r' {
            let mut j = i + 1;
            let mut hashes = 0usize;
            while j < n && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < n && bytes[j] == b'"' {
                out.extend_from_slice(&bytes[i..=j]);
                let close: Vec<u8> = std::iter::once(b'"')
                    .chain(std::iter::repeat_n(b'#', hashes))
                    .collect();
                let mut k = j + 1;
                let mut closed = false;
                while k + close.len() <= n {
                    if &bytes[k..k + close.len()] == close.as_slice() {
                        out.extend_from_slice(&close);
                        i = k + close.len();
                        closed = true;
                        break;
                    }
                    out.push(if bytes[k] == b'\n' { b'\n' } else { b' ' });
                    k += 1;
                }
                if !closed {
                    i = n;
                }
                continue;
            }
        }
        // Regular string literal "..." — blank the contents.
        if c == b'"' {
            out.push(b'"');
            let mut k = i + 1;
            while k < n {
                if bytes[k] == b'\\' && k + 1 < n {
                    out.push(b' ');
                    out.push(b' ');
                    k += 2;
                    continue;
                }
                if bytes[k] == b'"' {
                    out.push(b'"');
                    k += 1;
                    break;
                }
                out.push(if bytes[k] == b'\n' { b'\n' } else { b' ' });
                k += 1;
            }
            i = k;
            continue;
        }
        // Line comment.
        if c == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            let mut k = i;
            while k < n && bytes[k] != b'\n' {
                out.push(b' ');
                k += 1;
            }
            i = k;
            continue;
        }
        // Block comment with nesting.
        if c == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            let mut depth = 1u32;
            out.push(b' ');
            out.push(b' ');
            let mut k = i + 2;
            while k < n && depth > 0 {
                if k + 1 < n && bytes[k] == b'/' && bytes[k + 1] == b'*' {
                    depth += 1;
                    out.push(b' ');
                    out.push(b' ');
                    k += 2;
                    continue;
                }
                if k + 1 < n && bytes[k] == b'*' && bytes[k + 1] == b'/' {
                    depth -= 1;
                    out.push(b' ');
                    out.push(b' ');
                    k += 2;
                    continue;
                }
                out.push(if bytes[k] == b'\n' { b'\n' } else { b' ' });
                k += 1;
            }
            i = k;
            continue;
        }
        out.push(c);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn preprocess(src: &str) -> String {
    strip_inline_test_modules(&strip_comments_and_strings(src))
}
