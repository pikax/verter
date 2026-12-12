//! Call-site guard: the PRIMARY carrier provider-state admission + non-owned disposition
//! shapes route through the SINGLE `CarrierTransactionCoordinator`.
//!
//! This AUDITS the primary install/drop shapes of the carrier-sync race cluster: it
//! enumerates the textual `ProviderSyncState` admission-token installer shapes and the
//! reconcile-outcome consumers, and flags a raw carrier commit or a hand-rolled non-owned
//! disposition outside the coordinator (its body + the tracked declaration-closure
//! exemption). It is NOT a full class-closure: remaining bypass shapes — a named or discarded
//! `AdmitOutcome`, a consumed `Superseded` that omits its requeue, and generic struct-literal
//! installs on non-primary paths (a `..spread` or a helper-returned pre-stamped state) — stay
//! REVIEW-AUDITED pending the dedicated carrier-sync-concurrency hardening block. It catches
//! the simple dropped-outcome / vacant-resurrection / equal-key reintroductions the primary
//! predicates below cover, not every reintroduction of the class.
//!
//! Five predicates (primary-shape coverage):
//!   1. The admission token (`committed_ide_surface` / `commit_stamp`) is INSTALLED only in
//!      the coordinator body — the primary "installer" shape (narrowed for F6: the
//!      declaration overlay mutates ONLY the `Decl` kind, never the admission token). This
//!      covers the assignment form and the struct-literal `Some(..)` field-init form (a
//!      generic owned-state commit by construction); a `..spread` or a helper-returned
//!      pre-stamped state is a non-primary shape this textual predicate does not see.
//!   2. The removed raw free `commit_carrier_provider_state` never re-appears — the primary
//!      carrier commit path is `CarrierTransactionCoordinator::admit_owned`.
//!   3. Every file that consumes the opaque non-owned arm (`CarrierSyncDecision::NotOwned`)
//!      is enumerated AND routes it through the coordinator's `settle`.
//!   4. A carrier-sync gateway decision is never `let _ =`-dropped (its `#[must_use]` catches
//!      a bare-statement drop; the guard catches the explicit `let _ =` suppression).
//!   5. An `admit_owned` outcome is never `let _ =`-dropped — the `#[must_use]` `AdmitOutcome`
//!      forces consumption. Whether a consumed `Superseded` actually requeues is NOT
//!      statically enforced here: the primary interactive paths requeue, but a named or
//!      discarded outcome, or a consumed `Superseded` that omits its requeue, stays
//!      review-audited pending the carrier-sync-concurrency hardening block.

use std::fs;
use std::path::{Path, PathBuf};

/// The `crates/verter_lsp/src` root, from this test crate's manifest dir.
fn lsp_src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .join("crates")
        .join("verter_lsp")
        .join("src")
}

fn walk_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read_dir").flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.ends_with("server/tests") {
                continue;
            }
            walk_rs(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// Production (non-test) `verter_lsp` source files.
fn production_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    walk_rs(&lsp_src_root(), &mut files);
    files
        .into_iter()
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            !name.ends_with("_tests.rs")
        })
        .collect()
}

/// Drop `//` line comments so a doc/comment reference is not a false positive.
fn strip_line(line: &str) -> &str {
    match line.find("//") {
        Some(i) => &line[..i],
        None => line,
    }
}

/// The coordinator body — the SOLE admission-token installer + the definer of `settle`.
const COORDINATOR: &str = "external_ts/carrier_sync.rs";
/// The tracked declaration-closure exemption: it mutates ONLY the `Decl` kind / a fresh
/// decl-only state, never the receipt-attested IDE stamp / commit stamp (F6).
const DECL_CLOSURE_EXEMPTION: &str = "background_drain_decl_closure.rs";

/// Every production site that names the non-owned gateway arm `CarrierSyncDecision::NotOwned`.
/// A NEW site must be added here AND route the outcome through the coordinator's `settle`.
const NON_OWNED_SITES: &[&str] = &[
    // The coordinator: defines the arm + `settle`.
    "external_ts/carrier_sync.rs",
    // The `&self` gateway wrapper: PRODUCES the bootstrap `NotOwned` (returned `#[must_use]`,
    // so its caller must settle) and routes owned commits through `admit_owned`.
    "server/provider_state.rs",
    // The consumers — each settles the non-owned outcome.
    "server/sync_orchestration.rs",
    "sync_coordinator.rs",
    "workspace_scanner.rs",
    "background_drain.rs",
    "background_drain_owner_loss.rs",
];

/// The non-owned CONSUMERS (a subset of [`NON_OWNED_SITES`] excluding the coordinator body
/// and the producer wrapper) — each MUST route the outcome through the coordinator `settle`.
const NON_OWNED_CONSUMERS: &[&str] = &[
    "server/sync_orchestration.rs",
    "sync_coordinator.rs",
    "workspace_scanner.rs",
    "background_drain.rs",
    "background_drain_owner_loss.rs",
];

