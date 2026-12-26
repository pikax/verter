#!/usr/bin/env node
// Canonical Rust gate CLI.
//
// SECURITY: this binary runs only the real gate (prerequisites → real harness smokes → archive/list →
// Surface 1 + the shipped-cfg lane → verdict). The Surface and shipped-cfg lanes run concurrently when
// the ceiling allows it, serial otherwise; neither can be switched off.
// `--prepare` is a warm utility,
// never a gate PASS. No test-seam, classifier hook, custom-command
// mode, or env var can make this CLI return the success contract without
// building and running the suite. Internals live in `gate-internals.mjs`;
// the self-test imports them in-process, never via a flag here.
//
// OPERATION-SCOPED EXIT SEMANTICS (read this before trusting an exit 0)
//   `exit 0` means "the requested OPERATION succeeded" — it is scoped to the mode you ran, NOT a blanket
//   gate pass. Concretely:
//     * `node scripts/gate.mjs` and `node scripts/gate.mjs --exhaustive` are THE GATE. Their exit 0 means
//       the provider-free core Surface 1 built AND passed AND the shipped-cfg guard's compile check and
//       contract run both passed under `no-debug-assertions`. Real providers, Svelte conformance,
//       compile contracts, and proto freshness are separate CI lanes.
//     * `--prepare` is a WARM-PASS only. Its exit 0 means PREPARED (the archive built + the first-launch
//       assessment was warmed) — tests were NOT run, so it is NEVER a gate pass. Its success output carries
//       the `PREPARED_NOT_GATE` marker and contains no `PASS` token precisely so a CI `grep PASS` cannot
//       mistake it for a verdict.
//     * `--help` exits 0 after printing this usage — also not a gate pass.
//   `--help` and `--prepare` are both MUTUALLY EXCLUSIVE and argv-strict (a stray flag/positional alongside
//   either is a usage error, exit 127), so neither exit-0 mode can be reached with junk arguments.
//
// PURPOSE
//   Builds the workspace test archive ONCE via `cargo nextest archive` (dev profile) and runs the
//   provider-free core selection with `cargo nextest run` (per-test PROCESS ISOLATION) — ONE full build,
//   ONE core run. Provider suites and Svelte conformance have separate execution models.
//   See docs/contributing/gate-performance.md. That is SURFACE 1. Deliberate
//   shared-process coverage — the class the former
//   Surface 2 existed for — now lives INSIDE that one universe as
//   `verter_session/tests/cases/shared_process_contract.rs`: ordinary `#[test]` functions that perform
//   many operations sequentially (create/use/drop/recreate; multiple hosts alive at once; repeated edits;
//   scheduler shutdown+restart; `OnceLock` lifecycle; failure then recovery) inside the ONE process
//   nextest gives that test — not a second archive, not a second run.
//   After archive/list and every post-list precondition, Surface 1 plus the shipped-cfg guard are the
//   gate verdict. Surface 1 overlaps the small serial SHIPPED-CFG GUARD described below — NOT a second
//   whole-workspace archive/run — covering behaviour that can differ only because `debug_assertions` /
//   `overflow-checks` are off. Every build command issued is a `--workspace` archive build (for surface
//   1), a `--workspace` compile-only check, or a tiny package-scoped build (for the guard), so the gate
//   NEVER issues the package-scoped `cargo test -p verter_session` resolution and so structurally
//   cannot incur the recompile that resolution caused (see "Canonical feature set" below).
//
// SHIPPED-CFG GUARD — WHAT IT COVERS AND WHAT IT DOES NOT
//   `debug_assert!` does NOT evaluate its argument when `debug_assertions` is off, and
//   `#[cfg(debug_assertions)]` items do not exist there. Every shipped artifact (the LSP binary, napi,
//   wasm) is built that way. So a side effect written inside a `debug_assert!` argument — the real,
//   shipped shape being `debug_assert!(session.commit_completed())`, where the call performs a state
//   transition — executes in every debug test and in NO shipped build. Nothing in Surface 1 sees that (it
//   is a debug build), and `cargo check --workspace --release` compiles the shipped cfg but RUNS NOTHING,
//   so it cannot observe a runtime no-op.
//   Per the SINGLE-TEST-UNIVERSE directive, this is deliberately NOT the former Surface 3 (a second
//   15,454-test whole-workspace archive+run). It is TWO small, targeted mechanisms:
//     (a) `cargo check --workspace --all-targets --profile no-debug-assertions` — a COMPILE-ONLY check.
//         Catches items wrongly hidden behind `cfg(debug_assertions)` and cross-crate APIs that vanish
//         under the shipped configuration, without running anything.
//     (b) `cargo nextest run -p verter_shipped_cfg_contract --cargo-profile no-debug-assertions` — a
//         SMALL, PACKAGE-SCOPED build+run (not `--workspace`) of a dedicated crate
//         (crates/verter_shipped_cfg_contract) whose tests are the ONLY things in this repo that RUN with
//         `debug_assertions` off. Two profile-sanity canaries prove the alternate profile actually took
//         effect (they fail loudly under `dev`); the rest are real `VerterHost` scenarios exercising the
//         production code paths this block's audit found relying on `#[cfg(debug_assertions)]`
//         non-breaking oracle cross-checks.
//   Retained ONLY until semantic dependence on `debug_assertions`/overflow-checks is structurally
//   eliminated (no semantic work inside `debug_assert!`, no semantic production code behind
//   `cfg(debug_assertions)`, explicit `checked_*`/`wrapping_*`/`saturating_*` arithmetic) — once that
//   holds, `no-debug-assertions` becomes the canonical full-test profile and this guard is removed
//   entirely. As of this block: an audit of every `debug_assert!`/`debug_assert_eq!`/`debug_assert_ne!`
//   call in `crates/*/src` found none performing semantic work (134 call-bearing sites, all pure
//   observation — `is_none`/`len`/`matches!`/etc.) and every production `#[cfg(debug_assertions)]` block
//   is a non-breaking diagnostic cross-check whose result never changes the returned value; explicit
//   overflow-safe arithmetic was NOT audited workspace-wide and is out of scope for this block — so the
//   guard stays.
//   NOT COVERED, explicitly: this is not an optimised build of the workspace. The profile inherits dev
//   codegen (workspace crates at opt-level 0, dependencies at opt-level 2 exactly as `dev`, no LTO, many
//   codegen units), so optimisation-, inlining- and LTO-dependent behaviour is out of
//   scope. `verter_shipped_cfg_contract` covers only the code paths its own tests exercise, not the whole
//   workspace — a `debug_assertions`-dependent regression outside that crate's reach is not covered by
//   the guard (though `cargo check --profile no-debug-assertions --all-targets` still compiles it).
//
// CANONICAL WORKSPACE RESOLUTION (why no `-p verter_session`)
//   Surface 1 consumes the one `cargo nextest archive --workspace` universe. The retired package-scoped
//   `cargo test -p verter_session --tests` command redundantly replayed tests Surface 1 already owned and
//   could force another Cargo resolution/build. Deliberate shared-process contracts now live inside the one
//   archive-backed Surface 1 run, so the production gate never issues that package-scoped blanket replay.
//   It does NOT use `--all-features` (the repo has slow/external feature gates) and does NOT mutate Cargo.toml.
//
// EQUIVALENCE TO THE TWO-COMMAND GATE
//   The legacy gate was: `cargo nextest run --workspace` then `cargo test -p verter_session --tests`. The
//   SINGLE-TEST-UNIVERSE directive retired the second command as a blanket rerun (it executed the SAME
//   archive the first already built and its shared-process rationale — nextest isolates every test in its
//   own process — was real but its blanket-replay implementation was weak: detection depended on
//   incidental ordering, a leak could be masked by another test resetting state, and unrelated tests
//   turned flaky merely by sharing a process). Deliberate shared-process coverage now lives INSIDE surface
//   1's one archive/run as `verter_session/tests/cases/shared_process_contract.rs` — see PURPOSE above.
//
// SAFETY MODEL (pure Node + OS-native tools; ZERO new compiled binaries)
//   1. Runner-owned targets: the archive/list front half uses <runnerTarget>; post-list Surface and shipped
//      lanes use pairwise-disjoint <runnerTarget>/l/<lane> Cargo targets (terse, so Windows linker outputs
//      stay inside MAX_PATH) plus separate gate work/extract/output roots. CARGO_TARGET_DIR is forced per lane (override controls only the runner parent), so no lane
//      shares a Cargo lock or timing source with another and cleanup never targets developer target/debug.
//   2. Single-flight mutex: an atomic mkdir lockdir with a gate-owned sentinel (storing the owning repo
//      realpath) + owner.json + start-identity. A LIVE holder => REFUSE (LOCK-REFUSED). A dead/stale
//      holder => reclaim via atomic rename (never bare rm of a live holder's dir), defeating PID reuse via
//      process start identity. EVERY reclaim path (including a crashed mid-init lock with no owner.json)
//      refuses unless the sentinel's stored repo realpath equals ours — a foreign checkout's lock is never
//      deleted.
//   3. Process containment: POSIX => the step is spawned detached (its own process group, PGID==PID) and
//      reaped with a negative-PGID SIGTERM→grace→SIGKILL (the whole cargo→rustc→test-binary tree inherits
//      the PGID), then a VERIFICATION poll confirms the group is actually dead. Windows => `taskkill /PID
//      <pid> /T /F` (tree kill) + a re-query poll. This is NOT a hostile-code sandbox: a build script that
//      deliberately setsid/daemonizes can escape — the provenance sweep is the backstop (the bash runner
//      has the same limitation).
//   4. Provenance sweep: after any abnormal termination, TERM→KILL any cargo/rustc/cargo-nextest/nextest
//      process whose command line references the RUNNER-OWNED target dir (NOT the repo root), so a
//      developer's interactive cargo / rust-analyzer (which carry the repo root but write target/debug) is
//      never touched.
//   5. Whole-gate hard timeout (default 80m, --timeout) — a deadline for the ENTIRE gate, not per-step. It
//      covers the archive build, surface 1, and the shipped-cfg guard; it is absolute across both
//      post-list lanes (concurrent or serial, per deriveGateLaneResourceSplit's `concurrent` flag) and
//      the shipped check→contract transition. On expiry every registered forest is reaped; exit 124.
//   6. Aggregate stall detector with SEPARATE build vs test phases:
//        BUILD phase (the archive build): progress = stdout/stderr byte growth OR runner-owned target-tree
//          artifact growth (file-count + newest-mtime, bounded scan). A long silent rustc is NOT a stall.
//        TEST phase (the Surface and shipped-contract nextest runs): progress = stdout/stderr byte growth
//          ONLY. Target-tree growth is NOT a valid test liveness signal; a silent test binary IS a hang.
//      Any live lane's progress advances one aggregate vector; completed lanes cannot keep a survivor alive.
//      Default stall 12m (--stall). On stall: reap all registered forests + sweep; exit 125.
//   7. Spotlight marker (macOS): a <runnerTarget>/.metadata_never_index file is written so Spotlight does
//      not index the build tree (a harmless no-op file on Linux/Windows).
//   8. Resource ceiling: build jobs and test concurrency are independently finite; omitted build jobs use
//      the measured CPU/memory tier and omitted test threads default to min(host CPUs, 12). Every
//      live process forests are sampled from one OS process-table snapshot once per second and their
//      disjoint RSS is summed against one gate ceiling (default: 50% of physical RAM). A ceiling trip reaps
//      every lane and is the distinct, non-PASS
//      `ABORTED — memory ceiling` outcome (exit 123). Repeated sampler failure also aborts rather than
//      silently running unmonitored. The native snapshot itself is awaited asynchronously under a
//      load-tolerant budget (NATIVE_PROCESS_SNAPSHOT_BUDGET_MS), so a snapshot that is merely SLOW under
//      build load is a successful sample — only genuinely unavailable sampling (consecutive failures at
//      that budget) is the `ABORTED — memory safety monitor unavailable` outcome. Raw per-lane output
//      (concurrent or serial) is buffered and replayed
//      exactly once in Surface/check/contract order so parseable status rows never interleave.
//   9. Terminal-outcome accounting: a test that did not PASS fails the gate and is NAMED, whatever its
//      outcome class. nextest reports several non-`FAIL` terminal outcomes — `N timed out`, `N exec
//      failed`, a crash status (SIGABRT/SIGSEGV/LEAK-FAIL/…) — and reports a cancelled or interrupted run
//      as `A/B tests run`, meaning B-A selected tests NEVER EXECUTED. None of those are in nextest's
//      `failed` count, so the verdict is derived from `runCount - passed` (label-independent: an outcome
//      class this gate has never heard of still lands there) plus the unrun count. A run whose only
//      problem is a timeout is a FAIL, never a PASS: a timed-out test has not passed, it has not even
//      finished.
//      TRUST MODEL. The verdict rests on nextest's own counts, not on the names: `runCount - passed`
//      cannot be lowered by anything a test prints, whereas the status lines share a stream with
//      captured test output and are forgeable. Naming is therefore advisory and the count is
//      authoritative. Production enables no tolerated failure class: every selected non-pass is hard.
//      Residual, named rather than claimed away: no text-level rule can fully separate runner
//      output from test output on a shared stream - see GI-19 in docs/contributing/gate-integrity-ledger.md.
//      NAMING, and its honest limit. Failing tests are listed by name with their status, including the
//      compound (`FAIL + LEAK`) and retried (`TRY 3 FAIL`, `TRY 3 FL+LK`) status fields, with the LAST
//      status per test deciding — so a flaky test that failed attempt 1 and passed attempt 2 is not a
//      failure, and three attempts of one test are one failure. But naming is best-effort where the
//      VERDICT is not: a status spelling the parser does not recognise is not named, and surfaces through
//      the unaccounted tripwire as `<run exit N; unaccounted failure(s) …>` instead. That still FAILS the
//      gate — no silent pass — it just costs the operator the test's name. The recognised vocabulary is
//      pinned in `NEXTEST_FAILURE_STATUSES` + `classifyNextestStatusField` from nextest's own status
//      literals; widen it there, and only there, if a future nextest adds a spelling.
//
// BF2 AUTHORITATIVE COVERAGE
//   The oracle-backed `verter_session/bf2-authoritative` inventory runs in the separate required CI job
//   driven by `scripts/bf2-authoritative.mjs`. It is intentionally absent from this archive and from this
//   gate's prerequisite path so the core Rust lane and BF2 lane execute in parallel.
//
// REPORT-ONLY TELEMETRY
//   After mutex acquisition all startup probes share a separate hard aggregate reporting deadline. The
//   canonical build/test deadline begins only after that collection settles, so telemetry spends none of
//   the verdict-bearing timeout. The gate then emits a bounded environment fingerprint, stable phase
//   durations, and the maximum monitored contained-child-tree RSS with the phase/process count from that
//   SAME observation. A partial/aborted run is explicitly `partial`, never `complete`. Final text and schema-v1
//   summaries land together under `gate-work/`; Cargo HTML timings are capability-gated and snapshotted
//   immediately after the dev archive, shipped check, and shipped contract. Missing probes/reports/copies
//   warn and retain the historical argv/verdict. Surface 1 remains archive-backed and gets no `--timings`.
//   Per-test reports count final process identities separately from parseably timed identities; legacy
//   `count` remains the timed-count alias. No telemetry observation is consulted by a verdict branch.
//
// EXECUTION POLICY
//   A bare gate is local fail-fast: nextest stops scheduling after its first failure. A PASS means
//   Surface 1 AND the shipped-cfg guard both passed. A hard Surface-1 receipt cancels a live shipped step
//   or prevents its remaining contract, and the final verdict then records that guard as incomplete and is
//   always FAIL.
//   `--exhaustive` changes fail-fast policy only: Surface 1 and the small shipped contract both receive
//   `--no-fail-fast` and both isolated post-list lanes are awaited after ordinary test failures.
//
// USAGE
//   node scripts/gate.mjs [--timeout 80m] [--stall 12m] [--target-dir <DIR>] [--exhaustive]
//                         [--build-jobs N] [--test-threads N] [--memory-limit 12GiB]
//                                                           # THE GATE — exit 0 = Surface 1 built + passed
//                                                           # AND the shipped-cfg guard passed.
//   node scripts/gate.mjs --prepare [--target-dir <DIR>] [--timeout 80m] [--stall 12m]
//                         [--build-jobs N] [--memory-limit 12GiB]
//                                             # warm-pass: archive + list (+ a one-shot warm of the macOS
//                                             # first-launch assessment). Prints the `PREPARED_NOT_GATE`
//                                             # marker — this is a PRE-WARM (tests were NOT run), NOT a gate
//                                             # pass, and is not counted in a timed gate. --prepare combines
//                                             # ONLY with the flags shown; any other flag or a positional
//                                             # argument is a usage error (exit 127).
//   node scripts/gate.mjs --help              # prints this usage + exits 0. Accepts no other argument
//                                             # (a bare --help only); --help with any other token => 127.
//     durations: s/m/h suffix or bare seconds (e.g. 80m, 12m, 5s, 90).
//
//   This CLI accepts ONLY the flags above. There is intentionally NO test-seam / classifier-hook /
//   custom-command mode — every accepted invocation either runs the real gate, runs the `--prepare`
//   warm-pass, or prints help. An unknown flag is a USAGE error (exit 127), never a silent success.
//
// EXIT CODES (distinct, documented; exit 0 is OPERATION-scoped — see OPERATION-SCOPED EXIT SEMANTICS above)
//   0   PASS / PASS-WITH-TOLERATED  (the GATE: a real bare or `--exhaustive` run); OR a successful
//       --prepare warm-pass (PREPARED_NOT_GATE — NOT a gate pass); OR --help after printing usage
//   1   FAIL          (a build/test command failed / a non-tolerated test failed)
//   123 ABORTED       (active child tree reached the memory ceiling, or its RSS monitor became unavailable)
//   124 TIMEOUT       (whole-gate wallclock deadline tripped)
//   125 STALL         (no progress within the stall window)
//   126 LOCK-REFUSED  (another gate holds the single-flight mutex and is alive / lock uninspectable)
//   127 USAGE/SETUP   (bad arguments, repo root not found, a MISSING BUILD PREREQUISITE, a missing/invalid
//                      ORACLE-CACHE PREREQUISITE, archive/list setup failure)
//
// ENV VARS HONORED
//   VERTER_GATE_LOCK / MOM_GATE_LOCK   lockdir path (default: OS temp dir keyed by repo realpath)
//   VERTER_GATE_TARGET_DIR             runner-owned target dir (default <repo>/target/gate-runner)
//   CARGO_TARGET_DIR / CARGO_BUILD_TARGET_DIR / CARGO_BUILD_BUILD_DIR are SCRUBBED and forced to the
//     runner-owned dir.
//   CARGO_BUILD_JOBS is SCRUBBED and forced to --build-jobs (default CPU/memory tier: at most 12).
//   (No environment variable can divert this CLI to a non-gate success path.)

