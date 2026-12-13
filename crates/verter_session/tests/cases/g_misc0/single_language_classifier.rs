//! LEGACY_GATE_SELF — language classification and FFI checks for the shared source scan.
//!
//! `single_language_classifier` pins the file-language routing authority:
//!
//!  * exactly ONE language-kind definition exists in the workspace — the
//!    open `FileLanguage` descriptor in `crates/verter_language` (no
//!    `FileKind` re-introduction; the retired enum names also sit in the
//!    `no_legacy_walker.rs::RETIRED_SYMBOLS` gate);
//!  * carrier path-extension literals (`.vue` / `.svelte` / `.astro`)
//!    appear ONLY in `verter_language` (the registry's own rows) plus a
//!    NAMED frozen allowlist of Vue-owned paths (Vue compiler/codegen
//!    paths, the Vue adapter surfaces, and the not-yet-swept LSP/MCP
//!    feature files). The allowlist is shrink-only: removing literals
//!    from a file means deleting its entry; ADDING a file to the list is
//!    an architecture decision, not a convenience.
//!
//! The FFI classification check requires that no
//! silent `"vue"` default exists in `verter_ffi` — an absent kind
//! classifies through `LanguageRegistry::classify_static(path)` and a
//! missing path is a typed error (behavior halves live in
//! `verter_ffi::convert::tests`).
//!
//! Scanner discipline mirrors `no_legacy_walker.rs`: production
//! `crates/*/src/**/*.rs` only, comments + inline `#[cfg(test)]` modules
//! stripped, `LEGACY_GATE_SELF`-marked files skipped.

use super::production_source::{line_contains_identifier, preprocess, Source};

/// The ONE crate allowed to define the language descriptor and to name
/// carrier extensions as data rows.
const LANGUAGE_AUTHORITY_SEGMENT: &str = "crates/verter_language/src";

/// Frozen Vue-owned allowlist for carrier path-extension literals,
/// workspace-relative. Shrink-only.
const CARRIER_LITERAL_ALLOWLIST: &[&str] = &[
    // Vue compiler / parser paths (frozen-Vue surface; component-name
    // suffix strips). The `ide/script/{setup,options_api}.rs` rows are GONE:
    // dropping the in-project `.vue`-import specifier rewrite removed their last
    // carrier-extension literal (this shrink-only list contracts as each surface
    // sheds its carrier literal).
    "crates/verter_compiler/src/compile/helpers.rs",
    "crates/verter_compiler/src/ide/mod.rs",
    // Import-resolution extension tables (resolution data, not
    // classification — `extension_priority` / project-coverage /
    // eval-extension lists stay carrier-aware by design).
    "crates/verter_workspace/src/filesystem.rs",
    "crates/verter_workspace/src/memory.rs",
    "crates/verter_workspace/src/project_graph.rs",
    // Vue-semantic session surfaces (Vue parse/extract paths; rows
    // shrink as each surface moves behind the Vue carrier accessors).
    // Host-management and native/browser binding surfaces carry no row:
    // their framework choices route through the host's language
    // classifier, never a carrier-extension literal.
    "crates/verter_session/src/host_resolve/virtual_file_pipeline.rs",
    // Workspace resolver `.vue`-aware routing (resolution data, not
    // classification).
    // LSP / MCP / tooling feature files (frozen here so no NEW file grows
    // a literal). The LSP feature / server routing files and the MCP tool
    // surface were de-Vue-gated (carrier routing is carrier-generic, pinned
    // by `carrier_lsp_routing_has_no_hardcoded_vue_gate` and the MCP
    // Svelte-carrier ingestion tests), so their rows are gone from this
    // shrink-only list.
    "crates/verter_lsp/src/test_harness.rs",
    "crates/verter_tsc/src/tsconfig.rs",
    // The DX-baseline measurement harness — a deliberately self-contained
    // reference reimplementation used for perf comparison, NOT the shared
    // production classifier. Its `authored_uri_for` (`.vue.tsx`/`.vue.ts` →
    // `.vue`) and the import-rewrite specifier handling do `.vue`-aware path
    // stripping inside the baseline only; they never feed the production
    // `LanguageRegistry`. Frozen here so no NEW production literal grows.
    "crates/verter_dx_baseline/src/artifact_overlay.rs",
    "crates/verter_dx_baseline/src/materialize.rs",
    // The Svelte CSS-conformance corpus generator — a dev/CI-only,
    // non-published tooling crate. Its lone `.svelte` literal COUNTS the
    // fixtures the generator EMITS (the generator's fixed output format); it
    // performs no production language routing and never feeds the production
    // `LanguageRegistry` (the same self-contained-tooling distinction as
    // `verter_dx_baseline`). Frozen here so no NEW production literal grows.
    "crates/verter_svelte_conformance/src/generate.rs",
];

