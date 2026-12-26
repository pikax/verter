---
name: testing
description: "Testing patterns, TDD workflow, TypeScript and Rust test conventions, sourcemap testing, and test execution hygiene for Verter"
---

# Testing Patterns & Conventions

For VS Code extension E2E fixtures, helpers API, and warm-session rules, see `/e2e-vscode-testing`.

## Closure evidence in CI

Routine CI runs focused guard/validator commands and the normal test lanes once,
including commands also cited by historical proof records. It does not rerun
commands merely because a record cites them or require current passing/skipped
totals to match old transcripts. Adding a test does not require
updating closure counts or pins. Recorded transcripts remain internally checked
historical evidence; they are not a claim that the current checkout was replayed.

There is no repository-side roadmap, closure register or mutation-replay
lane: the program DAG and its decision records are owned by the TAMA
controller database, and routine CI is the only executable evidence lane.
Do not add a test that loads a repository DAG, ledger or charter tree.

Never use commit SHAs, hashes or commit URLs as durable proof in source, tests,
CI, documentation or charters. Squash merges and rebases replace those identities.
If historical context is useful, record only the commit or PR landing title
(first line) and ISO date. These references are descriptive, not acceptance
evidence: check current code and behavior without requiring a historical Git
object, ancestry or matching history text. Remove such checks rather than
refreshing their pins. Carry this rule into all new or revised charters; it
supersedes older requirements. Runtime checkout identities and real dependency
integrity pins retain their operational purpose.

## Server Cleanup