import { readdirSync, realpathSync, statSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  // exit-code constants (EXIT_STALL is mapped inside mapStepReason, not referenced directly here)
  EXIT_PASS,
  EXIT_FAIL,
  EXIT_LOCK_REFUSED,
  EXIT_USAGE,
  deriveGateLaneLayout,
  buildGateLaneCommandPlan,
  orchestrateGateLanes,
  reduceGateLaneReceipts,
  canonicalGateLaneTranscriptSegments,
  // wasm JS-boundary lane — required on every real gate invocation, never path-filtered, never optional
  WASM_LANE_ID,
  WASM_LANE_TARGET,
  WASM_LANE_RUNNER_ENV_KEY,
  checkWasmLanePrerequisites,
  wasmLaneProbeBudgetMs,
  buildWasmLaneTestArgs,
  evaluateWasmLanePackageRun,
  decideWasmLaneCaseParity,
  // logging + time
  log,
  warn,
  err,
  gateVerdictLines,
  gateClosingLines,
  nowMs,
  parseDuration,
  // --prepare success output (warm-pass marker — never a gate PASS token)
  preparedSuccessLines,
  buildPrepareWarmSpawnEnv,
  classifyPrepareWarmResult,
  // setup
  resolveRepoRoot,
  defaultLockDir,
  buildCargoEnv,
  deriveGateResourceLimits,
  deriveGateLaneResourceSplit,
  parseMemorySize,
  formatMemorySize,
  // mutex + teardown
  Mutex,
  // contained step + analysis
  createGateRunSupervisor,
  mapStepReason,
  analyzeNextestSurface,
  countTestAttributesInDir,
  decideShippedCfgGuardExpectedCountMatch,
  // gate telemetry (report-only; see the "GATE TELEMETRY" section of gate-internals.mjs)
  classifyGateTargetState,
  collectNextestTestTimings,
  createGateTelemetry,
  createGateTelemetryReporter,
  GATE_TELEMETRY_STARTUP_MAX_MS,
  formatGateTelemetryText,
  gatePhaseStatusFromStep,
  recordGateAggregateForestPeak,
  summarizeGateTelemetry,
  summarizeNextestTimings,
  // real conformance-harness preflight
  HARNESS_SMOKE_MARKER,
  CORE_HARNESS_SMOKE_MODES,
  harnessSmokeCommand,
  decideHarnessSmokeResult,
  formatHarnessSmokeFailure,
  // archive builder — feature parity for the one workspace archive surface 1 builds
  buildNextestArchiveArgs,
  vueMacroOracleGateCommands,
  ensureRequiredWindowsDebugSidecars,
  resolveSuiteBinary,
  parseNextestListJson,
  // fs + path (re-exported from gate-internals so this CLI imports one module)
  mkdirSync,
  writeFileSync,
  readFileSync,
  existsSync,
  spawnSync,
  join,
  dirname,
  isAbsolute,
} from "./gate-internals.mjs";
import {
  buildProviderLaneFilterExpr,
  verifyProviderCiPartition,
} from "./provider-ci-internals.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));

const OVERSIZE_SOURCE_LINE_LIMIT = 1500;
const OVERSIZE_SOURCE_EXEMPTIONS = new Set([
  "crates/verter_session/src/typeinfo/typeinfo_tests/oracle_query_specs.rs",
  "crates/verter_session/src/host_manage/prepared_decl.rs",
  "crates/verter_compiler/src/compile/template_data.rs",
  "crates/verter_compiler/src/svelte/runtime/entity_table.rs",
  "crates/verter_compiler/src/svelte/runtime/diff_oracle_divergences.rs",
  "crates/verter_compiler/src/svelte/runtime/expr.rs",
  "crates/verter_compiler/src/svelte/parser/tokenizer.rs",
  "crates/verter_compiler/src/ide/template/mod.rs",
  "crates/verter_compiler/src/template/code_gen/ssr/mod.rs",
  "crates/verter_compiler/src/template/code_gen/vapor/mod.rs",
  "crates/verter_compiler/src/template/code_gen/vdom/element.rs",
  "crates/verter_compiler/src/template/code_gen/vdom/slots.rs",
  "crates/verter_compiler/src/tsc/script.rs",
  "crates/verter_ffi/src/convert.rs",
  "crates/verter_lsp/src/config.rs",
  "crates/verter_lsp/src/features/completion.rs",
  "crates/verter_lsp/src/server/sync_orchestration.rs",
  "crates/verter_lsp/src/workspace_scanner.rs",
  "crates/verter_mcp/src/server.rs",
  "crates/verter_napi/src/lib.rs",
  "crates/verter_parser/src/parser/mod.rs",
  "crates/verter_parser/src/tokenizer/byte.rs",
  "crates/verter_parser/src/utils/oxc/bindings/helpers.rs",
  "crates/verter_parser/src/utils/oxc/vue/script/setup.rs",
  "crates/verter_parser/src/utils/oxc/vue/script/usage.rs",
  "crates/verter_protocol/src/component_meta.rs",
  "crates/verter_scheduler/src/scheduler.rs",
  "crates/verter_scheduler/src/dag.rs",
  "crates/verter_semantic/src/analysis/build.rs",
  "crates/verter_semantic/src/analysis/component_meta.rs",
  "crates/verter_semantic/src/analysis/html_intrinsics_data.rs",
  "crates/verter_semantic/src/analysis/macros.rs",
  "crates/verter_semantic/src/analysis/style.rs",
  "crates/verter_semantic/src/analysis/template.rs",
  "crates/verter_semantic/src/analysis/type_eval_build.rs",
  "crates/verter_session_query/src/type_solver/prepared.rs",
  "crates/verter_session_query/src/analysis/script_snapshot.rs",
  "crates/verter_session/src/component_meta_audit/mod.rs",
  "crates/verter_type_engine/src/component_meta_caches.rs",
  "crates/verter_session/src/component_meta_materialize.rs",
  "crates/verter_session/src/file_artifact_store.rs",
  "crates/verter_session/src/host_manage.rs",
  "crates/verter_session/src/host_manage/analysis_io.rs",
  "crates/verter_session/src/host_manage/component_meta_extract.rs",
  "crates/verter_session/src/host_manage/component_meta_methods.rs",
  "crates/verter_session/src/host_resolve.rs",
  "crates/verter_session/src/host_resolve/virtual_file_pipeline.rs",
  "crates/verter_session/src/resolver_core/mod.rs",
  "crates/verter_session/src/resolver_store.rs",
  "crates/verter_session/src/meta_resolve/materialize/field_types.rs",
  "crates/verter_session/src/meta_resolve/materialize/macro_shapes.rs",
  "crates/verter_session/src/meta_resolve/projectors/mod.rs",
  "crates/verter_session/src/parse.rs",
  "crates/verter_type_engine/src/request_context.rs",
  "crates/verter_type_engine/src/project_semantic_dispatch/build.rs",
  "crates/verter_type_engine/src/project_semantic_dispatch/lower.rs",
  "crates/verter_type_engine/src/project_semantic_dispatch/mod.rs",
  "crates/verter_type_engine/src/project_semantic_dispatch/raise.rs",
  "crates/verter_session/src/project_type_store.rs",
  "crates/verter_semantic_source/src/decl_body_memo.rs",
  "crates/verter_session/src/host_manage/eval_env.rs",
  "crates/verter_session/src/meta_resolve/slot_binding_graph.rs",
  "crates/verter_type_expr/src/facts.rs",
  "crates/verter_session/src/resolver_core/component_meta.rs",
  "crates/verter_session/src/resolver_core/component_meta_registry.rs",
  "crates/verter_session/src/resolver_core/external_type_frontier.rs",
  "crates/verter_session/src/resolver_core/fallthrough.rs",
  "crates/verter_session/src/resolver_core/shallow_file_state.rs",
  "crates/verter_type_engine/src/semantic_query.rs",
  "crates/verter_type_engine/src/semantic_query_memo/mod.rs",
  "crates/verter_type_engine/src/semantic_query_memo/arena.rs",
  "crates/verter_type_engine/src/semantic_query_memo/derivation.rs",
  "crates/verter_type_engine/src/semantic_query_memo/family.rs",
  "crates/verter_type_engine/src/semantic_query_memo/inflight.rs",
  "crates/verter_type_engine/src/semantic_query_memo/interner.rs",
  "crates/verter_type_engine/src/semantic_query_memo/stats.rs",
  "crates/verter_type_engine/src/semantic_query_memo/tests.rs",
  "crates/verter_session/src/types.rs",
  "crates/verter_session/src/typeinfo/typeinfo_tests/flow_return_catalog.rs",
  "crates/verter_tsc/src/checker.rs",
  "crates/verter_type_runtime/src/tsgo/ipc.rs",
  "crates/verter_type_runtime/src/tsserver/ipc.rs",
  "crates/verter_type_engine/src/project_semantic_dispatch/walk.rs",
  "crates/verter_wasm/src/lib.rs",
]);

function countSourceLines(source) {
  if (source.length === 0) return 0;
  let lines = source.endsWith("\n") ? 0 : 1;
  for (let i = 0; i < source.length; i++) {
    if (source.charCodeAt(i) === 10) lines++;
  }
  return lines;
}

function directoryIdentity(abs, entry) {
  if (entry && !entry.isDirectory() && !entry.isSymbolicLink()) return null;
  try {
    if (!statSync(abs).isDirectory()) return null;
    return realpathSync(abs);
  } catch {
    return null;
  }
}