#[derive(Default)]
pub(super) struct Checks {
    definitions: Vec<String>,
    live_allowlist: Vec<String>,
    saw_ffi: bool,
}

impl Checks {
    pub fn check(&mut self, src: &Source<'_>, scanner: bool, violations: &mut Vec<String>) {
        let rel = src.rel;
        let allowed = CARRIER_LITERAL_ALLOWLIST.contains(&rel);
        let ffi = !scanner && rel.starts_with("crates/verter_ffi/src/");
        self.saw_ffi |= ffi;

        // The allowlist is checked even for marked sources. FileKind also
        // covers ExportGraphFileKind. Stripping never creates these tokens.
        if (scanner && !allowed)
            || !(ffi
                || src.raw.contains("FileKind")
                || src.raw.contains("FileLanguage")
                || line_has_carrier_extension_check(src.raw).is_some())
        {
            return;
        }

        let mut has_literal = false;
        for (idx, line) in src.processed().lines().enumerate() {
            if let Some(ext) = line_has_carrier_extension_check(line) {
                has_literal = true;
                if !scanner && !allowed && !rel.starts_with(LANGUAGE_AUTHORITY_SEGMENT) {
                    violations.push(format!(
                        "{rel}:{} carrier literal `{ext}` outside the registry and allowlist",
                        idx + 1
                    ));
                }
            }
            if scanner {
                continue;
            }
            if line_contains_identifier(line, "FileKind")
                || line_contains_identifier(line, "ExportGraphFileKind")
            {
                violations.push(format!("{rel}:{} retired language-kind enum", idx + 1));
            }
            if line.contains("enum FileLanguage") {
                self.definitions.push(rel.to_owned());
            }
            if ffi {
                if line.contains("unwrap_or(\"vue\")") || line.contains("unwrap_or_else(|| \"vue\"")
                {
                    violations.push(format!("{rel}:{} silent vue default", idx + 1));
                }
                if line_contains_identifier(line, "ffi_file_kind_to_host") {
                    violations.push(format!("{rel}:{} retired ffi_file_kind_to_host", idx + 1));
                }
            }
        }
        if allowed && has_literal {
            self.live_allowlist.push(rel.to_owned());
        }
    }

    pub fn finish(self, violations: &mut Vec<String>) {
        if self.definitions != ["crates/verter_language/src/language.rs"] {
            violations.push(format!(
                "FileLanguage must be defined exactly once in verter_language, found {:?}",
                self.definitions
            ));
        }
        for &rel in CARRIER_LITERAL_ALLOWLIST {
            if !self.live_allowlist.iter().any(|file| file == rel) {
                violations.push(format!("stale CARRIER_LITERAL_ALLOWLIST row {rel} (missing file or no carrier literal)"));
            }
        }
        if !self.saw_ffi {
            violations.push("verter_ffi production sources must be scannable".to_owned());
        }
    }
}

/// `Some(ext)` when the (comment-stripped) line performs a carrier
/// extension CHECK: an `ends_with(".vue")`-style suffix classification
/// or a bare extension string literal (`".vue"` / `".svelte"` /
/// `".astro"` — suffix strips, extension tables, equality matches).
/// Fixture paths like `"/src/App.vue"` are NOT extension checks and do
/// not match.
fn line_has_carrier_extension_check(line: &str) -> Option<&'static str> {
    [
        ("\".vue\"", ".vue"),
        ("\".svelte\"", ".svelte"),
        ("\".astro\"", ".astro"),
    ]
    .into_iter()
    .find_map(|(literal, ext)| line.contains(literal).then_some(ext))
}

// ===== discriminating self-tests for the extension-check detector =====

#[test]
fn extension_check_detector_discriminates() {
    // A raw literal must be preserved exactly once, including line breaks.
    // Duplicating its body invents tokens and shifts later source locations.
    let raw = "let text = r#\"first\n// second\"#;\nlet suffix = \".astro\";";
    assert_eq!(preprocess(raw), raw);

    assert_eq!(
        line_has_carrier_extension_check(r#"if path.ends_with(".vue") {"#),
        Some(".vue")
    );
    assert_eq!(
        line_has_carrier_extension_check(r#"let stripped = name.trim_end_matches(".vue");"#),
        Some(".vue")
    );
    assert_eq!(
        line_has_carrier_extension_check(r#"if ext == ".svelte" {"#),
        Some(".svelte")
    );
    // Fixture paths and registry constructors are NOT extension checks.
    assert_eq!(
        line_has_carrier_extension_check(r#"let id = "/src/App.vue";"#),
        None
    );
    assert_eq!(
        line_has_carrier_extension_check("let lang = FileLanguage::vue();"),
        None
    );
    assert_eq!(
        line_has_carrier_extension_check(r#"let glob = "**/*.svelte".to_string();"#),
        None
    );
}
