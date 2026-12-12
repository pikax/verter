//! LEGACY_GATE_SELF — `plain_script_dialect_from_file_language`
//! static architecture guard.
//!
//! Plain (non-carrier) script files parse under the dialect their
//! classified [`verter_language::FileLanguage`] row declares. The
//! registry is the SOLE plain-script dialect authority:
//!
//!  * the retired path-sniffing function `non_sfc_source_type` must
//!    not exist anywhere in production source (retired-symbol-gate
//!    style identifier ban, all `crates/*/src/**`);
//!  * the session parse/source-type surface (the files that compute
//!    OXC `SourceType`s for file content) must carry NO
//!    extension-suffix dialect sniffing — no `ends_with(".d.ts")` /
//!    `".tsx"` / `".jsx"` / kin, and no `.vue` routing by suffix:
//!    those files consume the classified `FileLanguage` row;
//!  * the replacement authority (`plain_script_source_type`, the
//!    `FileLanguage`-driven mapping) must exist in
//!    `crates/verter_session/src/parse.rs`.
//!
//! The RUNTIME half of this guard lives in
//! `src/plain_script_dialect_tests.rs` (classified-dialect fixtures
//! over `.tsx`/`.jsx`/`.js`/`.mjs`/`.cjs`/`.d.ts`, the JS module-kind
//! hazard pins, Vue byte-identity spot-checks) and in the exhaustive
//! `ScriptSourceType` → OXC `SourceType` parity matrix unit tests
//! beside `oxc_source_type_from_neutral` in `src/parse.rs`.
//!
//! Scanner discipline mirrors `no_legacy_walker.rs`: production
//! `crates/*/src/**/*.rs` only, comments + inline `#[cfg(test)]`
//! modules stripped, `LEGACY_GATE_SELF`-marked files skipped.

use super::production_source::{line_contains_identifier, Source};

/// The retired path-sniffing dialect function. Banned as an identifier
/// in ALL production source.
const RETIRED_SYMBOLS: &[&str] = &["non_sfc_source_type"];

/// The session parse/source-type computation surface: the files that
/// produce OXC `SourceType` values for file content. These consume the
/// classified `FileLanguage` row and must not re-sniff extensions.
const PARSE_SURFACE_FILES: &[&str] = &[
    "crates/verter_session/src/parse.rs",
    "crates/verter_session/src/host_executor.rs",
    "crates/verter_session/src/host_manage/eval_env.rs",
    "crates/verter_session/src/host_manage/eval_program.rs",
];

/// Extension-suffix dialect probes banned on the parse surface. The
/// list covers every extension the language registry classifies (and
/// the `.vue` carrier suffix) — dialect/carrier routing on these files
/// goes through the classified row, never the path.
const BANNED_SUFFIX_LITERALS: &[&str] = &[
    "\".d.ts\"",
    "\".d.mts\"",
    "\".d.cts\"",
    "\".ts\"",
    "\".tsx\"",
    "\".mts\"",
    "\".cts\"",
    "\".js\"",
    "\".jsx\"",
    "\".mjs\"",
    "\".cjs\"",
    "\".vue\"",
];

/// The replacement authority that must exist: the `FileLanguage`-driven
/// plain-script source-type derivation in `parse.rs`.
const AUTHORITY_FILE: &str = "crates/verter_session/src/parse.rs";
const AUTHORITY_SYMBOL: &str = "plain_script_source_type";

#[derive(Default)]
pub(super) struct Checks {
    surfaces: Vec<String>,
    defines_authority: bool,
}

impl Checks {
    pub fn check(&mut self, src: &Source<'_>, scanner: bool, violations: &mut Vec<String>) {
        let rel = src.rel;
        let surface = PARSE_SURFACE_FILES.contains(&rel);
        let retired = !scanner
            && RETIRED_SYMBOLS
                .iter()
                .any(|symbol| src.raw.contains(symbol));
        // Named parse surfaces and the authority have always been checked
        // independently of the marker exemption for the retired name.
        if surface {
            self.surfaces.push(rel.to_owned());
        }
        if rel == AUTHORITY_FILE {
            let definition = format!("fn {AUTHORITY_SYMBOL}");
            self.defines_authority = src.processed().contains(&definition);
        }
        if !retired && !surface {
            return;
        }
        for (idx, line) in src.processed().lines().enumerate() {
            if retired {
                for sym in RETIRED_SYMBOLS {
                    if line_contains_identifier(line, sym) {
                        violations.push(format!(
                            "{rel}:{} retired path-sniffing symbol `{sym}`",
                            idx + 1
                        ));
                    }
                }
            }
            if surface {
                if let Some(lit) = suffix_sniff_violation(line) {
                    violations.push(format!(
                        "{rel}:{} extension-suffix dialect sniff on {lit}: `{}`",
                        idx + 1,
                        line.trim()
                    ));
                }
            }
        }
    }

    pub fn finish(self, violations: &mut Vec<String>) {
        for &surface in PARSE_SURFACE_FILES {
            if !self.surfaces.iter().any(|file| file == surface) {
                violations.push(format!("{surface} missing — parse surface moved?"));
            }
        }
        if !self.defines_authority {
            violations.push(format!("{AUTHORITY_FILE} must define `{AUTHORITY_SYMBOL}`"));
        }
    }
}

/// `Some(banned_literal)` when a (comment-stripped) source line probes
/// a path suffix for a registry-classified extension: a banned suffix
/// literal co-resident with a suffix/containment probe call
/// (`ends_with` / `strip_suffix` / `contains`).
fn suffix_sniff_violation(line: &str) -> Option<&'static str> {
    const PROBES: &[&str] = &["ends_with", "strip_suffix", "contains"];
    if !PROBES.iter().any(|probe| line.contains(probe)) {
        return None;
    }
    BANNED_SUFFIX_LITERALS
        .iter()
        .find(|lit| line.contains(*lit))
        .copied()
}

// ===== discriminating self-tests for the detectors =====

#[test]
fn suffix_sniff_detector_discriminates() {
    // Violations: every probe form over a registry-classified suffix.
    for line in [
        r#"if canonical_id.ends_with(".d.ts") {"#,
        r#"        || canonical_id.ends_with(".d.mts")"#,
        r#"if id.ends_with(".tsx") { SourceType::tsx() } else"#,
        r#"let is_jsx = path.ends_with(".jsx");"#,
        r#"if canonical.ends_with(".vue") {"#,
        r#"let trimmed = canonical.strip_suffix(".mjs");"#,
    ] {
        assert!(
            suffix_sniff_violation(line).is_some(),
            "detector must flag suffix dialect sniff: `{line}`"
        );
    }
    // Clean lines: no probe call, or no banned literal.
    for line in [
        r#"let file_language = self.language_classifier.classify(canonical);"#,
        r#"let st = plain_script_source_type(&file_language);"#,
        r#"if name.ends_with("_tests.rs") {"#,
        r#"let ext = ".ts"; // mention without a probe"#,
    ] {
        assert!(
            suffix_sniff_violation(line).is_none(),
            "detector must not flag clean line: `{line}`"
        );
    }
}

#[test]
fn retired_symbol_detector_discriminates() {
    assert!(line_contains_identifier(
        "let st = non_sfc_source_type(canonical_id);",
        "non_sfc_source_type"
    ));
    // Identifier boundaries hold: a superstring identifier is not a hit.
    assert!(!line_contains_identifier(
        "fn parse_non_sfc_source_type_matrix() {}",
        "non_sfc_source_type"
    ));
}