function collectOversizeProductionSources(repoRoot) {
  const violations = [];
  const stack = [];
  const cratesRoot = join(repoRoot, "crates");

  for (const crateEntry of readdirSync(cratesRoot, { withFileTypes: true })) {
    const crateAbs = join(cratesRoot, crateEntry.name);
    if (directoryIdentity(crateAbs, crateEntry) === null) continue;
    const rel = `crates/${crateEntry.name}/src`;
    const abs = join(crateAbs, "src");
    if (!existsSync(abs)) continue;
    const identity = directoryIdentity(abs);
    if (identity !== null) stack.push({ abs, rel, ancestors: new Set([identity]) });
  }

  while (stack.length > 0) {
    const current = stack.pop();
    let entries;
    try {
      entries = readdirSync(current.abs, { withFileTypes: true });
    } catch {
      continue;
    }
    for (const entry of entries) {
      const abs = join(current.abs, entry.name);
      const rel = `${current.rel}/${entry.name}`;
      const identity = directoryIdentity(abs, entry);
      if (identity !== null) {
        if (["tests", "benches", "examples", "target"].includes(entry.name)) continue;
        // Branch-local identities stop symlink cycles without suppressing a distinct alias path.
        if (current.ancestors.has(identity)) continue;
        const ancestors = new Set(current.ancestors);
        ancestors.add(identity);
        stack.push({ abs, rel, ancestors });
        continue;
      }
      if (!entry.name.endsWith(".rs")) continue;
      if (entry.name === "tests.rs" || entry.name.endsWith("_tests.rs")) continue;
      let source;
      try {
        source = readFileSync(abs, "utf8");
      } catch {
        continue;
      }
      const lines = countSourceLines(source);
      if (lines > OVERSIZE_SOURCE_LINE_LIMIT && !OVERSIZE_SOURCE_EXEMPTIONS.has(rel)) {
        violations.push([rel, lines]);
      }
    }
  }

  violations.sort(([left], [right]) => (left < right ? -1 : left > right ? 1 : 0));
  return violations;
}

// Runs the (synchronous, fs-only) oversize-source scan and returns a print-ready result instead of
// printing directly — callers decide WHEN to surface it. Never throws: a scan failure becomes part of
// the returned result so a caller can warn without the advisory ever being able to abort the gate.
function collectOversizeProductionSourcesSafe(repoRoot) {
  try {
    return { violations: collectOversizeProductionSources(repoRoot) };
  } catch (error) {
    return { scanError: error.message };
  }
}

function printOversizeProductionSourcesResult(result) {
  if (result.scanError) {
    warn(`oversize-source advisory could not scan the production tree: ${result.scanError}`);
    return;
  }
  if (result.violations.length === 0) return;

  const rows = result.violations.map(([rel, lines]) => `${rel} (${lines} lines)`).join("\n  ");
  warn(
    `Oversize source advisory: production source files exceed ${OVERSIZE_SOURCE_LINE_LIMIT} lines\n` +
      `without an explicit exemption:\n  ${rows}\n\n` +
      "File size is advisory and does not affect the gate verdict.",
  );
}

// ----------------------------------------------------------------------------------------------------
// GATE TELEMETRY (report-only). Every function here only LOGS; none of it is consulted by any verdict
// path. See the "GATE TELEMETRY" section in gate-internals.mjs for where the underlying data comes from.
// ----------------------------------------------------------------------------------------------------

// Sums the on-disk size of every suite binary a nextest archive listing names, resolved the SAME way the
// gate resolves them to run them (`resolveSuiteBinary`). Best-effort: a binary that cannot be resolved or
// stat'd is counted as `missing`, never thrown.
function computeExtractedBinarySizes(listJson, extractDir) {
  const buildMetaTargetDir =
    listJson["rust-build-meta"] && listJson["rust-build-meta"]["target-directory"];
  const suites = Object.values(listJson["rust-suites"] || {});
  let totalBytes = 0;
  let resolved = 0;
  let missing = 0;
  for (const s of suites) {
    const bin = resolveSuiteBinary(s["binary-path"], buildMetaTargetDir, extractDir);
    if (bin && existsSync(bin)) {
      try {
        totalBytes += statSync(bin).size;
        resolved++;
        continue;
      } catch {
        /* fall through to missing */
      }
    }
    missing++;
  }
  return { totalBytes, resolved, missing };
}

// Reports per-package / per-binary cumulative test duration + the 50 heaviest test families for a nextest
// surface, derived from the SAME captured stdout+stderr the gate already parses for pass/fail (see the
// "GATE TELEMETRY" section in gate-internals.mjs). Grouped into one block so the numbers that answer
// "where did the time go" sit together rather than interleaved with the pass/fail log lines.
function logNextestTimingReport(label, text, allSuites, telemetry = null, telemetryKey = null) {
  const timings = collectNextestTestTimings(text);
  const report = summarizeNextestTimings(timings, allSuites, 50);
  if (telemetry && telemetryKey) telemetry.nextest[telemetryKey] = report;
  log(
    `${label} TIMING: ${report.timedCount}/${report.totalTests} terminal test(s) carried a parseable ` +
      `duration, summing to ${report.totalSec.toFixed(1)}s of reported per-test time (tests run process- ` +
      "isolated and concurrently, so this sum is NOT the surface's wall-clock).",
  );
  log(
    `${label} TIMING: ${report.processCount} final terminal process identity/-ies, ${report.timedCount} timed.`,
  );
  log(`${label} TIMING — cumulative duration by package (${report.perPackage.length} package(s)):`);
  for (const p of report.perPackage) {
    log(
      `  ${p.key}: ${p.count} test(s), ${p.totalSec.toFixed(1)}s; ` +
        `${p.processCount} process(es), ${p.timedCount} timed`,
    );
  }
  log(`${label} TIMING — cumulative duration by binary (${report.perBinary.length} binary/-ies):`);
  for (const b of report.perBinary) {
    log(
      `  ${b.key}: ${b.count} test(s), ${b.totalSec.toFixed(1)}s; ` +
        `${b.processCount} process(es), ${b.timedCount} timed`,
    );
  }
  log(`${label} TIMING — top ${report.topFamilies.length} highest cumulative-time test families:`);
  for (const f of report.topFamilies) {
    log(
      `  ${f.totalSec.toFixed(2)}s (${f.count} test(s)) ${f.key}; ` +
        `${f.processCount} process(es), ${f.timedCount} timed`,
    );
  }
  return report;
}

function recordTelemetryPhaseSafe(ctx, phaseId, observation) {
  if (!ctx?.telemetryReporter) return;
  ctx.telemetryReporter.recordPhase(phaseId, observation);
}

function recordContainedStepTelemetry(ctx, phaseId, result) {
  recordTelemetryPhaseSafe(ctx, phaseId, {
    status: gatePhaseStatusFromStep(result),
    durationMs: result?.durationMs ?? null,
    peakRssBytes: result?.peakRssBytes || 0,
    peakRssProcessCount: result?.peakRssProcessCount || 0,
    detail: result?.cancellationReason || result?.reason || null,
  });
}

function cargoTimingEnabled(ctx, phaseId) {
  return Boolean(ctx.telemetryReporter?.cargoTimingEnabled(phaseId));
}

function beginCargoTimingCapture(ctx, phaseId, sourceTargetDir = ctx.runnerTarget) {
  return ctx.telemetryReporter?.beginCargoTiming(phaseId, sourceTargetDir) || null;
}

function finishCargoTimingCapture(ctx, phaseId, capture) {
  ctx.telemetryReporter?.finishCargoTiming(phaseId, capture);
}

// ----------------------------------------------------------------------------------------------------
// Argument parsing. The production CLI accepts ONLY the real-gate flags + --prepare + --help. There is NO
// `-- <cmd>` custom-command path, NO `--selftest-*` hook, and NO `--internal-selftest-seam` seam: those
// would be modes that can return success without running the gate, which this binary must never expose.
// An unknown argument is a USAGE error (exit 127), never a silent success.
//
// OPERATION-SCOPED EXIT SEMANTICS — the two NON-gate modes (`--help`, `--prepare`) each legitimately exit 0
// on success, while bare and `--exhaustive` gate runs carry the gate-pass contract. To keep
// those two modes from being confusable with a gate pass, BOTH are MUTUALLY EXCLUSIVE and argv-strict:
//   --help / -h : accepts NO other argv token whatsoever. `gate.mjs --help --anything` (a flag OR a
//     positional) is a USAGE error (exit 127) — only a bare `gate.mjs --help` prints usage and exits 0, so
//     a stray flag can never be silently swallowed under the exit-0 help mode.
//   --prepare   : accepts ONLY the companion flags the prepare warm-pass actually uses (--target-dir,
//     --timeout, --stall, --build-jobs, --memory-limit, each with its value); ANY other flag (e.g.
//     --exhaustive / --test-threads — gate-only) or ANY positional token is a USAGE error (exit 127).
//     `gate.mjs --prepare junk` /
//     `--prepare --selftest-x` exit 127, so prepare's exit-0 cannot be reached with junk argv.
// The gate mode (no mode flag) accepts the full real-gate flag set.
// ----------------------------------------------------------------------------------------------------

// Flags --prepare is allowed to combine with (the warm-pass front half — archiveAndList — reads exactly
// these). Each takes a value argument. Gate-only flags (--exhaustive / --test-threads) are NOT here, so
// `--prepare --exhaustive` is a usage error rather than a silently-ignored flag.
const PREPARE_ALLOWED_VALUE_FLAGS = new Set([
  "--target-dir",
  "--timeout",
  "--stall",
  "--build-jobs",
  "--memory-limit",
]);
const GATE_ALLOWED_VALUE_FLAGS = new Set([...PREPARE_ALLOWED_VALUE_FLAGS, "--test-threads"]);
const ARGUMENT_VALUE_ERROR_MARKER = "ARGUMENT VALUE ERROR";

function usageError(msg) {
  return new Error(msg);
}

function parsePositiveInteger(value, flag) {
  const parsed = Number(value);
  if (!/^\d+$/.test(String(value || "")) || !Number.isSafeInteger(parsed) || parsed < 1) {
    throw usageError(`${flag} requires a positive integer`);
  }
  return parsed;
}

function readRequiredOptionValue(argv, valueIndex, flag, operation) {
  const value = argv[valueIndex];
  const operationPrefix = operation === "prepare" ? "--prepare: " : "";
  if (typeof value !== "string" || value.length === 0) {
    throw usageError(
      `${ARGUMENT_VALUE_ERROR_MARKER}: ${operationPrefix}'${flag}' requires a non-empty value`,
    );
  }
  if (value.startsWith("-")) {
    throw usageError(
      `${ARGUMENT_VALUE_ERROR_MARKER}: ${operationPrefix}'${flag}' requires a value; ` +
        `option-looking token '${value}' cannot be consumed as that value`,
    );
  }
  return value;
}

function defaultOptions(mode) {
  const resources = deriveGateResourceLimits();
  return {
    mode,
    timeoutSecs: parseDuration("80m"),
    stallSecs: parseDuration("12m"),
    targetDir: process.env.VERTER_GATE_TARGET_DIR || "",
    exhaustive: false,
    buildJobs: resources.buildJobs,
    testThreads: resources.testThreads,
    memoryLimitBytes: resources.memoryLimitBytes,
  };
}

function parseArgs(argv) {
  // --help / -h is mutually exclusive: a bare `--help` (the SOLE token) prints usage + exits 0; help
  // alongside ANY other token (flag or positional) is a usage error. This is checked FIRST so a stray
  // trailing flag (e.g. `--help --bad-flag`) can never ride the exit-0 help mode.
  if (argv.includes("--help") || argv.includes("-h")) {
    if (argv.length !== 1) {
      throw usageError(
        "--help/-h is mutually exclusive: it accepts no other argument. Run a bare `node scripts/gate.mjs " +
          "--help` for usage; any flag or positional alongside --help is a usage error.",
      );
    }
    return defaultOptions("help");
  }

  // --prepare is mutually exclusive: it combines ONLY with its warm-pass companion flags
  // (--target-dir/--timeout/--stall/--build-jobs/--memory-limit) and accepts NO positional argument and
  // NO gate-only flag. This is the
  // non-gate warm-pass; rejecting stray argv keeps its exit-0 unreachable with junk arguments.
  if (argv.includes("--prepare")) {
    const opts = defaultOptions("prepare");
    let explicitBuildJobs;
    let explicitMemoryLimitBytes;
    let i = 0;
    while (i < argv.length) {
      const a = argv[i];
      if (a === "--prepare") {
        // the mode selector itself; already handled.
      } else if (PREPARE_ALLOWED_VALUE_FLAGS.has(a)) {
        const v = readRequiredOptionValue(argv, i + 1, a, "prepare");
        i++;
        if (a === "--target-dir") opts.targetDir = v;
        else if (a === "--timeout") opts.timeoutSecs = parseDuration(v);
        else if (a === "--stall") opts.stallSecs = parseDuration(v);
        else if (a === "--build-jobs") explicitBuildJobs = parsePositiveInteger(v, a);
        else if (a === "--memory-limit") explicitMemoryLimitBytes = parseMemorySize(v);
      } else {
        throw usageError(
          `--prepare accepts only --target-dir/--timeout/--stall/--build-jobs/--memory-limit ` +
            `(and no positional argument); got ` +
            `'${a}'. --prepare is the warm-pass, NOT the gate — gate-only flags and stray tokens are rejected.`,
        );
      }
      i++;
    }
    Object.assign(
      opts,
      deriveGateResourceLimits({
        buildJobs: explicitBuildJobs,
        memoryLimitBytes: explicitMemoryLimitBytes,
      }),
    );
    return opts;
  }

  // Gate mode — the real-gate flag set. Bare local and explicit exhaustive runs share the gate-pass contract.
  const opts = defaultOptions("gate");
  let explicitBuildJobs;
  let explicitTestThreads;
  let explicitMemoryLimitBytes;
  let i = 0;
  while (i < argv.length) {
    const a = argv[i];
    if (a === "--exhaustive") {
      opts.exhaustive = true;
    } else if (GATE_ALLOWED_VALUE_FLAGS.has(a)) {
      const v = readRequiredOptionValue(argv, i + 1, a, "gate");
      i++;
      if (a === "--target-dir") opts.targetDir = v;
      else if (a === "--timeout") opts.timeoutSecs = parseDuration(v);
      else if (a === "--stall") opts.stallSecs = parseDuration(v);
      else if (a === "--build-jobs") explicitBuildJobs = parsePositiveInteger(v, a);
      else if (a === "--test-threads") explicitTestThreads = parsePositiveInteger(v, a);
      else if (a === "--memory-limit") explicitMemoryLimitBytes = parseMemorySize(v);
    } else {
      throw usageError(
        `unknown argument: '${a}'. This gate accepts only --timeout/--stall/--target-dir/` +
          `--exhaustive/--build-jobs/--test-threads/--memory-limit/--prepare/--help; ` +
          `it has no test-seam or custom-command mode.`,
      );
    }
    i++;
  }
  Object.assign(
    opts,
    deriveGateResourceLimits({
      buildJobs: explicitBuildJobs,
      testThreads: explicitTestThreads,
      memoryLimitBytes: explicitMemoryLimitBytes,
    }),
  );
  return opts;
}

