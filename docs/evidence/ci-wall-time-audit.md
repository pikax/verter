# CI wall time and projection test audit

12 December 2026 · Follow-up to [PR #1283](https://github.com/pikax/verter/pull/1283)

**Five projection verifiers now make 10 Cargo calls per full PR, down from 57.** They still run the Rust tests and both TypeScript engines. Removing the Rust mutation runs also eliminates six Cargo calls in the separate STP21 verifier. The focused test audit removed 16 test declarations and 24 further repeated executions per full compiler matrix. The 16 removed cases occupied only about 85 ms in the [baseline PR run](https://github.com/pikax/verter/actions/runs/48878589871).

The five affected PR verifiers accounted for 31m 19s of combined runner time including the checks that remain. Those jobs ran in parallel. On this run the next bottleneck limited the potential wall time saving to 2m 46s. The actual change in elapsed time needs a comparable PR run.

## Where the time went

| Successful PR run                                                               | Elapsed | Last prerequisite | Next bottleneck outside projection                 |
| ------------------------------------------------------------------------------- | ------: | ----------------- | -------------------------------------------------- |
| [Previous PR](https://github.com/pikax/verter/actions/runs/48851989539)         | 27m 24s | Providers         | Build configurations finished 62s before providers |
| [First consolidation](https://github.com/pikax/verter/actions/runs/48871481505) | 36m 20s | Projection 2      | Transport finished 12m 28s earlier                 |
| [After rebalancing](https://github.com/pikax/verter/actions/runs/48878589871)   | 26m 28s | Projection 1      | Transport finished 2m 46s earlier                  |

These are separate runs with different code, queueing and cache state. The first two provide context. The last run is the baseline for this change. Its 44 successful jobs occupied 4h 39m 12s combined. The 67-second push to main reused existing results and is excluded.

| Latest run                                                                                | Start after trigger | Finish after trigger | What the job measured                                                                                                                 |
| ----------------------------------------------------------------------------------------- | ------------------: | -------------------: | ------------------------------------------------------------------------------------------------------------------------------------- |
| [Projection 1](https://github.com/pikax/verter/actions/runs/48878589871/job/150314251401) |              3m 26s |              26m 07s | Verification took 21m 42s. STP16, 17 and 18 accounted for 1,100s combined.                                                            |
| [Projection 2](https://github.com/pikax/verter/actions/runs/48878589871/job/150314251290) |                 46s |              24m 04s | Verification took 22m 17s. STP15 and 19 accounted for 779s combined.                                                                  |
| [Transport](https://github.com/pikax/verter/actions/runs/48878589871/job/150323296258)    |             16m 04s |              23m 21s | Cargo spent 6m 10s building. The nine tests ran in 2.05s.                                                                             |
| [Providers](https://github.com/pikax/verter/actions/runs/48878589871/job/150314250736)    |                 46s |              19m 53s | The serial step took 18m 09s. Its 985 timing rows totalled 265.4s, including two explicit ignores.                                    |
| Rust core                                                                                 |              9m 57s |              15m 43s | Four JUnit reports contained 31,863 unique binary and test-name pairs, no failures or skips. The slowest shard spent 199s in nextest. |

Projection 1 started 160s later than projection 2. Cutting only the first job could have saved at most 123s. Cutting both could have saved at most **166s**, holding all other start times and durations fixed. The remaining aggregation and workflow overhead still applies. These timestamp bounds describe the available margin. A full PR rerun is still needed to measure savings.

### What changed on the critical path

The projection verifiers used to introduce known defects in Rust files and rerun Cargo to check that specific tests failed. The five PR verifiers used fresh copies of the repository. STP21 edited and restored the checkout directly. All six now run only the original Rust suites. The [PR workflow](../../.github/workflows/ci.yml) keeps both complementary shards and the normal Rust cache settings.

| Verifier                                                       | Rust mutations removed | Extra integration runs removed | Cargo calls before | Cargo calls after |
| -------------------------------------------------------------- | ---------------------: | -----------------------------: | -----------------: | ----------------: |
| [STP15](../../tests/sfc-projection/STP15/protocol.mjs)         |                      5 |                              3 |                 10 |                 2 |
| [STP16](../../tests/sfc-projection/STP16/protocol.mjs)         |                      8 |                              0 |                 10 |                 2 |
| [STP17](../../tests/sfc-projection/STP17/protocol.mjs)         |                      5 |                              5 |                 12 |                 2 |
| [STP18](../../tests/sfc-projection/STP18/protocol.mjs)         |                      7 |                              6 |                 15 |                 2 |
| [STP19](../../tests/sfc-projection/STP19/protocol.mjs)         |                      5 |                              3 |                 10 |                 2 |
| **Full PR, affected verifiers**                                |                 **30** |                         **17** |             **57** |            **10** |
| [STP21, manual](../../tests/sfc-projection/STP21/protocol.mjs) |                      6 |                              0 |                  7 |                 1 |

Each mutation triggered one library invocation. Some also triggered an integration invocation. STP15–19 each retain the library and integration checks. STP21 retains its library check. The nine STP19 TypeScript rewrites still compare the original and changed diagnostics on both engines. They copy only the probe inputs and their sibling contract, with links to installed dependencies.

**Trade-off.** A passing run no longer demonstrates that the Rust tests catch each deliberately planted defect. The ordinary assertions still run on the submitted code. No mutation jobs were moved to nightly.

A local replay used the Rust test names in the baseline JUnit reports and recorded Cargo invocations and writes to Rust files. Across all six verifiers it counted 64 invocations and 72 writes including restores before editing, then 11 invocations and zero writes. Every verifier rejected failed Cargo output and passing output missing its required test names. The replay measured the harness behaviour independently of compilation speed.

All six live verifiers passed on Windows with both TypeScript engines. The Rust test mappings in all six matched the baseline. After building the two test binaries once, I recorded 11 successful Cargo calls against the same checkout. None recompiled a crate. A separate fixture test confirmed that the STP19 copy excludes unrelated files and cleans up after success and failure. The 20 focused tests also passed again after the removal.

### Repeated executions in compiler jobs

The [eight compiler workflow self-tests](../../scripts/compiler-ci-lane-selftest.mjs) read both workflow files, enumerate every group and simulate their commands. They receive no matrix-specific input. Each of four jobs ran all eight. The [PR](../../.github/workflows/ci.yml) and [nightly](../../.github/workflows/nightly.yml) workflows now run them once on [matrix index zero](https://docs.github.com/en/actions/reference/workflows-and-actions/contexts#strategy-context). That changes **32 executions to 8** each time the matrix runs, with all four real compilation groups still required. One copy took 124 ms in the sampled compiler job.

I kept the [isolated compiler library run](https://github.com/pikax/verter/actions/runs/48878589871/job/150314251411). Its 7,842 passing tests included 7,841 names found in core. A Linux-target Cargo feature comparison showed that the workspace also enables features such as `test-support` on `verter_semantic` and `soak-support` on `verter_retention`. Those can mask missing dependencies in an isolated build. The whole library ran in 7.62s and the job finished well before the critical path. Its one unmatched case was the 10,000-deep `nightly_scale` template test. The direct libtest invocation bypasses the nextest tier filter. Aligning that invocation with the tier policy deserves separate review.

## Test reductions

I used the [test-audit method](https://github.com/mblode/agent-skills/blob/main/skills/test-audit/SKILL.md) with a 20% target for the STP2, 3, 4 and 6 case-file verifiers and the STP6 packed-consumer spec. These four nodes use the same case-file runner and had separate positive wrappers. The budget was two percentage points overall and five per file for line and branch coverage. No focused test was skipped or failing at baseline.

| Scope                                                     | Before |  After |
| --------------------------------------------------------- | -----: | -----: |
| Focused tests                                             |     36 |     20 |
| All declarations in the two edited test files             |     83 |     67 |
| Lines in those two test files                             |  1,537 |  1,367 |
| Lines in the three measured verifier and protocol modules |  3,427 |  3,427 |
| Approximate repository declaration markers                | 41,979 | 41,963 |

The repository scan used 18,349 tracked paths and counted conventional Rust attributes, JS and TS test calls, Lua specs and Kotlin test annotations in first-party source directories. Vendor, fixture, golden and snapshot directories were excluded from declaration counts. Path-based source buckets before editing contained 1,683,838 test lines, 73,480 support lines, 70,018 fixture lines and 1,795,568 other lines including inline tests. This is a source inventory. Generated cases, features, ignored tests and repeated module mounts affect execution counts. The per-test review covered the 36 focused declarations.

### Decisions and surviving checks

| Original tests                                                                                                                      | Decision      | Surviving proof                                                                                                                                                                                                                                                    |
| ----------------------------------------------------------------------------------------------------------------------------------- | ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Four `products name every mandatory case…` wrappers in [verify-node.test.mjs](../../scripts/sfc-projection/verify-node.test.mjs)    | Delete 4      | Each node's `verify: all mandatory cases run on each admitted engine` invokes [the CLI dispatcher](../../scripts/sfc-projection/verify-node.mjs), which propagates the same validator's errors for specialization, inference, dialect or packed-consumer evidence. |
| Four `node manifest is schema-valid…` wrappers                                                                                      | Consolidate 4 | Each live verifier checks the sorted raw case IDs before the summary deduplicates them. Extra, missing and repeated rows fail.                                                                                                                                     |
| STP3 and STP4 `--require-all does not demand STP1 cases`                                                                            | Consolidate 2 | Each live verifier checks exact selection and excludes STP1. Both modes use the same selection and mandatory-case loop. Keep the STP6 product-only run because it exercises a distinct resolution branch.                                                          |
| Products, public declarations, shipped maps and hidden metadata in [packed.spec.ts](../../tests/sfc-projection/STP6/packed.spec.ts) | Delete 4      | `STP6 static protocol covers every mandatory case` runs all four sets of checks on the same files via [evaluateStp6Static](../../tests/sfc-projection/STP6/protocol.mjs).                                                                                          |
| Virtual imports and virtual declaration-map sources                                                                                 | Consolidate 2 | Keep all three import forms and all three map failure categories as rows. Match each rejection code. The independent ESM specifier test still rejects extensionless paths.                                                                                         |

The other verifier cases retain the two-engine runs and per-file check counts, Foo syntax controls, topology mutations, and nine checks of the specific fixtures that distinguish a correct rejection from an unrelated diagnostic. The four packed tests cover the published package, ESM extensions, import forms and map sources. Eight validators became private after their last external test callers disappeared. The CLI and protocol still call them. No shipped code changed.

### Validation

The [coverage comparison](https://github.com/mblode/agent-skills/blob/main/skills/test-audit/references/coverage.md) used the same Node and c8 selection before, after the packed changes and after both batches. All 36, 30 and 20 selected cases passed respectively. Coverage here measures the verifier and test support exercised by this selection.

| File                       | Covered lines before and after | Branches before | Branches after |
| -------------------------- | -----------------------------: | --------------: | -------------: |
| `verify-node.mjs`          |                  1,383 / 2,641 |       202 / 449 |      201 / 448 |
| `node-mandatory-cases.mjs` |                      209 / 209 |           1 / 1 |          1 / 1 |
| `STP6/protocol.mjs`        |                      408 / 577 |        67 / 115 |       67 / 115 |
| **Total**                  |     **2,000 / 3,427 (58.36%)** |      **47.78%** |     **47.69%** |

The same 88 of 119 functions ran. In `assertFooSyntaxControl`, the success return went from three executions to two and the rejection return stayed at two. V8 combined the adjacent equal-count ranges. Both outcomes remain covered. Local instrumented wall times were 71.63s before and 64.58s after, with other builds running. A separate intermediate run took 73.08s. The CI measurements above are the better guide to how little time the declarations themselves cost.

- Removing virtual-path detection in a temporary copy left all ten old packed cases green. The new map-source row failed because the validator returned `missing-authored-source` instead of `virtual-map-source`. Restoring the validator passed all four cases.
- Duplicating the STP2 concrete-instance row and removing the constructor compatibility product separately failed the surviving verifier for the expected reasons. The restored fixture passed.
- A wider selection of 55 verifier and packed cases passed, including the 20 focused tests. Independent reviews of the test consolidations found no lost contract. The Rust mutation removal is a separate reduction in protection described above.
- All 74 CI selection, change corpus, aggregate and compiler workflow tests passed. Expanding each matrix locally showed four copies of the self-tests before editing and one after. All four compilation groups remained selected in both files.
- No shipped code changed. The coverage table measures the focused test consolidations only. It does not measure fault detection by the deleted Rust mutations.

Run the focused selection from the repository root with Node 26. The coverage run used c8 11 with JSON and JSON summary reporters and a separate output directory per run. Its includes were the three modules in the table and its exclusion was `**/node_modules/**`, so files under `tests/` were measurable.

```sh
node --test '--test-name-pattern=^STP(2|3|4|6)\b' scripts/sfc-projection/verify-node.test.mjs tests/sfc-projection/STP6/packed.spec.ts
node --test '--test-name-pattern=^STP1[5-9] verify:|^STP19 copies' scripts/sfc-projection/verify-node.test.mjs
node scripts/sfc-projection/verify-node.mjs --node STP21 --engine all --require-all --json
node --test scripts/ci-impact.test.mjs scripts/check-ci-aggregate.test.mjs scripts/ci-change-corpus.test.mjs scripts/compiler-ci-lane-selftest.mjs
```

## Results on the first draft run

The [first attempt on #1284](https://github.com/pikax/verter/actions/runs/48951925106/attempts/1) took 25m 51s, down 37s. The two projection jobs used **34m 55s less combined runner time**. The first attempt failed during JetBrains setup when Maven Central returned HTTP 429 for the Kotlin Gradle plugin BOM. The [failed-job retry](https://github.com/pikax/verter/actions/runs/48951925106/attempts/2) passed without a code change. The retry is excluded from all elapsed times below.

| Job                  | Previous duration | Draft duration | Draft finish after trigger |
| -------------------- | ----------------: | -------------: | -------------------------: |
| Projection 1         |           22m 41s |         4m 15s |                     4m 52s |
| Projection 2         |           23m 18s |         6m 49s |                     7m 26s |
| Rust test build      |            9m 08s |        17m 23s |                    18m 00s |
| Last Rust core shard |            5m 46s |         5m 59s |                    24m 02s |
| Providers            |           19m 07s |        24m 00s |                    24m 37s |
| Transport            |            7m 17s |         7m 02s |                    25m 31s |

Transport started 145s later than before. The WASM build started 248s later and took 103s less time to run. The Rust archive build recorded 365 cache misses and no hits. Its four consumers started 486s later. This run measures the improvement within projection more clearly than the change in overall elapsed time.

## Vue compiler test reduction

The second audit targeted a 20% reduction in a group of 457 compiler tests. **281 remain, down 176 (38.5%).** This reduces test registrations and repeated setup. Both renderers still run, and these small tests account for little of the elapsed time in CI.

| Group                                                                                                  | Net reduction | What remains                                                                                                                                                                                                                                                                                                                                                     |
| ------------------------------------------------------------------------------------------------------ | ------------: | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [Vapor fixtures](../../crates/verter_compiler/src/framework/vue/vapor/ported_tests.rs)                 |            96 | 93 pairs had identical test bodies. Each surviving test checks both the script-aware template pipeline and the framework renderer, including its legacy comparison. Three repeated inputs now each render once per path for both sets of assertions. Separate tests retain differing template-ref, component, navigation, golden and conditional-flag contracts. |
| Comment processing in both VDOM implementations                                                        |            12 | Each comment is processed once for the edit spans, helper import where applicable, and final string. Empty and disabled comments retain separate controls.                                                                                                                                                                                                       |
| [Shared directive helpers](../../crates/verter_compiler/src/template/code_gen/shared/helpers_tests.rs) |            19 | Six distinct loop expressions retain the exact parameters and iterable under `parses_v_for_parameters_and_iterables`. The two `shared_extract_directive_value` cases already check the same property spans, input and expected values.                                                                                                                           |
| Test-only formatters                                                                                   |            15 | The six tests per copy of `format_directive_entry` and three for `format_render_effect` only exercised independent implementations compiled under `cfg(test)`. Both helpers are gone. Real output checks include `custom_directive_with_arg_and_modifiers`, `vshow_plus_vmodel_combined` and `a_bound_class_records_a_render_effect`.                            |
| Conditional and loop scope endings                                                                     |            12 | Each renderer checks the three conditional endings and both keyed states in development and production. The old static-string case repeated the unkeyed development assertion.                                                                                                                                                                                   |
| Text classification and object keys                                                                    |            22 | Each implementation still checks all seven text inputs or eleven key spellings. Identical examples across different implementations stay in both.                                                                                                                                                                                                                |

The same instrumented `verter_compiler` library selection passed at 457, 334 and 281 tests. The selection covered both Vapor test modules, both VDOM comment, directive, props and text test modules, the shared helpers and Vue syntax. Rust's LLVM export reported identical covered regions in all 97 files with coverage outside the edited test code, after aligning line offsets and excluding the removed test-only helpers. No branch counters were available. A separate comparison matched every original paired Vapor input and assertion to its surviving test. The changes removed 2,368 net lines from compiler tests and their support. They change no shipped code.

The wider library run passed 7,665 tests with five existing ignores and one nightly-scale test filtered out. Both live flow matrices keep all provider sizes. Their assertions check exact diagnostics at the authored locations, a different property from the compiler's native operation counts.

## CI changes after the test reduction

The next comparison uses the 25m 51s first draft attempt. Queue delays, cache hits, and runner speed varied considerably between the first two samples. Compare step times as well as end-to-end time.

- **WASM delivery.** The artifact was ready after 13m 50s. The JavaScript boundary tests took another 258s in the same job. They now compile their own test modules in parallel, under the same change filter. CI Required waits for both jobs. The three consumers still wait for the fixture and package checks.
- **Rust configuration checks.** The feature-specific Clippy steps and the instrumented wasm32 check move to the host Clippy job, which has the same trigger. The release and shipped-configuration checks can proceed independently.
- **Shared archive.** The test build omits debug line tables for the four core test consumers. The local profile, assertions and overflow checks stay unchanged. CI backtraces from these binaries may provide fewer source locations.
- **Provider tests.** The Svelte selector only needs the `main` integration target. The earlier command also compiled the session unit-test and allocator binaries, which ran no matching cases. The archive inventory now fails if a matching case appears in a different binary. All 134 Svelte cases matched the earlier CI inventory by name and passed locally against the real tsgo provider.

## Batching and CI selection

The [next full PR run](https://github.com/pikax/verter/actions/runs/48961307731) passed in **22m 29s**. Across four core shards, 15,772 of 31,687 cases took at most 10 ms each. They accounted for 108.4s of 2,306.7s of summed case time. These times overlap. The slowest shard spent 186s executing the suite and finished 91s before providers. Cutting small tests alone could not have moved the last required job in this run.

- **Compiler inputs.** The client compiler tests now run 78 unsupported inputs in 25 tables grouped by typed rejection. Each row uses fresh compilation state and a failure label. LLVM coverage for the client suite showed identical covered and uncovered regions in all 580 files outside the client test modules. The export had no branch counters. The wider compiler library passed 7,612 tests with the same five ignores and one nightly exclusion.
- **Carrier checks.** Three policies used to traverse the source tree separately. One test now reads each file once. It looks for the exact identifier text before stripping comments, strings and test modules. Stripping can only blank text. Each policy still applies its own path exceptions and identifier boundaries. The six previous checks took 32.78s in local serial libtest. Their five successors took 1.58s on the same machine, including the scanner controls.
- **Provider builds.** The [provider job](https://github.com/pikax/verter/actions/runs/48961307731/job/150591084646) started 278s after the trigger. Cargo reported 698s of build preparation and libtest reported 272s executing tests. The compiler cache saw zero requests. The provider runner now uses the cache wrapper and limits the LSP and type-runtime selectors to the owning library or integration target. The archive verifies the binary identity. Package-level tests and independent feature resolution stay intact. The nightly scale build can populate the same cache namespace on the default branch. The CI test builds sharing that namespace omit debug line tables, which can reduce failure detail.
- **Scheduling.** The release check and shipped-configuration check use independent profiles. The shipped contract still runs after its workspace check. The transport executable builds in parallel with both bindings. The comparison job runs the exact list from that executable and requires every listed test to pass, with a separate minimum of nine.
- **Test-only changes.** Replaying the classifier on the 100 first-parent commits through [5930e5b11a](https://github.com/pikax/verter/commit/5930e5b11a) reduced the native and WASM artifact selections by six each. The same 95 changes selected Rust and the same 92 selected providers. A compiler integration case alone selected five gates instead of 18. This replay measures selection, not elapsed time. The workflow edits on this PR deliberately select every gate.

### Suggested review prompt for the testing guide

> Before adding a positive wrapper, identify the closest end-to-end check and the defect that would escape it. Extend the existing check when setup, action and owner match. Keep independent negative controls and platform paths. When a PR adds over 400 net test lines, explain the new coverage or consolidate overlapping cases. Keep the line count advisory.