#[test]
fn carrier_commits_and_non_owned_decisions_route_through_the_coordinator() {
    let mut violations = Vec::new();
    let mut found = Vec::new();
    for path in production_files() {
        let rel = path.to_string_lossy().replace('\\', "/");
        let coordinator = rel.ends_with(COORDINATOR);
        let src = fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {rel}: {e}"));
        let mut has_non_owned = false;
        for (n, line) in src.lines().enumerate() {
            let code = strip_line(line);
            has_non_owned |= code.contains("CarrierSyncDecision::NotOwned");
            for rule in carrier_violations(code, coordinator) {
                violations.push(format!("{rel}:{}: {rule}", n + 1));
            }
        }
        if has_non_owned {
            let suffix = NON_OWNED_SITES
                .iter()
                .find(|s| rel.ends_with(*s))
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("UNENUMERATED::{rel}"));
            found.push(suffix);
        }
        // Check every registered consumer, even when its NotOwned site went away.
        if NON_OWNED_CONSUMERS.iter().any(|s| rel.ends_with(*s)) && !src.contains(".settle(") {
            violations.push(format!(
                "{rel}: non-owned carrier consumer must route through settle"
            ));
        }
    }
    found.sort();
    found.dedup();
    let mut expected: Vec<_> = NON_OWNED_SITES.iter().map(|s| s.to_string()).collect();
    expected.sort();
    if found != expected {
        violations.push(format!(
            "CarrierSyncDecision::NotOwned sites changed: expected {expected:?}, found {found:?}"
        ));
    }
    assert!(
        violations.is_empty(),
        "carrier coordinator bypasses:\n{}",
        violations.join("\n")
    );
}

// Keep the assignment and struct-literal exemptions local to those predicates.
// A raw call or dropped decision is a violation even in the coordinator.
fn carrier_violations(code: &str, coordinator: bool) -> impl Iterator<Item = &'static str> {
    let dropped = code.contains("let _ =");
    [
        (!coordinator
            && (code.contains(".committed_ide_surface =") || code.contains(".commit_stamp =")))
        .then_some("admission token assigned outside the coordinator"),
        (!coordinator
            && (code.contains("commit_stamp: Some(")
                || code.contains("committed_ide_surface: Some(")))
        .then_some("admission token installed by struct literal outside the coordinator"),
        code.contains("external_ts::commit_carrier_provider_state(")
            .then_some("raw carrier commit bypasses admit_owned"),
        (dropped
            && (code.contains("reconcile_carrier_source")
                || code.contains("reconcile_carrier_via_gateway")))
        .then_some("dropped carrier-sync gateway decision"),
        (dropped && code.contains("admit_owned(")).then_some("dropped admit_owned outcome"),
    ]
    .into_iter()
    .flatten()
}

// ---------------------------------------------------------------------------
// The guard predicates DISCRIMINATE — a planted raw bypass is caught (RED), and
// the coordinator-routed form is not (GREEN).
// ---------------------------------------------------------------------------

#[test]
fn guard_predicates_discriminate_a_planted_bypass() {
    let count = |line: &str, coordinator| carrier_violations(strip_line(line), coordinator).count();
    for bypass in [
        "state.commit_stamp = Some(incoming);",
        "state.committed_ide_surface = Some(stamp);",
        "commit_stamp: Some(incoming),",
        "committed_ide_surface: Some(stamp),",
    ] {
        assert_eq!(count(bypass, false), 1, "{bypass}");
        assert_eq!(count(bypass, true), 0, "{bypass}");
    }
    for bypass in [
        "crate::external_ts::commit_carrier_provider_state(&states, id, s, &r);",
        "let _ = coord.admit_owned(&states, id, state, &receipt);",
        "let _ = reconcile_carrier_source(id);",
        "let _ = reconcile_carrier_via_gateway(id);",
    ] {
        assert_eq!(count(bypass, false), 1, "{bypass}");
        assert_eq!(count(bypass, true), 1, "{bypass}");
    }
    for allowed in [
        "commit_stamp: None,",
        "committed_ide_surface: None,",
        "self.commit_carrier_provider_state(id, s, &r);",
        "// external_ts::commit_carrier_provider_state()",
        "if coord.admit_owned(..) == Superseded { .. }",
    ] {
        assert_eq!(count(allowed, false), 0, "{allowed}");
    }
}

#[test]
fn guard_allowlist_paths_exist() {
    // A stale allowlist entry (a renamed/removed file) is itself a guard rot — every
    // enumerated path must exist so the enumeration stays load-bearing.
    for suffix in NON_OWNED_SITES {
        let path = lsp_src_root().join(suffix);
        assert!(
            path.exists(),
            "enumerated non-owned site {suffix} does not exist — re-point the guard"
        );
    }
    assert!(
        lsp_src_root().join(DECL_CLOSURE_EXEMPTION).exists(),
        "the tracked declaration-closure exemption file does not exist — re-point the guard"
    );
}