async function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (e) {
    err(e.message);
    process.exit(EXIT_USAGE);
  }

  if (opts.mode === "help") {
    // Print ONLY the leading file-header doc-comment block (the `//` lines before the first import /
    // non-comment line) — not the in-body section-banner comments. The block starts after the shebang.
    const lines = readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n");
    const header = [];
    for (let i = 0; i < lines.length; i++) {
      const l = lines[i];
      if (i === 0 && l.startsWith("#!")) continue; // skip the shebang
      if (l.startsWith("//")) {
        header.push(l.replace(/^\/\/ ?/, ""));
        continue;
      }
      if (l.trim() === "") {
        // A blank line inside the header block is kept; a blank line AFTER the block has already broken it.
        if (header.length > 0 && lines[i + 1] && !lines[i + 1].startsWith("//")) break;
        if (header.length > 0) header.push("");
        continue;
      }
      break; // first non-comment, non-blank line ends the header block.
    }
    process.stderr.write(header.join("\n") + "\n");
    process.exit(EXIT_PASS);
  }

  const repoRealpath = resolveRepoRoot(SCRIPT_DIR);
  if (!repoRealpath) {
    err(`could not determine repo root (git rev-parse failed from ${SCRIPT_DIR})`);
    process.exit(EXIT_USAGE);
  }

  // Off the critical path: this is a synchronous fs-only scan (no build, no test) with zero dependency
  // on anything the mutex/preflights/archive build produce, so it has no reason to run serially BEFORE
  // them and add its own wall-clock ahead of a multi-hundred-second archive build. Deferred one event-loop
  // turn (setImmediate) so it runs interleaved with — not ahead of — the real work; joined and printed
  // in this function's `finally` below, by which point it has always long since finished. That `finally`
  // is not reached by paths that exit before the try (mkdirSync setup, mutex error, LOCK-REFUSED), and
  // the SIGINT/SIGTERM handlers exit without cancelling main(), so whether the advisory prints on a
  // signalled run is genuinely indeterminate. No invariant is claimed here beyond: at most once.
  const oversizeScanPromise = new Promise((resolve) => {
    setImmediate(() => {
      const startedAtMs = nowMs();
      resolve({
        result: collectOversizeProductionSourcesSafe(repoRealpath),
        durationMs: nowMs() - startedAtMs,
      });
    });
  });

  const runnerTarget = opts.targetDir
    ? isAbsolute(opts.targetDir)
      ? opts.targetDir
      : join(repoRealpath, opts.targetDir)
    : join(repoRealpath, "target", "gate-runner");
  const targetInitialState = classifyGateTargetState(runnerTarget);

  // Gate work dir (archive, list JSON, extract) lives under the runner target dir.
  const gateDir = join(runnerTarget, "gate-work");
  const laneLayout = deriveGateLaneLayout(runnerTarget, gateDir);

  const lockdir =
    process.env.VERTER_GATE_LOCK || process.env.MOM_GATE_LOCK || defaultLockDir(repoRealpath);

  const token = `${process.pid}.${nowMs()}.${Math.floor(Math.random() * 1e9)}`;
  const cargoEnv = buildCargoEnv(process.env, runnerTarget, undefined, opts.buildJobs);
  // Surface 1 and the shipped-cfg lane run CONCURRENTLY once past archive/list ONLY when the ceiling
  // splits on both resource axes (`deriveGateLaneResourceSplit(...).concurrent === true`; see runGate
  // below); otherwise they run serially, shipped after Surface settles. Sizing both lanes to the SAME
  // opts.buildJobs/opts.testThreads ceiling would request 2x that ceiling from the host for the whole
  // overlap window, so `deriveGateLaneResourceSplit` partitions the ONE ceiling across the two lanes so
  // their COMBINED demand never exceeds it. The front archive/list phase is sequential (no lane overlap
  // yet) and keeps the full `opts.buildJobs` ceiling via `cargoEnv`.
  const laneResourceSplit =
    opts.mode === "gate"
      ? deriveGateLaneResourceSplit({ buildJobs: opts.buildJobs, testThreads: opts.testThreads })
      : null;
  const surfaceCargoEnv =
    opts.mode === "gate"
      ? buildCargoEnv(
          process.env,
          laneLayout.surface1.targetDir,
          undefined,
          laneResourceSplit.surface.buildJobs,
        )
      : null;
  const shippedCargoEnv =
    opts.mode === "gate"
      ? buildCargoEnv(
          process.env,
          laneLayout.shippedCfg.targetDir,
          undefined,
          laneResourceSplit.shippedCfg.buildJobs,
        )
      : null;
  // The wasm JS-boundary lane runs SERIALLY — no other cargo is live while it builds — so it takes the
  // WHOLE `opts.buildJobs` ceiling rather than a share of it. Its per-target runner override is written
  // into the child env from the absolute path the preflight proved on PATH, so `.cargo/config.toml` never
  // acquires a repo-wide runner every unrelated wasm invocation would inherit. `buildCargoEnv` runs FIRST
  // (it strips and rebuilds whole namespaces) and the override is installed after, so the strip cannot
  // remove it.
  const wasmCargoEnv =
    opts.mode === "gate"
      ? buildCargoEnv(process.env, laneLayout.wasmJsBoundary.targetDir, undefined, opts.buildJobs)
      : null;
  let telemetry = null;
  let telemetryReporter = null;
  let telemetryFinalized = false;
  let closed = false;
  // What the gate decided, once it has: repeated as the last lines of the output.
  const result = { outcome: null };

  // Called after everything else has been printed.
  const printClosing = (finalExitCode) => {
    if (closed) return;
    closed = true;
    const print = finalExitCode === EXIT_PASS ? log : err;
    for (const line of gateClosingLines({ exitCode: finalExitCode, outcome: result.outcome })) {
      print(line);
    }
  };

  const finalizeTelemetry = (finalExitCode) => {
    if (!telemetry || telemetryFinalized) return;
    telemetryFinalized = true;
    let summary;
    try {
      if (supervisor) recordGateAggregateForestPeak(telemetry, supervisor.snapshotTelemetry());
      summary = summarizeGateTelemetry(telemetry, {
        terminalReached: true,
        exitCode: finalExitCode,
      });
      const textSummary = formatGateTelemetryText(summary);
      for (const line of textSummary.split("\n")) log(line);

      // The gate already owns gateDir. Keep one concise text summary and its additive schema-v1 JSON
      // beside each other; write failures are warnings only and cannot replace the existing gate verdict.
      try {
        mkdirSync(gateDir, { recursive: true });
        writeFileSync(join(gateDir, "gate-telemetry-v1.log"), textSummary + "\n", "utf8");
        writeFileSync(
          join(gateDir, "gate-telemetry-v1.json"),
          JSON.stringify(summary, null, 2) + "\n",
          "utf8",
        );
        log(
          "GATE TELEMETRY ARTIFACTS: gate-work/gate-telemetry-v1.log + " +
            "gate-work/gate-telemetry-v1.json",
        );
      } catch {
        warn(
          "GATE TELEMETRY WARNING: schema-v1 text/JSON artifacts could not be written; gate verdict unchanged",
        );
      }
    } catch {
      warn("GATE TELEMETRY WARNING: terminal summary unavailable; gate verdict unchanged");
    }
  };

  // Ensure the runner target dir exists + drop the Spotlight marker (macOS) — harmless no-op file elsewhere.
  mkdirSync(runnerTarget, { recursive: true });
  try {
    writeFileSync(join(runnerTarget, ".metadata_never_index"), "");
  } catch {
    /* ignore */
  }

  const mutex = new Mutex(lockdir, token, {
    pid: process.pid,
    repoRealpath,
    targetDir: runnerTarget,
  });

  // Teardown — idempotent. ORDER IS LOAD-BEARING for the signal path:
  //   1. Fence new admissions and close/reap EVERY exact process-forest registration through the one
  //      gate-owned supervisor. The close waits for each child and its descendants to be confirmed dead.
  //   2. Release the mutex (token-checked) only after supervisor close settles, so a second gate can never
  //      start while any old registered test process still runs.
  // Did THIS gate acquire the lock? Declared before teardown so the closure reads the live value. The
  // sweep + reap below are gated on it: a gate that REFUSED the lock (another gate holds it) shares the
  // SAME default runner target dir as the holder, so an UNCONDITIONAL provenanceSweep(runnerTarget) would
  // TERM/KILL the HOLDER's cargo/nextest/rustc tree — a non-acquiring gate killing the very build it
  // refused to contend with. ONLY a gate that acquired the lock (and thus ran cargo in its own runner
  // target) may reap/sweep that target; a LOCK-REFUSED / errored-before-acquire gate must touch NO other
  // process. (release() below is always safe: the mutex is token-checked and releases nothing it does not
  // own, so a non-acquiring gate's release is a no-op on the holder's lock.)
  let acquired = false;
  // Created once after the canonical deadline is established, then threaded through every sequential
  // front step and both post-list lanes (concurrent or serial). Signal/finally teardown closes this same
  // authority.
  let supervisor = null;

  // Memoized so EVERY caller awaits the SAME completion. The signal handlers AND the main-flow `finally`
  // both invoke teardown; without memoization the second caller's short-circuit would let it race ahead to
  // `process.exit` while the FIRST caller's async reap/sweep/release was still in flight, cutting off the
  // lock release (an external SIGTERM then leaves the lockdir held). The shared promise makes both paths
  // block on the full teardown before any exit, so the mutex is ALWAYS released before exit.
  let teardownPromise = null;
  const teardown = () => {
    if (teardownPromise) return teardownPromise;
    teardownPromise = (async () => {
      const telemetryStartedAtMs = nowMs();
      let telemetryStatus = "ok";
      // Only an ACQUIRING gate owns this runner target; a non-acquiring gate skips reap+sweep so it can
      // never touch the holder's (or any other) process tree.
      if (acquired && supervisor) {
        try {
          const reap = await supervisor.closeAndReapAll("GATE_TEARDOWN");
          if (reap && reap.reaped && !reap.confirmedDead) {
            telemetryStatus = "failed";
            warn(
              "teardown could not CONFIRM the active step's process tree was reaped within the kill " +
                "budget — releasing the lock anyway to avoid a permanent hang, but the tree's death is " +
                "UNVERIFIED (a descendant may still be live). This is recorded, not claimed clean.",
            );
          }
        } catch {
          telemetryStatus = "failed";
          /* best-effort reap */
        }
      }
      mutex.release();
      if (telemetryReporter) {
        recordTelemetryPhaseSafe({ telemetry, telemetryReporter }, "teardown", {
          status: telemetryStatus,
          startedAtMs: telemetryStartedAtMs,
        });
      }
    })();
    return teardownPromise;
  };
  const installSignalTraps = () => {
    process.on("SIGINT", async () => {
      await teardown();
      finalizeTelemetry(130);
      printClosing(130);
      process.exit(130);
    });
    process.on("SIGTERM", async () => {
      await teardown();
      finalizeTelemetry(143);
      printClosing(143);
      process.exit(143);
    });
  };
  installSignalTraps();

  // Acquire the single-flight mutex FIRST. (`acquired` is declared above so teardown's closure reads it.)
  try {
    acquired = await mutex.acquire();
  } catch (e) {
    err(`mutex error: ${e.message}`);
    await teardown();
    process.exit(EXIT_USAGE);
  }
  if (!acquired) {
    err(`LOCK-REFUSED: ${mutex.refuseDetail} (lockdir=${lockdir})`);
    await teardown();
    process.exit(EXIT_LOCK_REFUSED);
  }
  // Whole-gate telemetry begins only after the mutex is successfully acquired. Everything below remains
  // report-only: all startup probes share their own hard aggregate deadline, may be unavailable, and no
  // probe result enters a verdict branch or spends the canonical build/test timeout budget.
  const telemetryStartupDeadlineMs = nowMs() + GATE_TELEMETRY_STARTUP_MAX_MS;
  telemetry = createGateTelemetry({ mode: opts.mode });
  telemetry.lanes =
    opts.mode === "gate"
      ? {
          overlapBoundary: "post-list",
          executionPolicy: opts.exhaustive ? "exhaustive" : "local-fail-fast",
          aggregateAuthority: {
            deadline: "whole-gate-absolute",
            stall: "aggregate-live-vector",
            rssCeiling: "one-supervisor-same-snapshot-sum",
          },
          surface1: { ...laneLayout.surface1, ...laneResourceSplit.surface },
          shippedCfg: {
            ...laneLayout.shippedCfg,
            ...laneResourceSplit.shippedCfg,
            coldTarget: true,
            serial: ["check", "contract"],
          },
          replayOrder: ["surface-1", "shipped-check", "shipped-contract"],
          resourceSplit: laneResourceSplit,
        }
      : null;
  telemetryReporter = createGateTelemetryReporter({
    telemetry,
    deadlineMs: telemetryStartupDeadlineMs,
    targetState: targetInitialState,
    resources: {
      buildJobs: opts.buildJobs,
      testThreads: opts.mode === "prepare" ? null : opts.testThreads,
      memoryLimitBytes: opts.memoryLimitBytes,
      profiles: opts.mode === "prepare" ? ["dev"] : ["dev", "no-debug-assertions"],
    },
    env: cargoEnv,
    runnerTarget,
    gateDir,
  });
  telemetryReporter.collectStartup();
  // Establish the canonical deadline only after report-only startup collection settles. Reordering this
  // above collectStartup would let slow/unavailable telemetry shorten the build/test budget and change the
  // gate verdict despite telemetry's report-only contract.
  const deadlineMs = nowMs() + opts.timeoutSecs * 1000;
  log(`mutex acquired (token=${token} lockdir=${lockdir})`);
  log(`runner target dir: ${runnerTarget}`);
  log(
    `resource ceiling: cargo build jobs=${opts.buildJobs}, ` +
      `test threads=${opts.mode === "prepare" ? "n/a (prepare runs no tests)" : opts.testThreads}, ` +
      `active child-tree RSS=${formatMemorySize(opts.memoryLimitBytes)}`,
  );
  if (opts.mode === "gate") {
    const laneScheduling = laneResourceSplit.concurrent
      ? "the two post-list lanes run concurrently"
      : "the ceiling is too small to run both lanes at once without oversubscribing it — the two " +
        "post-list lanes run SERIALLY instead (shipped-cfg starts only after Surface 1 settles)";
    log(
      `lane resource partition (combined demand bounded to the ceiling above — ${laneScheduling}): ` +
        `surface-1 build-jobs=${laneResourceSplit.surface.buildJobs} ` +
        `test-threads=${laneResourceSplit.surface.testThreads}; ` +
        `shipped-cfg build-jobs=${laneResourceSplit.shippedCfg.buildJobs} ` +
        `test-threads=${laneResourceSplit.shippedCfg.testThreads}`,
    );
    log(`execution policy: ${opts.exhaustive ? "exhaustive" : "local fail-fast"}`);
  }

  const stallMs = opts.stallSecs * 1000;
  supervisor = createGateRunSupervisor({
    deadlineMs,
    stallMs,
    memoryLimitBytes: opts.memoryLimitBytes,
    killGraceMs: mutex.KILL_GRACE_MS,
    ownershipRoots: [runnerTarget],
  });

  let exitCode = EXIT_PASS;
  try {
    if (opts.mode === "prepare") {
      exitCode = await runPrepare({
        cargoEnv,
        repoRealpath,
        runnerTarget,
        gateDir,
        deadlineMs,
        stallMs,
        buildJobs: opts.buildJobs,
        memoryLimitBytes: opts.memoryLimitBytes,
        supervisor,
        telemetry,
        telemetryReporter,
        laneLayout,
        surfaceCargoEnv,
        shippedCargoEnv,
      });
    } else {
      exitCode = await runGate(opts, {
        cargoEnv,
        repoRealpath,
        runnerTarget,
        gateDir,
        deadlineMs,
        stallMs,
        buildJobs: opts.buildJobs,
        memoryLimitBytes: opts.memoryLimitBytes,
        supervisor,
        telemetry,
        telemetryReporter,
        laneLayout,
        surfaceCargoEnv,
        shippedCargoEnv,
        wasmCargoEnv,
        laneResourceSplit,
        result,
      });
    }
  } catch (e) {
    err(`gate error: ${e && e.stack ? e.stack : e}`);
    exitCode = EXIT_USAGE;
  } finally {
    // Printed here (not inside runGate/runPrepare) so both modes share one call site. Reached only by
    // paths that get this far: see the note at the scan's construction for what is NOT covered.
    const advisory = await oversizeScanPromise;
    printOversizeProductionSourcesResult(advisory.result);
    recordTelemetryPhaseSafe({ telemetry, telemetryReporter }, "advisory", {
      status: advisory.result.scanError ? "failed" : "ok",
      durationMs: advisory.durationMs,
    });
    await teardown();
    finalizeTelemetry(exitCode);
    printClosing(exitCode);
  }
  // Let Node drain the buffered lane transcript before terminating. Surface 1
  // can produce many megabytes of nextest output; process.exit() discards any
  // asynchronous stderr writes still queued by replayGateLaneTranscript(),
  // which previously hid the actual failing test and the final verdict in CI.
  process.exitCode = exitCode;
}

