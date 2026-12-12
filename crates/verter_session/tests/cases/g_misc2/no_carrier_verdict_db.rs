//! Architecture guard: the R22 carrier-verdict + carrier-provenance
//! substrate was removed. The typed-IR `TypeExpr::SyntheticSlotBinding`
//! variant fully replaces the old R22 substrate at the projector /
//! registry / reducer surface. Re-introducing any of these symbols
//! outside test fixtures / docs / guards is a regression and must fail
//! this static-grep gate.
//!
//! Discipline mirrors `no_legacy_walker.rs`:
//!
//!  - scans ONLY `crates/*/src/**/*.rs` (production source),
//!  - skips `_tests.rs` / `tests.rs` / files under a `tests/` segment,
//!  - strips line, block, and `#[cfg(test)] mod` modules before
//!    matching (so doc comments and inline tests do not trip the gate),
//!  - matches each symbol at identifier boundaries (so `Carrier`
//!    does NOT match `SyntheticCarrierKey` etc.).
//!
//! `PublishedSurfaceKind` is NOT forbidden —
//! `crate::component_meta_caches::PublishedSurfaceKind`
//! is a separate, live type that legitimately owns the same
//! identifier. Forbidding the bare token would false-positive on it.
//!
//! GUARD-LOCAL SCANNER RECORD (this is a justified identity-absence
//! scanner, NOT a structural assert):
//!
//!   scanner_invariant=r22_carrier_verdict_substrate_absent_from_production
//!   scanner_justification=Rust cannot prove "this identifier is absent
//!     from the entire production codebase and must never be reintroduced"
//!     — a compile-fail import would catch only a PUBLIC reintroduction,
//!     not a private type/module/field/accessor; retired-symbol absence is
//!     expressible only as a name-spelling source scan.
//!   mechanism_ruling=binding architecture design ruling
//!     (see `.claude/skills/type-cache-architecture/SKILL.md`): a source scanner
//!     is the justified mechanism for R22 retired-symbol absence (Rust cannot
//!     prove "identifier absent from the whole codebase / never reintroduced").
//!   hardening_rounds=0
//!   hardening_history=none — record adopted at this reorganization; no
//!     spelling-case add/broaden.

use crate::cases::g_misc0::production_source::{
    classified_as_dir, classified_as_dir_from, line_contains_identifier, preprocess,
};
use std::path::Path;

/// The shared retired-symbol scan checks these names even in generated data.
pub(in crate::cases) const RETIRED_SYMBOLS: &[&str] = &[
    // Host-owned verdict cache + its identity newtypes.
    "CarrierVerdictDb",
    "CarrierVerdictSlot",
    "CarrierIdentity",
    "CarrierVerdict",
    // Per-component sparse sidecar table + its value type.
    "CarrierProvenance",
    "CarrierProvenanceTable",
    "CarrierValueNodeId",
    // Field name on `ExpandedComponentTypes`.
    "carrier_provenance_table",
    // Accessor on `ProjectTypeStore`.
    "carrier_verdicts",
    // Module path of the retired `crate::carrier_verdict_db` module.
    "carrier_verdict_db",
    // NOTE: `PublishedSurfaceKind` is INTENTIONALLY omitted — the
    // live `crate::component_meta_caches::PublishedSurfaceKind`
    // is a different, kept type that legitimately owns the same
    // identifier.
];

pub(in crate::cases) fn is_self_excluded(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name == "no_carrier_verdict_db.rs")
}

/// Self-test: synthetic-fixture proves the scanner catches a
/// retired symbol. A guard that does not discriminate is a stub.
#[test]
fn no_carrier_verdict_db_self_test() {
    let synthetic = "pub fn caller() { let _x: CarrierVerdictDb = todo!(); }";
    let processed = preprocess(synthetic);
    let scanner_finds_it = RETIRED_SYMBOLS.iter().any(|sym| {
        processed
            .lines()
            .any(|line| line_contains_identifier(line, sym))
    });
    assert!(
        scanner_finds_it,
        "self-test: the scanner failed to detect a retired R22 \
         symbol in a synthetic production-shape fixture. The \
         RETIRED_SYMBOLS list or the scanner is broken."
    );

    // And: the scanner does NOT trip on a kept identifier that
    // happens to share a prefix with a forbidden one — e.g.
    // `SyntheticCarrierKey` legitimately contains "Carrier" but is
    // a kept type. Identifier-boundary discipline keeps it safe.
    let kept = "use verter_type_expr::SyntheticCarrierKey;";
    let processed_kept = preprocess(kept);
    let scanner_trips_on_kept = RETIRED_SYMBOLS.iter().any(|sym| {
        processed_kept
            .lines()
            .any(|line| line_contains_identifier(line, sym))
    });
    assert!(
        !scanner_trips_on_kept,
        "self-test: the scanner false-positives on `SyntheticCarrierKey` \
         — a KEPT identifier that shares the substring \"Carrier\" with \
         several retired symbols. Identifier-boundary discipline must \
         prevent this."
    );
}

/// Discriminating self-test for the top-level crate/`src` classifier:
/// `classified_as_dir` must hard-fail on a metadata IO error rather than
/// silently treating the path as a non-directory. This is the precise
/// difference from `Path::is_dir()`, which collapses EVERY metadata error
/// (including a `NotADirectory`/permission error) to `false` and would
/// drop a crate or whole `src/` subtree from the scan vacuously.
#[test]
fn retired_symbol_scanner_classified_as_dir_hard_fails_on_metadata_error_self_test() {
    let scratch = verter_test_support::unique_temp_dir("verter_no_carrier_classify");
    std::fs::create_dir_all(&scratch).expect("create scratch dir");

    // A real directory classifies as a directory.
    assert!(
        classified_as_dir(&scratch),
        "classifier must report an existing directory as a directory"
    );

    // A genuinely-absent path (`NotFound`) is a LEGITIMATE non-directory
    // answer — a crate root without a `src/` is simply skipped, NOT a
    // panic.
    let absent = scratch.join("definitely_absent").join("src");
    assert!(
        !classified_as_dir(&absent),
        "classifier must report a genuinely-absent (NotFound) path as a \
         non-directory WITHOUT panicking — a missing `src/` is a legitimate skip"
    );

    // Inject a deterministic non-NotFound failure; Windows maps the usual
    // file-as-directory probe to `NotFound`, so a real path is not portable.
    let panicked = std::panic::catch_unwind(|| {
        classified_as_dir_from(
            &scratch,
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "planted metadata refusal",
            )),
        )
    })
    .is_err();
    assert!(
        panicked,
        "classifier must hard-fail on a non-NotFound metadata error"
    );

    std::fs::remove_dir_all(&scratch).ok();
}