Always kill dev/preview servers or other long-running test processes when done — stale servers interfere with subsequent runs (e.g., Playwright's `reuseExistingServer: true` uses old builds).

```bash
# After finishing with a server, kill it
# If started in background, use the process ID or port:
kill $(lsof -t -i:4173)   # Unix
taskkill //F //PID <pid>   # Windows

# Or if using pnpm/npm scripts, Ctrl+C the process
```

## Test Output Best Practices

Redirect output to a temp file, then grep — avoids re-running expensive builds:

```bash
# Good: capture once, search multiple times
pnpm exec playwright test --project=preview 2>&1 | tee /tmp/e2e-output.log
# Then search as needed:
grep -i "fail\|error" /tmp/e2e-output.log

# Bad: re-running the full test suite each time you need different output
pnpm exec playwright test --project=preview 2>&1 | grep "fail"
pnpm exec playwright test --project=preview 2>&1 | grep "error"  # wasteful re-run
```

## Deterministic Waits (no fixed sleeps)

A test never waits for a fixed time. A sleep that is long enough on an idle machine is too short under load, so it flakes, and a flaky test stops CI, merges and landing.

| Instead of | Use |
| --- | --- |
| `thread::sleep` / `tokio::time::sleep` until work "should" be done | a channel, `tokio::sync::Notify`, `Barrier` or the operation's completion future |
| sampling a counter, sleeping, sampling again to decide work has stopped | an explicit completion signal from the work itself (for example, a test hook that fires when the chain drains) |
| a real delay when time is the behaviour under test | `#[tokio::test(start_paused = true)]` with `tokio::time::advance`, or an injected clock |
| `setTimeout` / `await sleep(ms)` in vitest | `vi.useFakeTimers()` with `vi.advanceTimersByTime` / `vi.runAllTimersAsync`, or `vi.waitFor` on a condition |
| a production backoff or debounce read from a constant | an injectable duration or clock that the test sets |

A deadline is allowed only as a hang guard around a signal wait, and it must never decide the outcome.

## TypeScript Test Patterns

**Test locations**: Unit tests co-located as `*.spec.ts` next to source. Type tests in `packages/types/` use `vitest --typecheck`.

**Sourcemap testing** (see `macros.map.spec.ts`):

```typescript
const { s, source, result } = processMacrosForSourcemap(code);
const map = s.generateMap({ source: "test.vue" });
```

**Type testing best practices** (`packages/types/`):

- Use a positive assertion for the changed inference contract. Add a `@ts-expect-error` negative assertion when it discriminates a plausible widening to `any`/`unknown`/`never` or another public type-boundary regression that existing coverage does not already catch.

```typescript
it("type is correctly inferred", () => {
  type Result = SomeTypeHelper<Input>;

  // Positive assertion - type matches expected
  assertType<Result>({} as ExpectedType);
  assertType<ExpectedType>({} as Result);

  // @ts-expect-error - Result is not any/unknown/never
  assertType<{ unrelated: true }>({} as Result);
});
```

## Rust Test Patterns

Live Svelte oracle tests belong in feature-gated `svelte_oracle_harness`
modules in the compiler library and its `main` integration target. Run both with
`cargo test -p verter_compiler --features svelte-oracle --lib --test main -- svelte_oracle_harness::`.
When core runs, CI selects these modules. An oracle-only change also exercises
the default compiler cases, with full-size scale tests kept in the nightly tier.

The differential harness gives each semantic row worker an 8 MiB stack, matching
the host CPU workers. A platform-default 2 MiB thread can hit the native stack
guard before the checker's logical relation-depth refusal in debug builds. Keep
row CPU and no-progress deadlines independent of this stack reservation.

The differential harness's `Matrix::installed_packages()` resolves installed packages but does not implicitly register SDK globals. Use `.installed_typescript_libs(&["es2020"])` when a fixture needs the pinned SDK's real declarations. The names set the project's explicit TypeScript `lib` option. Registration follows that selection and its reference closure, read from shared cached parser inventories; it does not upsert or register the whole SDK. Keep the native oracle's library selection identical. Missing SDK files fail the fixture; they are never a silent skip.

Group demands over the same installed-package fixture and compiler setting in
one matrix so they reuse SDK registration, package discovery and indexed files.
Keep each setting's installed-package host isolated when shared dependencies
would otherwise belong to multiple projects with different ambient identities.

Unit-test hosts without explicit project authority use a tsconfig-less
in-memory project context. Do not fabricate a tsconfig path for that context:
configured program discovery treats its membership as authored roots and can
eagerly consume the cold artifact flights a demand or provenance test measures.
Tests of authored membership, import/reference closure or compiler options use
`new_standalone_with_tsconfig_projects` or explicitly configure the workspace
through the shared tsconfig loader. Cold-flight, footprint and parse-count
assertions remain applicable to tsconfig-less fixtures.

### Test File Organization

When a Rust source file's inline `#[cfg(test)] mod tests` block exceeds ~400 lines, extract tests to a separate sibling file. Two patterns:

**For standalone files** (e.g., `analysis.rs`):

```rust
// In analysis.rs — replace the inline #[cfg(test)] mod tests { ... } block:
#[cfg(test)]
#[path = "analysis_tests.rs"]
mod analysis_tests;
```

**For `mod.rs` files** (e.g., `ide/template/mod.rs`):

```rust
// In mod.rs — loads tests.rs from the same directory:
#[cfg(test)]
mod tests;
```

Extracted file contains module contents directly — `use super::*;`, helpers, and `#[test]` fns. No wrapping `mod tests { }` block.

**Integration-test case modules are generated.** In `verter_session`, `verter_semantic`, `verter_compiler` and `verter_lsp`, `tests/cases/mod.rs` is generated from the entries beside it: every `tests/cases/<entry>.rs` and every `tests/cases/<entry>/` directory is one module. After adding, removing or renaming a case, run `pnpm gen:test-cases` and commit the result; each crate's freshness test (`test_case_modules_freshness`) renders the list in memory and fails with that command when the committed file differs. The discovery rules live in `tools/rust/test_case_discovery.rs`; a feature-gated entry, a module name that differs from its file name, and a support-only directory are declared in its `rules_for` table.

### Repository guard scans

Repository source guards reuse immutable source inventories or indexes within
each test process. A necessary-condition filter may avoid parsing or scanning
content only when every possible violation still reaches the original rule;
retain each rule's path scope, integrity checks, and discriminating fixtures.
Nextest isolates tests in separate processes, so a once-cell alone does not
share a scan between nextest tests: the cold scan must also be efficient.

The session language, dialect, carrier and retired-symbol checks share the
walk in `tests/cases/g_misc0/production_source.rs`. Each file is read once.
The carrier confinement rule blanks string literals separately because the
classification rules check those literals. Keep each rule's path and marker
exceptions local. The coordinator checks use a separate pass over LSP sources
with their own test-file exclusions. The reprinter fixture test checks the
predicates, and its companion live-tree test owns the repository scan.

The observation-feature guard resolves each production root and dev closure
independently for host and wasm targets. Cargo remains the activation authority;
metadata declarations only bound which seed activations can affect those
closures. Cache default closures within that target/configuration and fixture
metadata within the immutable fixture. Keep package identity (including source
and version), weak edges, dependency defaults, and dev unification controls.
The bounded repository guards are held to the standard nextest speed gate and
are not on its known-slow list.

Generated component-meta corpus chunks retain a 10-second slow warning and a
20-second termination deadline in both nextest profiles, including the local
profile while its unrelated known-slow list remains. Apply policy to the whole
chunk namespace so regenerated chunks cannot inherit a longer base watchdog.
The compiled session policy guard probes nextest's override precedence and
profile inheritance, with an unrelated base-policy control. The corpus
probe uses manifest-only Cargo metadata (`--no-deps --locked --offline`) for
workspace package selectors and an empty temporary `CARGO_HOME` for metadata
and nextest children, so a compiled archive consumer needs no registry cache.
The corpus layout and generator-parity guards preserve complete fixture coverage,
authored overrides and fresh host state per logical row. Set `VERTER_CORPUS_AUDIT_TIMING=1`
when running the chunk inventory to collect pool and row timings; report these
as evidence without asserting machine-dependent elapsed times.

### TDD Workflow

Behavioral code changes use TDD. Documentation, generated projections, formatting, and mechanical metadata changes use their owning freshness/validation evidence unless they also change executable behavior.

1. Name the plausible regression or contract boundary and confirm existing coverage does not already discriminate it
2. Write or extend the smallest test and observe it fail before the production change
3. Implement minimum code to pass
4. Run relevant tests, verify pass
5. Refactor while keeping tests green

### Durable test vocabulary

Test file/module/test names, comments, fixtures, snapshots, assertion messages, and guard diagnostics describe the lasting behavior or regression boundary. They never name an architecture program/revision, roadmap/DAG, node/block/train identifier, plan phase/stage, implementation sequence, cutover stage, or deletion history. A test for work coordinated by `CCA1`, for example, names the capability or failing behavior and contains no `CCA1` reference.

A comment may supplement that durable explanation with a GitHub issue only when the issue records a specific independently reported product defect and is outside the DAG-controlled issue mappings. Never cite a DAG-managed issue, PR, node, charter, or ledger row in code or tests; the DAG coordinates delivery and is not the defect contract.

### Test Economy

The recursive mapped-index regressions share one generator and one set of
assertions. The gate runs `recursive_mapped_index_publishes_dotted_paths_across_three_modules`
(20 entities across three modules, under the default request fuse),
`recursive_mapped_index_publishes_dotted_paths_in_small_cyclic_layouts` (six
entities across three modules and ten across five) and
`recursive_mapped_index_work_is_affine_and_fits_every_full_size_layout`. Each
asserts the exact dotted-path set and the instantiation bound `15n + 20`
through the public host resolver. The last is the gate version of the
full-size layouts: at 5, 10 and 15 entities across five modules, the
instantiations, the request operations charged against the allowance and the
paid computations must each grow by exactly the same amount per five entities,
and the affine work at 25, 75, 100 and 300 entities must meet the `15n + 20`
bound, the 50,000-operation allowance and the 25-to-75 fourfold growth check;
the proof work's second step stays within a sixteenth of its first. The
100- and 300-entity layouts and the 25-to-75 growth test, unchanged, are in
the `nightly_scale` module, in the nightly scale tier (CLAUDE.md, Test Speed).
No environment variable selects a population; the large-key mapped-value
benchmark keeps its separate 1,000/3,000/10,000-key populations.

Gate versions of nightly scale tests use `crate::scale_gate` in
`verter_session`: `affine` and `quadratic` require a counter's finite
differences of the next order to vanish over equally spaced sizes and give
its exact count at a full size, `measured_work` reads a host's deterministic
counters (charged operations, connected work, relation checks, cold builds,
instantiations, decided conditionals, substitutions) around a demand, and the
gate version applies the full-size test's own bounds to the counts at its
sizes. A counter that is not deterministic (a hash-collision count) is not
fitted; its per-size bound runs at the gate sizes instead. A stack-bound test's
gate version shrinks depth and stack together so the per-level stack it allows
is no larger than the full-size test's, and stays past any depth limit the
full-size test crosses.

The Svelte projection profile gates run one solution build per pinned
TypeScript engine. Every profile and corruption/publication twin remains a
separate project with its original checking options, globals, consumer and
declaration directory. Batch diagnostics must be attributed by project, and
unassigned errors and missing per-project build receipts fail the gate. One
dirty project must never make another appear dirty or mask a clean consumer.
Engine pins and fixture populations remain authoritative. Launcher counts are
work evidence; elapsed times are
samples rather than portable performance thresholds.

Tests are evidence, not a quota. At preflight, map each changed contract to the smallest sufficient proof before proposing new tests:

- Prefer an existing test, then extending or table-driving one existing test, before creating a new test or file.
- Every proposed new test must name a plausible regression or contract boundary not already discriminated by the current suite.
- When a helper moves, keep its behavioral cases with the new owner. Retain a caller-side case when it exercises behavior that caller adds.
- For an editor or browser test, identify the routed fixture and the observable result that must fail when the feature disappears. For a test-runner guard, exercise the runner's actual output for each claimed disposition.
- Existing behavioral coverage, compiler/type/capability enforcement, static validation, canonical gates, bounded inspection, and benchmarks are valid evidence when appropriate; record a terse rationale.
- Do not add prose or formatting assertions unless those exact bytes are a public contract. Do not add implementation mirrors, duplicate permutations, or tests that merely restate the implementation.
- Negative and mutation tests are reserved for plausible critical fail-closed/correctness boundaries or reproduced defects. They are not universal companions to positive tests.
- Incremental, cancellation, stale-publication, counter, allocation, soak, and performance evidence applies only when the change touches the corresponding authority or hot path. Otherwise record it as not applicable with a terse boundary-based rationale.
- New features and bug fixes still require adequate regression evidence. Refactors must keep applicable existing coverage green; they do not earn new tests merely by changing structure.

### Whole-module growth probes

Read export-table suffixes through one `HostResolverContext` and its request
view, as production does. The test-only `VerterHost` route adapter captures a
fresh view per call, so using it for every suffix repeats dependency validation
and snapshot setup. Include those suffix reads in proof-work accounting; a
counter sampled only after the root build cannot detect that quadratic replay.
Keep every suffix's binding/proof assertions and the final literal-value probe.

### LSP request barriers

Reuse one server for read-only fixture matrices. Batch independent edit cases
with distinct canonical paths through one workspace per provider so their real
quiet windows overlap; settle every case's diagnostic receipt before measuring
foreground work. The coordinator's `block_in_place` path requires a multithreaded
runtime, which cannot use Tokio's paused clock. After proving the edit publications
finished, its test-only dispatch barrier can hold subsequent background revalidation
while foreground counters are sampled; already-dispatched diagnostics must finish
before sampling. Snapshot provider drains have a test-only execution fence on
the document registry: hold its write guard after taking the import-publication
lanes to observe running drains finish and exclude successor passes throughout
foreground sampling. Aborting the fixture's outbound writer does not stop those
producers. For queued-waiter cancellation, poll the acquire future to
`Pending`, assert participant registration, then drop the future; a zero-duration
timeout still pays a timer turn. Concurrency regressions
should force the relevant orders and observe lock ownership at the decision
boundary rather than rely on repeated probabilistic races. A flag set before
`write_lock` signals intent, not an actually queued writer. Hold an existing
reader and observe failed `try_read` admission when proving writer preference;
release the held guard on assertion failure before joining the writer.
Fixture drain tasks
must abort on assertion failure as well as success.

LSP mock foreign-target checks settle after both `ProviderDispatch` and
`ProviderDecode` barrier waits. Capture the held target bytes before the
response and compare them immediately before return; checking inside the
barriered answer misses changes made by the decode barrier.

### A declared check must be bound to a lane

A committed test that no command runs is not coverage — it reads as coverage,
which is worse than an absent test. A comment saying "checked by X" is not a
binding; the binding is a named lane that runs X and fails when X fails.
Before citing a check as evidence, find the command.

The recurring trap is a fixture no default runner reaches. Vitest does not
evaluate type-level assertions, and the package builds exclude spec files, so
type-only contract fixtures compile nowhere unless a dedicated TypeScript
project is run explicitly. `packages/component-meta/test/*.test-d.ts` is bound
through `tsconfig.contract-tests.json` to
`pnpm --filter @verter/component-meta run test:types`, which CI's _JS Build &
Test_ lane runs after `build:ts` (the fixtures assert the built `dist`
declarations as well as the source ones). A new `*.test-d.ts` under that
package's `test/` is picked up by pattern; a type contract placed anywhere else
needs its own binding.

Same rule for a new lane-external command: real-provider suites, Svelte
conformance, compile-fail fixtures, and proto freshness are outside the
canonical nextest surface, so a green core gate is not evidence for any of
them.

The same holds for capture-dependent suites. Audit records, footprints, timing
and every other optional observation compile only under `semantic-observe`
(see `docs/arch/semantic-observe.md`), and the canonical gate builds without
it. A Rust test that reads a captured record carries
`#[cfg(feature = "semantic-observe")]` with the one-line comment
`// Reads optional audit capture: runs in the instrumentation lane.` and is
bound to `node scripts/observe-lane.mjs run` (nightly `rust-observe`), which tests
every workspace member declaring the feature with it on under the core filter.
Pull-request `rust-observe` runs `node scripts/observe-lane.mjs smoke`: one
host-backed compile example checks real output, a stored audit record, and
the audit-disabled control without building the full test harnesses or fixture
metadata. Ordinary correctness tests remain in the default PR suite.
Keep a default-build test for each public audit surface asserting
`AuditCaptureState::Unavailable` or the unavailable-capture error, so the
default build still discriminates. TypeScript specs that read records branch on
the binding's `captureAvailability()` and assert the unavailable outcome on a
default binding.

### Deletion evidence

Retiring a mechanism, guard, or test requires naming the removed mechanism, the
surviving owner of its invariant, and the preserved proof that still fails when
the invariant breaks — in the same change, with the mechanism's exclusive
helpers, fixtures, allowlists, module wiring, and owning-doc references removed
alongside it. Report production, tests, comments, and generated/fixture data as
SEPARATE measures; never pool them into one "lines removed" figure and never
commit the numbers into the tree (they go stale, then get regenerated instead of
re-derived). A test or guard retirement claims a maintenance and build benefit,
never shipped runtime speed. Full contributor-facing text:
`docs/contributing/removing-a-mechanism.md`.

### Pinned Vue Macro Runtime Oracle

The official Vue macro baseline is generated only from the repository-pinned
local `@vue/compiler-sfc@3.6.0-rc.15`; tests must not fetch compiler output from the
network. `scripts/vue-macro-runtime-oracle/oracle-lib.mjs` parses compiled
JavaScript and compares normalized runtime facts instead of carrier formatting.
Schema v2 records compiler/profile provenance, constructor order, `skipCheck`,
literal-safe defaults/`defaultKind`, and `typePresent` so an omitted type cannot
collapse with explicit `type: null`. Profile fixtures cover development,
production, and production custom-element output. A
`verter-complete-extension` row records the official
Unknown baseline and may be refined only by a canonical `Complete` Verter
result.

Regenerate and verify with:

```bash
node scripts/gen-vue-macro-runtime-oracle.mjs
node scripts/gen-vue-macro-runtime-oracle.mjs --check
node --test scripts/vue-macro-runtime-oracle/oracle.test.mjs
```

Never hand-edit
`crates/verter_session/tests/fixtures/vue_macro_runtime_oracle.json`; the
generator owns it. The canonical gate runs both drift verification and the
oracle unit tests.

### End-of-change Checks

Outside the orchestration landing-train lifecycle — a local change NOT driven as a train — run the canonical Rust pair after the change, per the repo End-of-change Checks. The full workspace suite is the canonical completeness gate.

Any change driven THROUGH the landing-train lifecycle — including a single substantial train (even a one-slice train) — uses the tiered gating: during slice implementation and fix cycles, targeted runs (changed tests + affected crates + a conservative reverse-dependency closure) are ITERATION EVIDENCE ONLY, and a selector that cannot prove the affected closure MUST fall back to full-workspace coverage for that run (still iteration evidence, never landing evidence); the canonical pair runs at exactly the two lifecycle points — after the final content change on the rebased, landing-frozen train tree, and again independently at post-land confirm. Targeted success is never landing evidence, and the standalone clause above never lets a train-driven change skip the frozen-tree final gate.

The canonical gate's omitted resource defaults are independently measured.
Test threads are `min(12, available CPUs)`. Build jobs are additionally clamped
by the effective memory ceiling: 12 jobs from 16 GiB, 8 jobs from 12 GiB, and 4
jobs below that, always capped by available CPUs. This keeps the documented
24-GiB host at 8 build jobs under its unchanged 12-GiB default ceiling; the
measured 12-job peak was 11.60 GiB and is too close to call portable there.
Explicit positive overrides remain exact. Windows uses full nextest capacity;
the provider-free core has no provider-specific `max-threads = 1` groups.
Core tests and the BF2 inventory keep their normal nextest concurrency; no test
group serialises slow rows (serialised, the three reversed-union rows alone
outran the 30-minute core step).
Real-provider tests run through dedicated serial libtest jobs, while compile-fail
fixtures run through standalone Cargo binaries rather than nextest test targets.
The local live-provider timeout override uses the structural CI ownership
selectors for LSP and type-runtime tests. The LSP
`mock_completion_inventory_and_effective_nextest_policy` test reads compiled
libtest discovery and checks Core selection and serial groups with nextest
under both profiles. The native probes reuse the running test binary through
nextest's build-metadata inputs and one Cargo workspace metadata query; they
never compile a synthetic workspace. One Core-filtered group listing per
profile proves both selection and serialization. It projects every
timeout-bearing override onto a test group in a temporary configuration so nextest's own precedence and inheritance
expose any exemption matching a mock, including package-wide overrides. Original
timeout values remain present for native validation, and compiled live-provider
controls must retain their exemption. Mock child-contract completion variants
keep Core ownership,
their serial test group, and each profile's ordinary watchdog even when their
names include `tsgo` or `tsserver`.

The semantic gateway privacy rails remain in the core nextest inventory. They
type-check their foreign-crate fixtures directly with rustc, preserving the
diagnostic snapshots and checking a sanctioned gateway positive control first.
`scripts/compile-fixture-artifacts.mjs archive` builds/lists the test binaries,
stages compiler metadata and proc-macro libraries reported by that Cargo
build plus the sources backing imported diagnostic excerpts, then archives the
warm binaries and metadata. Both CI and the canonical
gate use this builder. Default `archive --workspace` runs use Cargo's locked
package graph to select the three fixture externs and all their transitive
dependencies by package ID. This includes proc macros and the packages that
supply diagnostic excerpts. Custom build selections and `prepare` keep the
full artifact stream. Metadata comes from the current Cargo artifact messages.
Cargo-reported `.rmeta` files are preferred when available; otherwise the
reported `.rlib` supplies its embedded metadata. An unreported `.rmeta` sibling
is never assumed or selected. Proc-macro libraries and transitive dependencies
remain in the bundle, and a missing selected artifact is a setup failure.
The manifest binds the bundle
to the test binary and external metadata by SHA-256 content, and uses relative
paths so extraction relocates it. Local consumers also compare available build
metadata, catching metadata-only rebuilds; validation runs once per test process.
The rail discovers every `tests/ui/fixtures/*.rs` file at runtime and requires
its diagnostic snapshot rather than maintaining a filename inventory.

For a focused local run, prepare metadata with the same package/target/feature
options before running nextest:

```bash
node scripts/compile-fixture-artifacts.mjs prepare -p verter_semantic --test main
cargo nextest run -p verter_semantic --test main type_info_privacy_rails
```

To build a reusable archive directly:

```bash
node scripts/compile-fixture-artifacts.mjs archive --workspace --archive-file artifacts/rust-nextest-archive.tar.zst
```

The archive includes `compile-fixtures` under the target directory, independently
of the Cargo profile and target triple. Missing or
mismatched metadata fails the privacy test instead of rebuilding dependencies
inside it. Other compile contracts continue to use their standalone lane.

On Windows, `--prepare` still warm-lists every archived suite and accepts only
an exact status 0. Proc-macro suites are real test suites, not filterable
compiler artifacts; their direct first launch prepends the suite's listed
`rust-build-meta.platforms[build-platform].libdir` to the already-sanitized
child PATH so the Rust host DLLs resolve. Missing, unavailable, or non-absolute
libdir metadata fails setup; no suite is skipped or tolerated.

The canonical full verification pass:

1. `node scripts/gate.mjs` — CANONICAL provider-free local Rust gate. It builds/lists the SINGLE TEST UNIVERSE once, verifies that core/tsserver/tsgo form a complete disjoint partition, then runs archive-backed Surface 1 without real-provider packages/tests or `verter_svelte_conformance`. It also runs the shipped-cfg lane (compile check + `verter_shipped_cfg_contract` nextest run under `no-debug-assertions`), whose receipt is equally required — a PASS means Surface 1, the wasm JS-boundary lane, and the shipped-cfg guard all passed. Use `node scripts/gate.mjs --exhaustive` for CI, release, complete failure diagnostics, and comparable benchmarks. See `docs/contributing/gate-performance.md`.
2. `node scripts/provider-ci.mjs run tsserver` and `node scripts/provider-ci.mjs run tsgo` — dedicated serial real-provider lanes. The tsserver lane requires the language-shared and TypeScript-plugin build outputs; the tsgo lane requires the pinned local engine installed by pnpm, and also runs the embedding library's `cases::live::` tests, which use the installed classic compiler and Vue as well. CI owns that setup explicitly. Only PRs add `--pr` to the tsgo runner. This skips `::nightly_scale::` in the live suites of the language server and of the embedding library. Flow narrowing shares provider projects across short document lifetimes and sweeps 16, 32, 64 and 128 callbacks per shape on PRs. Nightly runs the full matrix on both engines. The provider-free growth checks keep their full sizes.
3. `node scripts/compile-contracts.mjs` — every compile-fail/pass fixture, including feature-specific variants, through standalone non-test Cargo binaries. These builds are absent from nextest discovery.
4. `cargo test --no-fail-fast -p verter_svelte_conformance --features conformance-tests --lib --bin verter_svelte_conformance --test main -- --test-threads=4` — the dedicated Svelte conformance lane.
5. `pnpm proto:check` — proto regeneration/format freshness in the lint-style lane, never as a Rust test.
6. `cargo clippy --workspace --all-targets -- -D warnings`
7. `cargo check --workspace --release` — the only thing in the loop that compiles the REAL release profile (opt-level 3 + fat LTO); surface 1 is debug and the shipped-cfg lane uses the cheap `no-debug-assertions` profile. `debug_assert!` gates on `cfg!`, a RUNTIME constant, so its body still name-resolves in release: a `#[cfg(debug_assertions)]` helper called inside one is an E0425 in every release build (napi and wasm artifacts included) while compiling clean in debug. It is a CHECK and RUNS NO TESTS, so it cannot observe the runtime half of that class — a state mutation written inside a `debug_assert!` argument compiles fine and silently never executes in a shipped build. `verter_shipped_cfg_contract` under `no-debug-assertions` is what covers that half — the ONLY tests in the repo that execute with `debug_assertions` off — and step 1's gate runs it as its shipped-cfg lane. Mirrored in CI by the `rust-build-configs` job, which owns the same two commands directly.
8. `cargo clippy --target wasm32-unknown-unknown -p verter_wasm -- -D warnings` — host clippy cannot see target-gated code. `wasm-checks` runs Clippy and the instrumented build check on Rust changes. Its JavaScript boundary tests run in parallel with `wasm-build` under the same artifact filter. `ci-success` requires both jobs.
9. `cargo fmt --all --check`
10. `pnpm test` for TypeScript changes

Confirm `cargo clippy --version` reports the `rust-toolchain.toml`-pinned version before trusting
2–4. Clippy output from a different toolchain is not evidence about the one CI runs.

The gate runner also emits an advisory warning for each non-exempt production Rust source above 1,500
lines, formatted as `path (N lines)`. This scan is informational only: its findings do not enter either
surface analyzer, the failure accumulator, or the final gate verdict.

**Gate telemetry is report-only.** From immediately after mutex acquisition through advisory and teardown,
the runner records stable lane-local phase durations/peaks plus the supervisor's highest same-snapshot
aggregate live-forest RSS, total process count, and per-lane contributions. It emits a bounded host/tool fingerprint and
paired `gate-work/gate-telemetry-v1.{log,json}` artifacts. `complete` means every applicable phase was
measured and terminal handling ran; partial or watchdog-aborted runs stay `partial`, while a fully executed
red test run may still be measurement-complete. Bounded version/help probes share a separate hard aggregate
startup-reporting deadline and hard-terminate their direct child; the canonical build/test deadline starts
only after startup collection settles. Failed reporting warns and makes telemetry partial.
Cargo timing snapshots require either proven pre-launch absence or a changed pre/post content identity when
exact-file deletion fails. These paths never select tests, add a retry/run, alter the failure accumulator,
or affect exit status.

A local fail-fast cancellation marks a live shipped phase `aborted` and any unadmitted remainder `not-run`,
so telemetry is `partial`; the coverage-aware receipt reducer independently emits FAIL and never consults
telemetry. Exhaustive benchmark runs
must pass `--exhaustive` explicitly or their wall time is deliberately truncated and not comparable.

Cargo stable HTML timings are capability-gated on the dev archive, shipped compile check, and shipped
contract only, then copied immediately from the producing target's overwrite source to three distinct
`gate-work/cargo-timings/` files. Archive-backed Surface 1 gets no Cargo timings flag. Nextest reports count
final process identities separately from parseable timing identities at total/package(crate)/binary/family
levels; legacy `count` remains the timed-count alias. See `docs/contributing/gate-performance.md` for phase IDs,
fingerprint fields, schema, and artifact names.

**Provider prerequisites belong to provider jobs.** The core gate neither builds nor probes third-party
provider state. The tsserver job installs the workspace and builds exactly
`@verter/language-shared` plus `@verter/typescript-plugin` before running
`node scripts/provider-ci.mjs run tsserver` with `VERTER_REQUIRE_TSSERVER=1`.
The tsgo job installs the pinned local engine before running its serial lane with
`VERTER_REQUIRE_TSGO=1`. The LSP, type-runtime and session selectors use
`--lib` or `--test main` for the binary that owns each case. Archive
verification rejects a matching case in any other binary. Whole-package
selectors keep all their targets. Keep each package's Cargo feature graph
independent, including test-only engine features. Provider runner failures are hard failures; there is no
skip or freshness tolerance in the core gate.

The archive, tsgo, transport and nightly scale builds share an sccache
namespace for compatible compilation units. Their CI test profiles retain
debug assertions and overflow checks but omit line tables. The CI core archive
also passes `--strip-symbols` to the archive builder. It sets Cargo's
`profile.test.strip` on the command line so unrelated dependency cache keys
stay shared. Test names and assertions remain,
but native backtraces may lack function names. The scale build
can populate the default-branch cache even when a merge reuses PR results.
The transport job compiles its feature-specific test executable alongside
the two bindings. Execution requires all three artifacts and checks the exact
test count and the number passed.

`scripts/ci-impact.mjs` keeps reviewed Rust test modules local to their
owning crate and explicit path consumers. A source change in the same diff
still propagates through the full dependency graph. When moving a module
into production or sharing it with another crate, update its classification
and test the affected consumer gates.

The serial provider runner emits advisory `PROVIDER TEST TIME` lines and saves
`provider-timings/{tsserver,tsgo}.json` below the Cargo target directory. CI
uploads that directory. Stable libtest rejects its advertised `--report-time`
flag, so durations use the flushed test-name and terminal-status stdout edges;
pipe batching can round short tests down to zero. Timing persistence never
changes the test verdict, selectors, watchdogs, or serial lifecycle.

Real-provider fixtures stage authored sources per process and materialize their
pinned dependency closure once per staged root, only after every supplier
succeeds. Failed initialization remains retryable. Content corpora whose claim
does not concern root membership retain one configured-project member and
atomically replace its bytes between cases. Each case still runs the real
watched-file/open/close lifecycle and its complete semantic oracle; a file lease
outlives document cleanup, including cleanup after an assertion panic.

The flow corpus separates provider semantics from compiler growth. Live
`LIVE_MATRIX_SIZES` retain all valid/broken shapes, exact diagnostics, mapped
spans and every callback at sizes 16–128, including nested loop frames. Native
`MATRIX_SIZES` remain 128–1024:
`chains_and_nested_scopes_grow_linearly` counts generated bytes, transform
operations, references, conditions, links and callbacks;
`flat_and_nested_matrices_grow_linearly` and
`nested_component_tags_grow_linearly` read production `FlowWork` at operation
sites and require every callback and condition plus ≤2.2× growth per doubling.
`restored_path_replay_fails_the_growth_oracle` retains the quadratic negative
control. Run these native proofs alongside the live leg when changing its size
range; a smaller provider corpus alone is not growth evidence.

Provider-free LSP flow growth and semantic-suite coverage tests live in
`crates/verter_lsp/src/flow_fixture_tests.rs`, alongside the partition builder
shared by the live semantic tests. Keep `real_provider_tests::` reserved for
paired live-provider variants: archive partition verification rejects tests
there without an explicit tsserver or tsgo selector. Native guards remain on
the provider-free core lane.

**Conformance-harness preflight — real work, before Cargo.** Before the archive
build, the core gate runs only the harness-owned
`packages/framework-conformance-harness/bin/gate-smoke.mjs typescript`. The separate required BF2 lane
realizes its pinned oracle offline and then runs `gate-smoke.mjs vapor` before exact inventory listing.
Vapor calls the real exported `ensureVaporRuntimePreloaded()` path; TypeScript calls the real exported
`observeTypeScript()` with a multi-file in-memory observation in the `workspace` domain and asserts its
export plus zero relevant diagnostics. No DOM or virtual-host logic is copied into the gate. Each mode runs
under process-tree supervision and succeeds only with the exact-key, mode-bound
`verter-harness-smoke/v1` object receipt emitted after the work completes. Core TypeScript retains the
canonical gate's deadline/stall/RSS enforcement and telemetry. BF2 Vapor uses the dedicated lane's
90-minute absolute deadline and teardown without adding a stall, memory, build-job, or test-thread limit.
Non-zero exit, applicable supervisor abort, signal, spawn failure, or a missing/invalid/mismatched/extra-key
receipt is setup failure 127 with exact `HARNESS-SMOKE FAILED [<mode>]` attribution;
there is no skip, warning, or tolerance. A successful oracle-cache load does not
claim that DOM bootstrap or virtual TypeScript observation works.

**Shipped-cfg guard — what it covers and what it does not.**

The lane runs on every real gate invocation and has no enable flag and no skip disposition: a missing,
cancelled, zero-selection or count-mismatched shipped receipt is incomplete required coverage and the gate
reports FAIL. In CI the `rust-build-configs` job owns the same two commands directly, so the lane executes
on every rust-touching PR as well as on `release.yml`'s `node scripts/gate.mjs --exhaustive`.

`std::debug_assert!` does not evaluate its argument when `debug_assertions` is off, and
`#[cfg(debug_assertions)]` items do not exist there. Every shipped artifact (the LSP binary, napi, wasm) is
built that way. So a state mutation written inside a raw `std::debug_assert!` argument would run in every
debug test and in NO shipped build. Two structural layers close this for the macro-argument-evaluation
class: `verter_debug_assert`'s clippy `disallowed-macros` ban on the raw `std::debug_assert!`/`_eq!`/`_ne!`
macros (enforced by `cargo clippy --workspace --all-targets -- -D warnings`) routes every call site through
`verter_debug_assert!`/`_eq!`/`_ne!` instead; those macros themselves force-evaluate their condition/operands
into a local binding BEFORE branching on `cfg!(debug_assertions)`, so the argument always runs regardless of
profile — only the pass/panic check is debug-only. (`#[cfg(debug_assertions)]` items disappearing from a
shipped build is a separate class this pair does not cover — see below — and this guard is retained until
both the `debug_assert!`-argument class and the `cfg(debug_assertions)`/overflow-checked-arithmetic classes
are structurally eliminated repo-wide.)

- **Nothing else in the repo sees the runtime-no-op class this guard was designed for.** Surface 1 is a
  debug build, so an in-scope effect would happen and the tests would pass there regardless.
  `cargo check --workspace --release` compiles the shipped cfg but RUNS NOTHING, so it cannot observe a
  runtime no-op either. Only executing tests with `debug_assertions` off makes it observable.
- **How.** (a) `cargo check --workspace --all-targets --profile no-debug-assertions` — compile-only, catches
  an item wrongly hidden behind `cfg(debug_assertions)` or anything else that fails to compile under the
  shipped configuration, across the WHOLE workspace, without running anything. (b) A small package-scoped
  `cargo nextest run -p verter_shipped_cfg_contract --cargo-profile no-debug-assertions` — NOT another
  `--workspace` archive, NOT a second whole-workspace run: a normal `cargo nextest run -p <pkg>` that builds
  only that crate + its dependency closure. `verter_shipped_cfg_contract` is deliberately small ("dozens of
  tests at most") and covers only the production code paths its own tests exercise — see the crate's own
  module doc for the current per-crate audit of what has `cfg(debug_assertions)` blocks today.
- **It is also a compile gate, via step (a).** A dependency's item gated on `debug_assertions` is a profile
  accident: the predicate is evaluated per compilation unit, so a dependent crate's test code can reference
  an item that vanishes under another profile. Under this profile that is a COMPILE error in the gate rather
  than a shipped-build surprise.
- **Selection integrity.** The guard fails closed (exit 127) if `cargo nextest run -p
verter_shipped_cfg_contract` selects a different number of tests than an INDEPENDENT scan of that crate's
  own source finds `#[test]` attributes — not merely "selected zero tests", which a regression that compiles
  out every behavioral test while leaving the two profile-sanity canaries intact would still satisfy.
- **The class is discriminated, not merely asserted.** The behavioural test
  `alias_registration_state_change_survives_under_shipped_cfg` observes the upsert path's single
  alias-map mutation through the public `VerterHost` entry point with an UNCONDITIONAL assertion. Moving
  that mutation inside a raw `std::debug_assert!` argument makes it FAIL under `no-debug-assertions` and
  PASS under `dev`, so the lane discriminates the exact defect it exists for rather than passing
  regardless. That plant deliberately bypasses the clippy `disallowed-macros` rail described above: the
  two rails are independent, and this one has to hold on its own for the `#[cfg(debug_assertions)]` and
  overflow-checks classes the clippy ban does not reach.
- **NOT covered, explicitly.** It is not an optimised build of the workspace: the profile inherits dev
  codegen (workspace crates at opt-level 0, dependencies at opt-level 2 exactly as `dev`, no LTO, many
  codegen units), so optimisation-, inlining- and LTO-dependent behaviour is out of scope. It
  covers only `verter_shipped_cfg_contract`'s own tests, not the whole workspace — a `debug_assertions`-
  dependent regression in an untested production path elsewhere is not covered by step (b) (step (a) still
  catches a `cfg(debug_assertions)`-hidden COMPILE failure anywhere in the workspace). The real `release`
  profile is compiled only by `cargo check --workspace --release`, which runs no tests.
- **Cost.** One compile-only whole-workspace check under a different profile (a different unit hash, so no
  artifact is shared with the dev archive) plus one small package build+run — not a second whole-workspace
  archive+run.

The exact provider-free Surface 1 filter is generated by
`node scripts/provider-ci.mjs filter core`; running bare
`cargo nextest run --workspace` is useful only for debugging and is not evidence
for the canonical lane partition. The gate requires `node_modules` for its
TypeScript conformance-harness smoke. Proto freshness is independently enforced
by `pnpm proto:check`; it never skips or participates in the Rust gate verdict.

Bare `cargo test --workspace --tests` historically silently SKIPPED the verter_session integration suite (~4404 tests): a `session_metrics` Cargo feature unified differently standalone vs in the workspace, dropping those binaries from the workspace test set, so the run reported green while never compiling them. That feature has since been replaced by a runtime `HostConfig.metrics_enabled` toggle, and the skip no longer reproduces — confirmed by diffing the built executable sets of `cargo test --workspace --tests --no-run -v` against `cargo test -p verter_session --tests --no-run -v` (same verter_session executables in both). Still, neither that command nor plain `cargo nextest run --workspace` is the sole Rust gate; use `node scripts/gate.mjs` so the provider-free partition is verified and applied.

Do not run bare `cargo test --workspace` (no `--tests`) by default — it also runs doctests and example builds, substantially slower. Run doctests (`cargo test --workspace --doc`) only when rustdoc examples changed or explicitly requested.

### §1a Mutation Recipes

Use a reversible mutation recipe only when preflight identifies a plausible critical fail-closed/correctness boundary or reproduced defect for which the mutation materially proves discrimination. Verify the starting SHA; prove the plant applied; run the named guard and require RED; restore; verify a clean original SHA; run GREEN; and run an unplanted control. Persist commands and results. Read every new test body; reject stubs, always-true assertions, implementation mirrors, duplicate permutations, and non-discriminating characterization. When a mutation recipe is selected as gate-bearing evidence, the independent confirmer replays it; do not sample within that selected recipe set.

Canonical in-tree examples of fully self-contained recipes (in-memory plant → expected verdict → trivial restore + GREEN control): the Vue structural-conformance discriminator `crates/verter_vue_conformance/tests/cases/conformance_discriminator.rs` (cosmetic-PASS vs behavioral-FAIL mutations on committed goldens, each plant proven applied) and the Svelte oracle discriminator in `crates/verter_compiler/tests/cases/svelte_client_emit_topology.rs`.

### Timeout Is Never a Pass

When shortening a process-harness integrity test's injected deadline, arm it
after an explicit fixture readiness check; startup scheduling must not prevent
creation of the grandchild whose teardown the test proves. That readiness wait
ends when the child has already exited, and the post-kill liveness check keeps
a reap backstop long enough for a loaded host to drop the pid. Keep ordinary
invocation deadlines unchanged. A transport read failure must kill the live driver before waiting
for its exit, retain the harness-failure classification, and stop later probes.
The broken-stream and wedged-child-tree tests stay on each profile's ordinary
slow-timeout (no new per-test entry) and retain their classification and
descendant liveness assertions.

A timeout or incomplete run is never green and never presumed environmental. Rerun the timed-out test in isolation with an adequate timeout and no co-resident heavy work: if it clears → environmental (retain both artifacts); if it repeats → collect hang diagnostics; if classification stays ambiguous → HARD FAIL. The advertised slow-timeout must match the configured one — `.config/nextest.toml` advertises ~60s but configures 5s×3, killing valid tests around 15s on an 8GB host; fix that mismatch rather than tolerating false timeouts. Genuinely long tests get explicit per-test overrides.

### Enum-variant ripple (silent catch-all absorption)

When changing a variant of a widely-matched enum (`SemanticQueryKey`, `TypeExpr`, `WorkKind`, `EmitOp`, etc.), `cargo check` does NOT flag a `_ =>` catch-all that silently absorbs the changed variant. Grep every `match` on the enum for `_ =>` / `..` wildcards (and every TS `default:` switch) and confirm each intends the new behavior. Distinguish ANALYZER-IR consumers (which see the raw analyzer variants) from DISPATCH-RAISED consumers (which see the collapsed forms produced at `raise.rs`) — the same logical change may need edits in both.

### Test Validation Pattern

All codegen tests must validate generated JS syntax:

```rust
let result = compile_sfc(source);
let tpl = result.template.unwrap();
// Parse generated code with OXC to verify valid JS
let parsed = oxc_parser::Parser::new(&alloc, &tpl.code, source_type).parse();
assert!(parsed.errors.is_empty(), "JS parse error: {:?}\n{}", parsed.errors, tpl.code);
```

### Never Hand-Edit Generated Goldens

Regenerate goldens from their authoritative source and record the source-manifest identity in the review evidence packet. A hand-edited golden is a defect, not a fixture update.

### Testing Strategy

- **Unit tests**: Test individual plugins with minimal SFC snippets
- **Integration tests**: Test full transformation pipeline
- **Type tests**: Verify TypeScript inference (using `vitest --typecheck`)
- **Sourcemap tests**: Verify position mappings

### Architecture Guard Rule (MANDATORY)

Every new `CRITICAL` architecture rule must land with primary EXECUTABLE enforcement in the same change. Primary architecture enforcement uses type or capability boundaries, dependency checks, AST-aware analysis, or a discriminating behavioral guard that fails against old behavior. Textual/substring scanning may exist only as a secondary retired-symbol tripwire and cannot establish architectural compliance. Prose plus a future follow-up is insufficient — a rule without primary executable enforcement is not durable enough for this repo's migration style.

### Test Hermeticity (MANDATORY)

Default-run tests must depend only on locally-vendored fixtures. The canonical run (`node scripts/gate.mjs`: one workspace archive/list, then archive-backed Surface 1 plus the shipped-cfg lane) must compile and pass on a fresh checkout without any `.integration-tests/repos/<third-party>/...` clones, sibling repositories, or other external corpora present alongside the workspace.

When needing fixtures from a third-party project (e.g., `nuxt-ui` Vue corpus), vendor a snapshot into the consuming crate's `tests/<feature>/fixtures/` and refer to them with `include_str!("./fixtures/...")` or path-based loaders. Preserve upstream license attribution in sibling `LICENSE.md` and `README.md` for provenance.

Tests requiring live external corpora (e.g., periodic drift detectors comparing the vendored snapshot against the upstream submodule) must be gated behind a Cargo feature naming the corpus dependency:

```toml
# crates/<crate>/Cargo.toml
[features]
external-corpus = []
```

```rust
#![cfg(feature = "external-corpus")]
//! Optional drift detector — gated so the default gate run
//! (`node scripts/gate.mjs`) stays hermetic.
```

Guard `external_corpus_paths_not_present_outside_gated_tests` (in `crates/verter_session/tests/cases/architecture_guards.rs`) rejects `include_str!` / `include!` / path-string references to `.integration-tests/repos/...` from any test file not gated behind such a feature.