// ----------------------------------------------------------------------------------------------------
// The ONE build variant. There is only one whole-workspace test universe now (SINGLE-TEST-UNIVERSE): the
// dev profile, built by `cargo nextest archive --workspace` and enumerated by `cargo nextest list`.
// Surface 1 runs from it. The shipped-cfg lane (see runShippedCfgLane) does NOT archive the workspace —
// it is a `cargo check` compile-only step plus a tiny package-scoped `cargo nextest run`, neither of which
// goes through this archive/variant machinery at all.
// ----------------------------------------------------------------------------------------------------
const VARIANT_DEBUG = {
  key: "debug",
  cargoProfile: null, // cargo's default (dev)
  archiveName: "nextest.tar.zst",
  extractName: "extract",
  label: "workspace test universe (dev profile)",
};

// SHIPPED-CFG CONTRACT EXCLUSION. `verter_shipped_cfg_contract`'s tests are DELIBERATELY meaningless
// under surface 1's dev-profile `--workspace` archive: its two profile-sanity canaries assert
// `debug_assertions` and overflow-checks are OFF, which is true only under the alternate
// `no-debug-assertions` profile the shipped-cfg guard runs it under (`runShippedCfgLane`). Excluded from
// surface 1's selection here so the SAME package still runs — deliberately, under the right profile — a
// few steps later, rather than failing surface 1 for behaving exactly as designed.
// Third-party provider suites own explicit, serial libtest CI lanes. The
// canonical nextest surface is provider-free so process-per-test isolation
// cannot repeatedly initialize and contend on tsserver/tsgo engines.
const SURFACE_1_FILTER = buildProviderLaneFilterExpr("core");

// ----------------------------------------------------------------------------------------------------
// Archive + list — the shared front half of the gate and --prepare (surface 1's ONE archive; the
// shipped-cfg guard does not archive at all — see runShippedCfgLane). Returns the parsed list JSON + the
// extract dir, or an `{ error }` on setup/build failure. `variant` selects the Cargo profile and the
// archive/extract paths; there is currently one variant (VARIANT_DEBUG, the default).
// ----------------------------------------------------------------------------------------------------
async function archiveAndList(ctx, variant = VARIANT_DEBUG) {
  const {
    cargoEnv,
    repoRealpath,
    runnerTarget,
    gateDir,
    deadlineMs,
    stallMs,
    buildJobs,
    memoryLimitBytes,
  } = ctx;
  const archiveFile = join(gateDir, variant.archiveName);
  const extractDir = join(gateDir, variant.extractName);
  mkdirSync(gateDir, { recursive: true });
  // nextest's --extract-to canonicalizes the destination BEFORE extracting, so it must already exist.
  mkdirSync(extractDir, { recursive: true });

  // --- BUILD the core workspace test universe ONCE. BF2 authoritative coverage is deliberately
  // separate, so it does not extend this archive's critical path. ---
  log(`archiving ${variant.label} (cargo nextest archive --workspace) …`);
  const cargoTimingCapture = beginCargoTimingCapture(ctx, "dev-archive");
  const archiveRes = await ctx.supervisor.runStep("front", {
    cmd: process.execPath,
    args: [
      join(repoRealpath, "scripts", "compile-fixture-artifacts.mjs"),
      ...buildNextestArchiveArgs({
        buildJobs,
        cargoProfile: variant.cargoProfile,
        archiveFile,
        runnerTarget,
        timingsEnabled: cargoTimingEnabled(ctx, "dev-archive"),
      }).slice(1),
    ],
    cwd: repoRealpath,
    env: cargoEnv,
    phase: "build",
    deadlineMs,
    stallMs,
    targetDir: runnerTarget,
    memoryLimitBytes,
  });
  finishCargoTimingCapture(ctx, "dev-archive", cargoTimingCapture);
  recordContainedStepTelemetry(ctx, "dev-archive", archiveRes);
  if (archiveRes.reason) {
    return { error: mapStepReason(archiveRes), where: "archive", res: archiveRes };
  }
  if (archiveRes.code !== 0) {
    // Two distinct conditions hide behind a non-zero archive step:
    //   - the OS could not LAUNCH cargo (ENOENT/EACCES) => spawnError set => a SETUP/USAGE condition (127);
    //   - cargo RAN and the workspace failed to COMPILE => a real build failure, which per the exit
    //     contract is a GATE FAILURE (exit 1), NOT a setup error. A compile failure must be exit 1 so a
    //     red build is reported as a gate failure, not misclassified as a usage problem.
    if (archiveRes.spawnError || archiveRes.code === EXIT_USAGE) {
      err(`could not launch the archive builder (command not found / not executable)`);
      return { error: EXIT_USAGE, where: "archive", res: archiveRes };
    }
    // As with the list step: a SIGNAL-kill (signalName set, not a watchdog reason) is reported by its signal
    // name rather than the misleading synthesized "exit 128 — workspace did not compile". The verdict stays
    // a gate FAILURE (exit 1, fail-closed) either way — a build that was signal-killed is not a green build.
    err(
      archiveRes.signalName
        ? `cargo nextest archive build [${variant.key}] child terminated by signal ` +
            `${archiveRes.signalName} (not a compile exit code) — workspace build did not complete`
        : `cargo nextest archive build [${variant.key}] failed (exit ${archiveRes.code}) — ` +
            `workspace did not compile under ${variant.cargoProfile || "the dev profile"}`,
    );
    return { error: EXIT_FAIL, where: "archive", res: archiveRes };
  }
  log(
    `archive [${variant.key}] built in ${Math.round(archiveRes.durationMs / 1000)}s -> ${archiveFile}`,
  );
  // TELEMETRY (report-only): the archive step's successful peak RSS is measured internally by the
  // watchdog and retained in the phase/whole summary; the archive's on-disk size costs one stat().
  let archiveSizeBytes = 0;
  try {
    archiveSizeBytes = statSync(archiveFile).size;
  } catch {
    /* best-effort */
  }
  log(
    `archive [${variant.key}] TELEMETRY: size ${formatMemorySize(archiveSizeBytes)}, peak RSS ` +
      `${formatMemorySize(archiveRes.peakRssBytes)} across ${archiveRes.peakRssProcessCount} process(es)`,
  );

  // --- LIST the suites from the archive (NO rebuild); JSON to a dedicated stdout capture ---
  log(
    `listing suites from the [${variant.key}] archive (cargo nextest list --message-format json) …`,
  );
  const listRes = await ctx.supervisor.runStep("front", {
    cmd: "cargo",
    args: [
      "nextest",
      "list",
      "--archive-file",
      archiveFile,
      "--extract-to",
      extractDir,
      "--extract-overwrite",
      "--workspace-remap",
      repoRealpath,
      "--message-format",
      "json",
    ],
    cwd: repoRealpath,
    env: cargoEnv,
    phase: "build", // extraction can be silent-ish; allow artifact-growth as progress
    deadlineMs,
    stallMs,
    targetDir: runnerTarget,
    memoryLimitBytes,
    captureStdoutSeparately: true, // keep JSON out of the mirrored stderr stream
  });
  recordContainedStepTelemetry(ctx, "dev-list", listRes);
  if (listRes.reason) {
    return { error: mapStepReason(listRes), where: "list", res: listRes };
  }
  if (listRes.code !== 0) {
    // The list step reads an ALREADY-BUILT archive; a non-zero exit here is a setup/list failure (a corrupt
    // or unreadable archive, a nextest usage error, or — via spawnError — cargo not launchable). Either way
    // the gate cannot enumerate the suites, so it is a SETUP condition (127), not a build/test failure.
    //
    // Distinguish a SIGNAL-kill from a real nextest exit code. When the child was killed by an EXTERNAL
    // signal (signalName set) and this is NOT a watchdog TIMEOUT/STALL (reason already empty here — those
    // returned above), the synthesized "exit 128" is misleading: it implies nextest chose exit 128, but the
    // child was signal-killed (e.g. a flaky test binary SIGABRTing during `--list`). Report the SIGNAL name.
    err(
      listRes.spawnError
        ? `could not launch 'cargo' for the archive list (command not found / not executable)`
        : listRes.signalName
          ? `cargo nextest list child terminated by signal ${listRes.signalName} (not a nextest exit ` +
            "code) — cannot enumerate suites from the archive"
          : `cargo nextest list failed (exit ${listRes.code}) — cannot enumerate suites from the archive`,
    );
    return { error: EXIT_USAGE, where: "list", res: listRes };
  }
  let listJson;
  try {
    listJson = parseNextestListJson(listRes.stdout);
  } catch (e) {
    err(`could not parse nextest list JSON: ${e.message}`);
    return { error: EXIT_USAGE, where: "list-parse", res: listRes };
  }
  const providerPartition = verifyProviderCiPartition(listJson);
  if (!providerPartition.ok) {
    for (const detail of providerPartition.errors) {
      err(`provider partition: ${detail}`);
    }
    return { error: EXIT_USAGE, where: "provider-partition", res: listRes };
  }
  log(
    `provider partition verified: core=${providerPartition.counts.core}, ` +
      `tsserver=${providerPartition.counts.tsserver}, tsgo=${providerPartition.counts.tsgo}; ` +
      "provider suites are excluded from Surface 1 and run in dedicated libtest lanes",
  );
  // TELEMETRY (report-only): the list/extract step's successful peak RSS retained in the phase/whole
  // summary + the total size of every suite binary this archive extracted.
  const extractedSizes = computeExtractedBinarySizes(listJson, extractDir);
  log(
    `list [${variant.key}] TELEMETRY: peak RSS ${formatMemorySize(listRes.peakRssBytes)} across ` +
      `${listRes.peakRssProcessCount} process(es); extracted binaries ` +
      `${formatMemorySize(extractedSizes.totalBytes)} total across ${extractedSizes.resolved} binary/-ies` +
      `${extractedSizes.missing > 0 ? ` (${extractedSizes.missing} unresolved)` : ""}`,
  );
  return { listJson, extractDir, archiveFile };
}

// ----------------------------------------------------------------------------------------------------
// --prepare: warm-pass. Run the archive build + list (the legitimate assessment pre-warm) and pre-touch
// the built binaries once (a one-shot first-launch that warms the macOS Gatekeeper assessment cache via
// the legitimate first-launch path). This is a PRE-WARM, not a gate PASS and not a cost removal: it does
// NOT disable Gatekeeper; it only moves the legitimate first-launch assessment earlier, out of a timed
// gate. STRICT warm counting: only `status === 0` counts as warmed; a non-zero/unexpected status during
// the warm `--list` is REPORTED (warn), never counted as success, and a warm-list FAILURE in ANY suite
// makes the prepare a fail-setup (exit 127) rather than silently swallowing it. On success it prints the
// `PREPARED_NOT_GATE` marker (and NO `PASS` token) so it is NEVER confused with a gate VERDICT PASS — a CI
// `grep PASS` of prepare's output cannot mistake the warm-pass for a verdict.
// ----------------------------------------------------------------------------------------------------
async function runPrepare(ctx) {
  const out = await archiveAndList(ctx);
  if (out.error) return out.error;
  const { listJson, extractDir } = out;
  const rustBuildMeta = listJson["rust-build-meta"];
  const buildMetaTargetDir = rustBuildMeta && rustBuildMeta["target-directory"];
  const suites = Object.values(listJson["rust-suites"] || {});
  // One-shot warm: launch each suite binary with --list (no test execution) so the OS first-launch
  // assessment for that binary is performed now via the legitimate path. STRICT: a successful warm is
  // EXACTLY `status === 0`; libtest's `--list` exits 0 on success, so 0 is the only success code here. A
  // non-zero status, a signal, or a missing/unresolvable binary is a warm FAILURE — reported, never
  // counted as warmed, and it makes the whole prepare a fail-setup.
  let warmed = 0;
  let warmFailures = 0;
  let missing = 0;
  const telemetryStartedAtMs = nowMs();
  for (const s of suites) {
    const bin = resolveSuiteBinary(s["binary-path"], buildMetaTargetDir, extractDir);
    if (!bin || !existsSync(bin)) {
      missing++;
      warn(
        `prepare: suite binary not found for ${s["binary-id"] || "?"} (path=${s["binary-path"]}) — ` +
          "cannot warm its first-launch assessment",
      );
      continue;
    }
    const warmEnvResult = buildPrepareWarmSpawnEnv({
      suite: s,
      rustBuildMeta,
      baseEnv: ctx.cargoEnv,
    });
    if (!warmEnvResult.ok) {
      warmFailures++;
      warn(`${warmEnvResult.detail} — NOT counted as warmed`);
      continue;
    }
    const warmEnv = warmEnvResult.env;
    const r = spawnSync(bin, ["--list"], {
      encoding: "utf8",
      windowsHide: true,
      timeout: 30000,
      env: warmEnv,
    });
    const warmResult = classifyPrepareWarmResult(r);
    if (warmResult.ok) {
      warmed++;
    } else {
      warmFailures++;
      warn(
        `prepare: warm '--list' of ${s["binary-id"] || bin} did NOT exit 0 (${warmResult.detail}) — NOT counted as ` +
          "warmed (a warm-list failure is reported, never swallowed as success)",
      );
    }
  }
  recordTelemetryPhaseSafe(ctx, "prepare-warm", {
    status: warmFailures > 0 || missing > 0 ? "failed" : "ok",
    startedAtMs: telemetryStartedAtMs,
  });
  if (warmFailures > 0 || missing > 0) {
    // STRICT warm counting: a warm-list failure / missing binary is NEVER swallowed as success — it is a
    // fail-setup (exit 127). This is NOT a gate verdict; it means
    // prepare could not complete its warm-pass.
    err(
      `prepare: ${warmFailures} warm-list failure(s) + ${missing} missing binary/-ies — a warm FAILURE is ` +
        "not swallowed; reporting fail-setup (exit 127). This is NOT a gate verdict, it is an incomplete warm.",
    );
    return EXIT_USAGE;
  }
  // PREPARED_NOT_GATE — the success output. It is unmistakably NOT a gate pass: the marker is
  // PREPARED_NOT_GATE and NO line contains the token `PASS` (so a CI `grep PASS` of prepare's output cannot
  // mistake it for a gate verdict). The lines are produced + guarded centrally in gate-internals.mjs.
  for (const line of preparedSuccessLines(suites.length, warmed, warmFailures, missing)) {
    log(line);
  }
  return EXIT_PASS;
}

// The single owning LOCAL invocation of the anti-binary-growth layout check
// (scripts/check-integration-test-layout.mjs). CI's rust-test-build job invokes the
// same script once before building its archive, so the invariant has exactly one
// implementation and one invocation per owning context.
async function runIntegrationTestLayoutCheck(ctx) {
  const { cargoEnv, repoRealpath, runnerTarget, deadlineMs, stallMs, memoryLimitBytes } = ctx;
  log("Anti-binary-growth integration-test layout (cargo metadata) …");
  const result = await ctx.supervisor.runStep("front", {
    cmd: process.execPath,
    args: ["scripts/check-integration-test-layout.mjs"],
    cwd: repoRealpath,
    env: cargoEnv,
    phase: "test",
    deadlineMs,
    stallMs,
    targetDir: runnerTarget,
    memoryLimitBytes,
  });
  recordContainedStepTelemetry(ctx, "integration-test-layout", result);
  if (result.reason) {
    err(
      `integration-test layout check ${result.reason} after ${Math.round(result.durationMs / 1000)}s`,
    );
    return mapStepReason(result);
  }
  if (result.code !== 0) {
    err(`integration-test layout check failed (exit ${result.code})`);
    return EXIT_FAIL;
  }
  log(`integration-test layout check passed in ${Math.round(result.durationMs / 1000)}s`);
  return EXIT_PASS;
}

async function runVueMacroOracleChecks(ctx) {
  const { cargoEnv, repoRealpath, runnerTarget, deadlineMs, stallMs, memoryLimitBytes } = ctx;
  for (const [index, invocation] of vueMacroOracleGateCommands(process.execPath).entries()) {
    const phaseId = index === 0 ? "vue-macro-oracle-check" : "vue-macro-oracle-tests";
    log(`Vue macro oracle: ${invocation.name} …`);
    const result = await ctx.supervisor.runStep("front", {
      cmd: invocation.cmd,
      args: invocation.args,
      cwd: repoRealpath,
      env: cargoEnv,
      phase: "test",
      deadlineMs,
      stallMs,
      targetDir: runnerTarget,
      memoryLimitBytes,
    });
    recordContainedStepTelemetry(ctx, phaseId, result);
    if (result.reason) {
      err(`${invocation.name} ${result.reason} after ${Math.round(result.durationMs / 1000)}s`);
      return mapStepReason(result);
    }
    if (result.code !== 0) {
      err(`${invocation.name} failed (exit ${result.code})`);
      return EXIT_FAIL;
    }
    log(`${invocation.name} passed in ${Math.round(result.durationMs / 1000)}s`);
  }
  return EXIT_PASS;
}

// ----------------------------------------------------------------------------------------------------
// SHIPPED-CFG GUARD — the SINGLE-TEST-UNIVERSE directive's replacement for the former Surface 3 (a
// 15,454-test second whole-workspace archive+run). Per the directive, this is deliberately NOT another
// archive: it is (a) a compile-only check under the `no-debug-assertions` profile, then (b) a small
// package-scoped nextest run of the dedicated `verter_shipped_cfg_contract` crate — the ONLY tests in
// this repo that execute with `debug_assertions` off.
//
// WHAT ONLY THIS GUARD CAN SEE. `debug_assert!` does not evaluate its argument when `debug_assertions` is
// off. A side effect written inside that argument — `debug_assert!(session.commit_completed())`, where the
// call performs a state transition — runs in every debug test (surface 1) and in NO shipped build. `cargo
// check --workspace --release` compiles the shipped cfg but runs nothing, so it cannot see it either. Only
// executing tests with `debug_assertions` off makes the no-op observable. The compile-check half also
// makes a cross-crate item gated on `debug_assertions` a COMPILE error here rather than a shipped-build
// surprise, because a dependent's code is compiled against the same profile as the dependency.
//
// WHAT IT DOES NOT COVER, stated plainly: it is not an optimised build of the workspace (dev codegen:
// workspace crates at opt-level 0, dependencies at opt-level 2 exactly as `dev`, no LTO — optimisation-
// and LTO-dependent behaviour is out of scope). `verter_shipped_cfg_contract` is deliberately small
// ("dozens of tests at most") — it covers the production code paths ITS OWN tests exercise, not the whole
// workspace. It is retained only until semantic dependence on `debug_assertions`/overflow-checks is
// structurally eliminated repo-wide (see the top-of-file SHIPPED-CFG GUARD comment for this block's audit
// result); once that holds, `no-debug-assertions` becomes the canonical profile and this guard is removed.
// ----------------------------------------------------------------------------------------------------
function stepOutput(result) {
  return `${result?.stdout || ""}\n${result?.stderr || ""}`;
}

function persistLaneOutput(lane, receipt) {
  try {
    const output =
      receipt.laneId === "shipped-cfg"
        ? `${receipt.check?.output || ""}\n${receipt.contract?.output || ""}`
        : receipt.output;
    writeFileSync(lane.outputFile, output, "utf8");
  } catch (error) {
    receipt.exitCode = EXIT_USAGE;
    receipt.messages.push({
      phaseId: receipt.laneId === "shipped-cfg" ? "shipped-check" : receipt.laneId,
      level: "error",
      text: `gate setup failed writing ${receipt.laneId} buffered output: ${error?.message || error}`,
    });
  }
  return receipt;
}

async function runSurface1Lane(opts, ctx, { allSuites, commandPlan, freshnessToleranceAllowed }) {
  const { repoRealpath, deadlineMs, stallMs, memoryLimitBytes, laneLayout, surfaceCargoEnv } = ctx;
  const lane = laneLayout.surface1;
  const runRes = await ctx.supervisor.runStep("surface-1", {
    cmd: "cargo",
    args: commandPlan.surface1.args,
    cwd: repoRealpath,
    env: surfaceCargoEnv,
    phase: "test",
    deadlineMs,
    stallMs,
    targetDir: lane.targetDir,
    memoryLimitBytes,
    mirrorOutput: false,
  });
  recordContainedStepTelemetry(ctx, "surface-1", runRes);
  const output = stepOutput(runRes);
  const messages = [];
  if (runRes.reason) {
    messages.push({
      phaseId: "surface-1",
      level: "error",
      text: `nextest run ${runRes.reason} after ${Math.round(runRes.durationMs / 1000)}s`,
    });
    return persistLaneOutput(lane, {
      laneId: "surface-1",
      hardFailure: false,
      exitCode: runRes.reason === "CANCELLED" ? EXIT_USAGE : mapStepReason(runRes),
      failures: [],
      toleratedOccurred: false,
      coverage: { parseable: false, complete: false },
      output,
      result: runRes,
      analysis: null,
      allSuites,
      messages,
    });
  }
  if (runRes.spawnError) {
    messages.push({
      phaseId: "surface-1",
      level: "error",
      text: "could not launch 'cargo' for Surface 1 (command not found / not executable)",
    });
    return persistLaneOutput(lane, {
      laneId: "surface-1",
      hardFailure: false,
      exitCode: EXIT_USAGE,
      failures: [],
      toleratedOccurred: false,
      coverage: { parseable: false, complete: false },
      output,
      result: runRes,
      analysis: null,
      allSuites,
      messages,
    });
  }

  const analysis = analyzeNextestSurface(output, runRes.code, freshnessToleranceAllowed);
  const complete =
    analysis.summary.runCountFound && analysis.summary.count === 1 && analysis.summary.unrun === 0;
  messages.push({
    phaseId: "surface-1",
    level: "log",
    text:
      `SURFACE 1 done in ${Math.round(runRes.durationMs / 1000)}s: ` +
      `${analysis.summary.runCount}${analysis.summary.unrun > 0 ? `/${analysis.summary.initialCount}` : ""} run, ` +
      `${analysis.summary.passed} passed, ${analysis.summary.nonPassed} did not pass ` +
      `(${analysis.summary.failed} failed, ${analysis.summary.timedOut} timed out, ` +
      `${analysis.summary.execFailed} exec failed` +
      `${analysis.summary.unrun > 0 ? `, ${analysis.summary.unrun} NEVER RAN` : ""}) ` +
      `(${analysis.namedCount} named, ${analysis.toleratedCount} tolerated), ` +
      `${analysis.summary.skipped} skipped; run exit ${runRes.code}`,
  });
  messages.push({
    phaseId: "surface-1",
    level: "log",
    text:
      `SURFACE 1 TELEMETRY: peak RSS ${formatMemorySize(runRes.peakRssBytes)} across ` +
      `${runRes.peakRssProcessCount} process(es)`,
  });
  return persistLaneOutput(lane, {
    laneId: "surface-1",
    hardFailure: analysis.failures.length > 0,
    exitCode: null,
    failures: analysis.failures.map((failure) => ({ ...failure })),
    toleratedOccurred: analysis.toleratedCount > 0,
    coverage: { parseable: analysis.summary.runCountFound, complete },
    output,
    result: runRes,
    analysis,
    allSuites,
    messages,
  });
}

async function runShippedCfgLane(opts, ctx, { allSuites, commandPlan }) {
  const { repoRealpath, deadlineMs, stallMs, memoryLimitBytes, laneLayout, shippedCargoEnv } = ctx;
  const lane = laneLayout.shippedCfg;
  const receipt = {
    laneId: "shipped-cfg",
    hardFailure: false,
    exitCode: null,
    failures: [],
    check: { status: "not-run", output: "", result: null },
    contract: {
      status: "not-run",
      parseable: false,
      complete: false,
      output: "",
      result: null,
      analysis: null,
    },
    parity: { complete: false, matches: false, expectedTestCount: null },
    allSuites,
    messages: [],
  };

  const checkTimingCapture = beginCargoTimingCapture(ctx, "shipped-check", lane.targetDir);
  const checkRes = await ctx.supervisor.runStep("shipped-cfg", {
    cmd: "cargo",
    args: commandPlan.shippedCfg.checkArgs,
    cwd: repoRealpath,
    env: shippedCargoEnv,
    phase: "build",
    deadlineMs,
    stallMs,
    targetDir: lane.targetDir,
    memoryLimitBytes,
    mirrorOutput: false,
  });
  finishCargoTimingCapture(ctx, "shipped-check", checkTimingCapture);
  recordContainedStepTelemetry(ctx, "shipped-check", checkRes);
  receipt.check = {
    status: checkRes.reason === "CANCELLED" ? "cancelled" : checkRes.code === 0 ? "ok" : "failed",
    output: stepOutput(checkRes),
    result: checkRes,
  };
  if (checkRes.reason) {
    receipt.messages.push({
      phaseId: "shipped-check",
      level: checkRes.reason === "CANCELLED" ? "warn" : "error",
      text:
        `SHIPPED-CFG GUARD: cargo check ${checkRes.reason} after ` +
        `${Math.round(checkRes.durationMs / 1000)}s` +
        (checkRes.cancellationReason ? ` (${checkRes.cancellationReason})` : ""),
    });
    if (checkRes.reason !== "CANCELLED" || checkRes.cancellationReason !== "SURFACE_1_FAIL_FAST") {
      receipt.exitCode = checkRes.reason === "CANCELLED" ? EXIT_USAGE : mapStepReason(checkRes);
    }
    return persistLaneOutput(lane, receipt);
  }
  if (checkRes.spawnError) {
    receipt.exitCode = EXIT_USAGE;
    receipt.messages.push({
      phaseId: "shipped-check",
      level: "error",
      text: "could not launch 'cargo' for the shipped-cfg compile check (command not found / not executable)",
    });
    return persistLaneOutput(lane, receipt);
  }
  if (checkRes.code !== 0) {
    const name = checkRes.signalName
      ? `cargo check child terminated by signal ${checkRes.signalName}; shipped configuration did not finish compiling`
      : `cargo check --profile no-debug-assertions failed (exit ${checkRes.code}); an item may be hidden behind cfg(debug_assertions) or otherwise fail under shipped configuration`;
    receipt.failures.push({ surface: "check", name });
    receipt.hardFailure = true;
    receipt.messages.push({ phaseId: "shipped-check", level: "error", text: name });
    return persistLaneOutput(lane, receipt);
  }
  receipt.messages.push({
    phaseId: "shipped-check",
    level: "log",
    text: `SHIPPED-CFG GUARD: compile check clean in ${Math.round(checkRes.durationMs / 1000)}s`,
  });

  const contractTimingCapture = beginCargoTimingCapture(ctx, "shipped-contract", lane.targetDir);
  const runRes = await ctx.supervisor.runStep("shipped-cfg", {
    cmd: "cargo",
    args: commandPlan.shippedCfg.contractArgs,
    cwd: repoRealpath,
    env: shippedCargoEnv,
    phase: "build",
    deadlineMs,
    stallMs,
    targetDir: lane.targetDir,
    memoryLimitBytes,
    mirrorOutput: false,
  });
  finishCargoTimingCapture(ctx, "shipped-contract", contractTimingCapture);
  recordContainedStepTelemetry(ctx, "shipped-contract", runRes);
  receipt.contract = {
    status: runRes.reason === "CANCELLED" ? "cancelled" : "failed",
    parseable: false,
    complete: false,
    output: stepOutput(runRes),
    result: runRes,
    analysis: null,
  };
  if (runRes.reason) {
    receipt.messages.push({
      phaseId: "shipped-contract",
      level: runRes.reason === "CANCELLED" ? "warn" : "error",
      text:
        `SHIPPED-CFG GUARD: verter_shipped_cfg_contract nextest run ${runRes.reason} after ` +
        `${Math.round(runRes.durationMs / 1000)}s` +
        (runRes.cancellationReason ? ` (${runRes.cancellationReason})` : ""),
    });
    if (runRes.reason !== "CANCELLED" || runRes.cancellationReason !== "SURFACE_1_FAIL_FAST") {
      receipt.exitCode = runRes.reason === "CANCELLED" ? EXIT_USAGE : mapStepReason(runRes);
    }
    return persistLaneOutput(lane, receipt);
  }
  if (runRes.spawnError) {
    receipt.exitCode = EXIT_USAGE;
    receipt.messages.push({
      phaseId: "shipped-contract",
      level: "error",
      text: "could not launch 'cargo' for the shipped-cfg contract (command not found / not executable)",
    });
    return persistLaneOutput(lane, receipt);
  }

  const guard = analyzeNextestSurface(receipt.contract.output, runRes.code, false);
  const complete =
    guard.summary.runCountFound && guard.summary.count === 1 && guard.summary.unrun === 0;
  receipt.contract = {
    ...receipt.contract,
    status: "ok",
    parseable: guard.summary.runCountFound,
    complete,
    analysis: guard,
  };
  receipt.failures.push(...guard.failures.map((failure) => ({ ...failure })));
  receipt.hardFailure = receipt.failures.length > 0;
  const expectedTestCount = countTestAttributesInDir(
    join(repoRealpath, "crates", "verter_shipped_cfg_contract", "src"),
  );
  const parityFailure = decideShippedCfgGuardExpectedCountMatch(
    guard.summary.initialCount,
    expectedTestCount,
  );
  receipt.parity = {
    complete: !parityFailure,
    matches: !parityFailure,
    expectedTestCount,
    selectedTestCount: guard.summary.initialCount,
  };
  if (parityFailure) {
    receipt.exitCode = parityFailure.exit;
    receipt.messages.push({
      phaseId: "shipped-contract",
      level: "error",
      text: parityFailure.message,
    });
    return persistLaneOutput(lane, receipt);
  }
  receipt.messages.push({
    phaseId: "shipped-contract",
    level: "log",
    text:
      `SHIPPED-CFG GUARD done in ${Math.round(runRes.durationMs / 1000)}s: ` +
      `${guard.summary.runCount}${guard.summary.unrun > 0 ? `/${guard.summary.initialCount}` : ""} run, ` +
      `${guard.summary.passed} passed, ${guard.summary.nonPassed} did not pass ` +
      `(${guard.summary.failed} failed, ${guard.summary.timedOut} timed out, ` +
      `${guard.summary.execFailed} exec failed` +
      `${guard.summary.unrun > 0 ? `, ${guard.summary.unrun} NEVER RAN` : ""}) ` +
      `(${guard.namedCount} named), ${guard.summary.skipped} skipped; run exit ${runRes.code}`,
  });
  receipt.messages.push({
    phaseId: "shipped-contract",
    level: "log",
    text:
      `SHIPPED-CFG GUARD TELEMETRY: peak RSS ${formatMemorySize(runRes.peakRssBytes)} across ` +
      `${runRes.peakRssProcessCount} process(es) (compile check: peak RSS ` +
      `${formatMemorySize(checkRes.peakRssBytes)} across ${checkRes.peakRssProcessCount} process(es))`,
  });
  return persistLaneOutput(lane, receipt);
}

// ----------------------------------------------------------------------------------------------------
// WASM JS-BOUNDARY LANE.
//
// The workspace's `#[wasm_bindgen_test]` cases exist because a deserializer can visit only the fields a
// schema declares and thereby never reach the closed-shape refusal at all: the refusal must be proven
// where a browser caller meets it, against a real JS object graph. They are `#[cfg(target_arch = "wasm32")]`,
// so the host archive cannot contain them and Surface 1 can never execute them. This lane does.
//
// It is REQUIRED on every real gate invocation, bare and exhaustive, and is NOT path-filtered: a gate that
// only runs it when `crates/verter_wasm/**` changed would miss every regression introduced from the
// session/protocol side of the same boundary. `--prepare` runs no test and never reaches here.
// ----------------------------------------------------------------------------------------------------
function runWasmLanePrerequisitePreflight(ctx) {
  const { repoRealpath, cargoEnv, deadlineMs } = ctx;
  const startedAtMs = nowMs();
  const prereq = checkWasmLanePrerequisites({
    repoRoot: repoRealpath,
    // The SAME constructed env the lane's cargo child receives, so the runner the preflight resolves and
    // pins is the runner the lane executes — never a PATH the preflight saw and the lane did not.
    env: cargoEnv,
    timeoutMs: wasmLaneProbeBudgetMs(deadlineMs, nowMs()),
  });
  recordTelemetryPhaseSafe(ctx, "wasm-prerequisite", {
    status: prereq.ok ? "ok" : "failed",
    startedAtMs,
  });
  if (!prereq.ok) {
    for (const line of prereq.lines) err(line);
    return { ok: false, prereq };
  }
  log(
    `wasm JS-boundary preflight: ${prereq.packages.length} package(s) ` +
      `(${prereq.packages.map((pkg) => `${pkg.name}=${prereq.perPackage[pkg.name]}`).join(", ")}), ` +
      `${prereq.discoveredCases} discovered case(s); runner ${prereq.runnerPath} pinned at ` +
      `${prereq.expectedVersion} by this tree's wasm-bindgen dependency`,
  );
  return { ok: true, prereq };
}

async function runWasmJsBoundaryLane(opts, ctx, { prereq }) {
  const { repoRealpath, deadlineMs, stallMs, memoryLimitBytes, laneLayout, wasmCargoEnv } = ctx;
  const lane = laneLayout.wasmJsBoundary;
  const laneEnv = { ...wasmCargoEnv, [WASM_LANE_RUNNER_ENV_KEY]: prereq.runnerPath };
  const receipt = {
    laneId: WASM_LANE_ID,
    status: "not-run",
    hardFailure: false,
    exitCode: null,
    failures: [],
    coverage: { parseable: false, complete: false },
    parity: {
      complete: false,
      matches: false,
      discoveredCases: prereq.discoveredCases,
      selectedCases: 0,
    },
    output: "",
    messages: [],
  };

  let selectedTotal = 0;
  let executedTotal = 0;
  let passedTotal = 0;
  let failedTotal = 0;
  let ignoredTotal = 0;
  let parseable = true;
  let complete = true;
  const startedAtMs = nowMs();

  for (const pkg of prereq.packages) {
    const args = buildWasmLaneTestArgs({ packageName: pkg.name, exhaustive: opts.exhaustive });
    const runRes = await ctx.supervisor.runStep(WASM_LANE_ID, {
      cmd: "cargo",
      args,
      cwd: repoRealpath,
      env: laneEnv,
      phase: "test",
      deadlineMs,
      stallMs,
      targetDir: lane.targetDir,
      memoryLimitBytes,
      mirrorOutput: false,
    });
    receipt.output += `$ cargo ${args.join(" ")}\n${stepOutput(runRes)}\n`;

    if (runRes.reason) {
      receipt.status = runRes.reason === "CANCELLED" ? "cancelled" : "aborted";
      receipt.exitCode = runRes.reason === "CANCELLED" ? EXIT_USAGE : mapStepReason(runRes);
      receipt.messages.push({
        phaseId: WASM_LANE_ID,
        level: "error",
        text: `wasm JS-boundary lane ${runRes.reason} after ${Math.round(runRes.durationMs / 1000)}s`,
      });
      recordContainedStepTelemetry(ctx, WASM_LANE_ID, runRes);
      return persistLaneOutput(lane, receipt);
    }
    if (runRes.spawnError) {
      receipt.status = "aborted";
      receipt.exitCode = EXIT_USAGE;
      receipt.messages.push({
        phaseId: WASM_LANE_ID,
        level: "error",
        text: "could not launch 'cargo' for the wasm JS-boundary lane (command not found / not executable)",
      });
      recordContainedStepTelemetry(ctx, WASM_LANE_ID, runRes);
      return persistLaneOutput(lane, receipt);
    }

    // Every per-package judgement — transcript completeness, the unaccounted-failure rows, and this
    // package's own selected/executed/declared reconciliation — is made by gate-internals'
    // `evaluateWasmLanePackageRun`, so weakening any of them has to revert that function and the lane
    // self-test can drive all of it without a wasm toolchain.
    const expected = prereq.perPackage[pkg.name] || 0;
    const pkgRun = evaluateWasmLanePackageRun({
      packageName: pkg.name,
      expected,
      text: stepOutput(runRes),
      exitCode: runRes.code,
    });
    const summary = pkgRun.summary;
    parseable = parseable && pkgRun.parseable;
    complete = complete && pkgRun.complete;
    selectedTotal += summary.selected;
    executedTotal += summary.passed + summary.failed;
    passedTotal += summary.passed;
    failedTotal += summary.failed;
    ignoredTotal += summary.ignored;
    for (const failure of pkgRun.failures) receipt.failures.push(failure);

    receipt.messages.push({
      phaseId: WASM_LANE_ID,
      level: "log",
      text:
        `WASM JS-BOUNDARY [${pkg.name}] done in ${Math.round(runRes.durationMs / 1000)}s: ` +
        `${summary.selected} selected (source scan declares ${expected}), ${summary.passed} passed, ` +
        `${summary.failed} failed, ${summary.ignored} ignored across ${summary.resultBlocks} harness ` +
        `result block(s); run exit ${runRes.code}`,
    });
    recordContainedStepTelemetry(ctx, WASM_LANE_ID, runRes);
  }

  // ONE comparison, made in ONE place (gate-internals' `decideWasmLaneCaseParity`) so a regression that
  // weakens it to "did anything run at all" has to revert that function rather than an inline copy here.
  // EXECUTED is passed+failed, never the announced count: `running N tests` is printed before the ignore
  // filter runs, so a `#[ignore]`d boundary case would otherwise reconcile perfectly while proving nothing.
  const parity = decideWasmLaneCaseParity(selectedTotal, prereq.discoveredCases, executedTotal);
  receipt.coverage = { parseable, complete };
  receipt.parity = {
    complete: true,
    matches: parity === null,
    discoveredCases: prereq.discoveredCases,
    selectedCases: selectedTotal,
    executedCases: executedTotal,
  };
  if (parity) {
    receipt.status = "failed";
    receipt.messages.push({ phaseId: WASM_LANE_ID, level: "error", text: parity.message });
    if (receipt.failures.length === 0) {
      receipt.exitCode = parity.exit;
      return persistLaneOutput(lane, receipt);
    }
    // The run already named a cause — failing cases, or a non-zero exit with none, which is what a wasm32
    // compile break looks like. That cause explains the count shortfall, and an infrastructure exit code
    // would discard it: the reducer drops `failures` whenever an exit code is present, so the run would be
    // reported as an inventory bug with its actual diagnostic thrown away. Carry the names instead; the
    // unmatched parity still keeps lane coverage incomplete, so this cannot read as a pass.
    receipt.hardFailure = true;
    return persistLaneOutput(lane, receipt);
  }

  receipt.hardFailure = receipt.failures.length > 0 || !complete;
  receipt.status = receipt.hardFailure ? "failed" : "ok";
  if (!complete && receipt.failures.length === 0) {
    receipt.failures.push({
      surface: "wasm:lane",
      name: "<wasm JS-boundary harness produced no terminal `test result:` line for an announced run — the lane did not finish>",
    });
  }
  receipt.messages.push({
    phaseId: WASM_LANE_ID,
    level: "log",
    text:
      `WASM JS-BOUNDARY done in ${Math.round(nowMs() - startedAtMs) / 1000}s: ` +
      `${executedTotal}/${prereq.discoveredCases} discovered case(s) EXECUTED ` +
      `(${selectedTotal} selected), ${passedTotal} passed, ${failedTotal} failed, ${ignoredTotal} ` +
      `ignored on ${WASM_LANE_TARGET}`,
  });
  return persistLaneOutput(lane, receipt);
}

function replayGateLaneTranscript(receipts, ctx, allSuites) {
  const segments = canonicalGateLaneTranscriptSegments(receipts);
  for (const segment of segments) {
    log(segment.header);
    if (segment.output) {
      process.stderr.write(segment.output.endsWith("\n") ? segment.output : `${segment.output}\n`);
    }
    const owner =
      segment.phaseId === "surface-1"
        ? receipts.surface
        : segment.phaseId === WASM_LANE_ID
          ? receipts.wasm
          : receipts.shipped;
    for (const message of owner?.messages || []) {
      if (message.phaseId !== segment.phaseId) continue;
      if (message.level === "error") err(message.text);
      else if (message.level === "warn") warn(message.text);
      else log(message.text);
    }
    if (
      segment.phaseId === "shipped-contract" &&
      receipts.shipped?.contract?.status === "not-run"
    ) {
      warn(
        "SHIPPED-CFG GUARD: contract NOT ADMITTED because the compile check did not complete successfully",
      );
    }
    if (segment.phaseId === "surface-1" && receipts.surface?.analysis) {
      logNextestTimingReport(
        "SURFACE 1",
        receipts.surface.output,
        allSuites,
        ctx.telemetry,
        "surface1",
      );
    }
    if (segment.phaseId === "shipped-contract" && receipts.shipped?.contract?.analysis) {
      logNextestTimingReport(
        "SHIPPED-CFG CONTRACT",
        receipts.shipped.contract.output,
        allSuites,
        ctx.telemetry,
        "shippedContract",
      );
    }
  }
}

// Run the harness-owned preflights sequentially so each duration/RSS line is
// independently attributable. Returning false always maps to setup exit 127:
// no Cargo universe has been built, and no gate verdict has been produced.
async function runHarnessSmokeChecks(ctx) {
  const { cargoEnv, repoRealpath, runnerTarget, deadlineMs, stallMs, memoryLimitBytes } = ctx;
  for (const mode of CORE_HARNESS_SMOKE_MODES) {
    const command = harnessSmokeCommand(repoRealpath, mode);
    log(`HARNESS-SMOKE [${mode}]: running the canonical conformance harness …`);
    const result = await ctx.supervisor.runStep("front", {
      ...command,
      env: cargoEnv,
      phase: "test",
      deadlineMs,
      stallMs,
      targetDir: runnerTarget,
      captureStdoutSeparately: true,
      memoryLimitBytes,
    });
    recordContainedStepTelemetry(ctx, `harness-smoke-${mode}`, result);
    log(
      `HARNESS-SMOKE [${mode}] TELEMETRY: duration ${((result.durationMs || 0) / 1000).toFixed(
        3,
      )}s, peak RSS ${formatMemorySize(result.peakRssBytes || 0)} across ${
        result.peakRssProcessCount || 0
      } process(es)`,
    );
    const decision = decideHarnessSmokeResult(mode, result);
    if (!decision.ok) {
      err(formatHarnessSmokeFailure(mode, decision));
      return false;
    }
    log(`HARNESS-SMOKE [${mode}]: SATISFIED`);
  }
  return true;
}

// ----------------------------------------------------------------------------------------------------
// runGate: the full canonical gate.
//   0. Anti-binary-growth integration-test layout check (the single owning local
//      invocation of scripts/check-integration-test-layout.mjs; CI's rust-test-build
//      job runs the same script once before its archive build).
//   1. Verify the non-cargo BUILD PREREQUISITES the suite loads from disk.
//   2. Verify the pinned Vue macro oracle and its extractor.
//   3. archive (build ONCE, dev profile) + list (parse rust-suites).
//   4. POST-LIST LANES — Surface 1 nextest from the archive. It overlaps the serial shipped check and
//      contract when the build-jobs/test-threads ceiling can be split across both without oversubscribing
//      it; otherwise the two lanes run serially instead (see deriveGateLaneResourceSplit's `concurrent`
//      flag). Surface includes deliberate shared-process coverage
//      (verter_session/tests/cases/shared_process_contract.rs) as ordinary tests in this ONE run — see
//      SINGLE-TEST-UNIVERSE at the top of this file. The shipped lane is a compile-only check under
//      `no-debug-assertions` plus, only after check success, a small package-scoped nextest run of
//      `verter_shipped_cfg_contract`. NOT a second workspace archive.
//   5. Reduce fixed receipt slots; tolerated-only complete Surface 1 coverage => PASS-WITH-TOLERATED.
// ----------------------------------------------------------------------------------------------------
// Rust tests start TypeScript through node_modules/.bin/tsc(.cmd), which finds `node` on the PATH they
// inherit, not this process's execPath. A host whose PATH lacks node fails those tests as though the
// commit were wrong (2026-10-02: three svelte_assets tests panicked because tsc.cmd could not spawn node,
// on the candidate and on its baseline alike). That is a MISSING BUILD PREREQUISITE (exit 127), never a
// Surface 1 verdict.
function checkNodeOnTestPath(ctx) {
  const probe = spawnSync("node", ["--version"], {
    env: ctx.cargoEnv,
    encoding: "utf8",
    timeout: 60_000,
    windowsHide: true,
  });
  const version = String(probe.stdout ?? "").trim();
  if (probe.status === 0 && /^v\d+/u.test(version)) {
    log(`node prerequisite: ${version} starts from the test PATH`);
    return true;
  }
  const why = probe.error
    ? (probe.error.code ?? probe.error.message)
    : `exit ${probe.status ?? probe.signal}`;
  err(
    `MISSING BUILD PREREQUISITE: \`node\` cannot be started from the PATH the tests inherit (${why}); ` +
      "tests that run TypeScript through node_modules/.bin would fail for this host, not for the commit. " +
      "Put node on PATH and rerun.",
  );
  return false;
}

async function runGate(opts, ctx) {
  const { cargoEnv, repoRealpath, runnerTarget, deadlineMs, stallMs, memoryLimitBytes } = ctx;

  // ---------- ANTI-BINARY-GROWTH LAYOUT CHECK (the gate's FIRST step) ----------
  // The layout tool only drives `cargo metadata`, so it runs before any harness
  // smoke or archive work pays for a build: a hidden or duplicate
  // integration-test binary must fail the gate before compilation balloons it.
  const layoutResult = await runIntegrationTestLayoutCheck(ctx);
  if (layoutResult !== EXIT_PASS) return layoutResult;

  // ---------- NODE ON THE TEST PATH ----------
  if (!checkNodeOnTestPath(ctx)) return EXIT_USAGE;

  // ---------- REAL CONFORMANCE-HARNESS SMOKES ----------
  // These smokes exercise the two broader runtime boundaries before Cargo pays to build the Rust universe:
  // the real Vapor DOM/runtime
  // preload and the real workspace-domain TypeScript virtual host. Both run through the same contained-step
  // deadline/stall/RSS machinery as every other external gate phase and require an exact structured receipt.
  const harnessSmokesOk = await runHarnessSmokeChecks(ctx);
  if (!harnessSmokesOk) return EXIT_USAGE;

  // Proto regeneration freshness is not a Rust test. `pnpm proto:check` owns
  // that contract in the lint/format CI lane, so Surface 1 has no tolerated
  // freshness failure class.
  const freshnessToleranceAllowed = false;

  const vueMacroOracleResult = await runVueMacroOracleChecks(ctx);
  if (vueMacroOracleResult !== EXIT_PASS) return vueMacroOracleResult;

  // This CLI has NO self-test seam and NO ambient-env divert: runGate ALWAYS issues the real archive/list,
  // the archive-backed Surface 1, and the isolated serialized shipped check/contract lane. Reusable seams
  // live in gate-internals.mjs and are driven ONLY by selftests in-process — never reachable from this CLI.
  const out = await archiveAndList(ctx);
  if (out.error) {
    err(`gate setup failed at the ${out.where} step`);
    return out.error;
  }
  const { listJson, extractDir, archiveFile } = out;
  const buildMetaTargetDir =
    listJson["rust-build-meta"] && listJson["rust-build-meta"]["target-directory"];
  const allSuites = Object.values(listJson["rust-suites"] || {});
  for (const path of [
    ctx.laneLayout.surface1.targetDir,
    ctx.laneLayout.surface1.workDir,
    ctx.laneLayout.surface1.extractDir,
    dirname(ctx.laneLayout.surface1.outputFile),
    ctx.laneLayout.shippedCfg.targetDir,
    ctx.laneLayout.shippedCfg.workDir,
    dirname(ctx.laneLayout.shippedCfg.outputFile),
    ctx.laneLayout.wasmJsBoundary.targetDir,
    ctx.laneLayout.wasmJsBoundary.workDir,
    dirname(ctx.laneLayout.wasmJsBoundary.outputFile),
  ]) {
    mkdirSync(path, { recursive: true });
  }
  const sidecars = ensureRequiredWindowsDebugSidecars({
    allSuites,
    runnerTarget: ctx.runnerTarget,
    extractDir,
    destinationExtractDir: ctx.laneLayout.surface1.extractDir,
  });
  if (sidecars.error) {
    err(`Windows archive debug-sidecar setup failed: ${sidecars.error}`);
    return EXIT_USAGE;
  }
  if (sidecars.copied > 0) {
    log(
      `restored ${sidecars.copied} runtime-required Windows PDB sidecar(s) beside Surface 1 extracted tests`,
    );
  }
  log(
    `archive lists ${allSuites.length} suites; build-meta target-directory=${buildMetaTargetDir || "?"}`,
  );

  const commandPlan = buildGateLaneCommandPlan({
    archiveFile,
    surfaceExtractDir: ctx.laneLayout.surface1.extractDir,
    repoRealpath,
    filterExpr: SURFACE_1_FILTER,
    exhaustive: opts.exhaustive,
    testThreads: ctx.laneResourceSplit.surface.testThreads,
    shippedTestThreads: ctx.laneResourceSplit.shippedCfg.testThreads,
    shippedCheckTimingsEnabled: cargoTimingEnabled(ctx, "shipped-check"),
    shippedContractTimingsEnabled: cargoTimingEnabled(ctx, "shipped-contract"),
  });

  // ---------- POST-LIST LANES ----------
  // When ctx.laneResourceSplit.concurrent is true, both promises are admitted together before either
  // receipt is observed. When the ceiling is too small to split (either axis below 2),
  // orchestrateGateLanes runs them serially instead — see its `concurrent` option. Shipped remains
  // internally serial in either case (check -> contract), while Surface consumes the immutable front
  // archive through its own extract root.
  // The wasm lane runs FIRST among the lanes, and ALONE. Serialized, it holds the whole build/memory
  // ceiling with no other cargo live, and its receipt exists before Surface 1's local fail-fast can end the
  // run — so no verdict can be reached without one. On a wasm infrastructure abort, or on a hard failure
  // under the bare (fail-fast) policy, the host lanes are not started at all: the single fixed-order
  // reducer below then sees a missing Surface receipt and reports the same FAIL it reports for any other
  // incomplete coverage, so this shortcut cannot become a second verdict authority.
  //
  // Its prerequisites are established HERE rather than among the pre-archive preflights, because those are
  // deliberately node-only: they run before Cargo exists in the gate's world at all. This check needs a
  // working `cargo` and Rust toolchain, so it belongs with the Cargo work, immediately before the one lane
  // that consumes it. A missing prerequisite is still a LOUD setup failure naming the exact tool and the
  // command that produces it — the gate installs nothing (its verdict must not depend on a mutation it
  // performed) and never degrades to a skip.
  const wasmPreflight = runWasmLanePrerequisitePreflight(ctx);
  if (!wasmPreflight.ok) return EXIT_USAGE;
  const wasmReceipt = await runWasmJsBoundaryLane(opts, ctx, { prereq: wasmPreflight.prereq });
  const wasmBlocks = wasmReceipt.exitCode !== null || (!opts.exhaustive && wasmReceipt.hardFailure);
  if (wasmBlocks) {
    err(
      "wasm JS-boundary lane did not pass; the host lanes were not started " +
        `(${wasmReceipt.exitCode !== null ? "lane infrastructure abort" : "local fail-fast"})`,
    );
  }

  const runSurfaceLane = () =>
    runSurface1Lane(opts, ctx, {
      allSuites,
      commandPlan,
      freshnessToleranceAllowed,
    });
  let receipts;
  if (wasmBlocks) {
    receipts = { surface: null, shipped: null };
  } else {
    receipts = await orchestrateGateLanes({
      exhaustive: opts.exhaustive,
      concurrent: ctx.laneResourceSplit.concurrent,
      runSurfaceLane,
      runShippedLane: () => runShippedCfgLane(opts, ctx, { allSuites, commandPlan }),
      cancelLane: (laneId, reason) => ctx.supervisor.cancelLane(laneId, reason),
    });
  }
  receipts.wasm = wasmReceipt;
  replayGateLaneTranscript(receipts, ctx, allSuites);

  // ---------- Aggregate verdict ----------
  const decision = reduceGateLaneReceipts(receipts);
  // A reader who sees only the last line must be able to tell that the wasm JS-boundary lane ran and how
  // many cases it EXECUTED. A verdict that names only the host surfaces cannot distinguish a run that
  // proved those refusals from one that never reached them.
  const wasmVerdictNote =
    `wasm JS-boundary lane executed ${receipts.wasm?.parity?.executedCases ?? "?"}/` +
    `${receipts.wasm?.parity?.discoveredCases ?? "?"} discovered case(s) on ${WASM_LANE_TARGET}`;
  if (decision.exitCode !== null) return decision.exitCode;
  ctx.result.outcome = {
    verdict: decision.verdict,
    failures: decision.failures,
    note: `surface 1 + the shipped-cfg guard both green; ${wasmVerdictNote}`,
  };
  if (decision.verdict === "FAIL") {
    for (const line of gateVerdictLines(ctx.result.outcome)) err(line);
    // Do NOT re-run the gate on any other branch to decide whether this pre-existed — the working branch's
    // gate is green by invariant, never by comparison. Triage each named failure in isolation instead:
    err(
      "next step: triage each named failure in isolation (never re-run the full gate to compare) — " +
        "node scripts/triage-gate-failure.mjs --log <this captured output>",
    );
    return EXIT_FAIL;
  }
  for (const line of gateVerdictLines(ctx.result.outcome)) log(line);
  return EXIT_PASS;
}

main().catch((e) => {
  err(`fatal: ${e && e.stack ? e.stack : e}`);
  process.exitCode = EXIT_USAGE;
});
