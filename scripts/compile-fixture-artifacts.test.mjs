import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  fixtureBuildArgs,
  fixtureArchiveArgs,
  stageFixtureArtifacts,
} from "./compile-fixture-artifacts.mjs";

test("archive-only options never reach the build/list phase", () => {
  const options = [
    "--workspace",
    "--strip-symbols",
    "--archive-file",
    "tests.tar.zst",
    "--timings",
  ];
  const strip = ["--config", 'profile.test.strip="symbols"'];
  assert.deepEqual(fixtureBuildArgs(options), ["--workspace", ...strip, "--timings"]);
  assert.deepEqual(fixtureArchiveArgs(options), [
    "--workspace",
    ...strip,
    "--archive-file",
    "tests.tar.zst",
  ]);
  assert.deepEqual(fixtureArchiveArgs(["--workspace"]), ["--workspace"]);
  for (const archiveArgs of [
    ["--archive-file", "bundle.tar.zst", "--archive-format", "tar-zst", "--zstd-level", "3"],
    ["--archive-file=bundle.tar.zst", "--archive-format=tar-zst", "--zstd-level=3"],
  ]) {
    assert.deepEqual(
      fixtureBuildArgs(["-p", "verter_semantic", ...archiveArgs, "--test", "main", "--timings"]),
      ["-p", "verter_semantic", "--test", "main", "--timings"],
    );
  }
});

for (const format of ["rmeta", "rlib", "both"]) {
  test(`fixture ${format} uses Cargo's current artifacts and relocates with the test`, () => {
    const root = mkdtempSync(join(tmpdir(), "fixture-artifacts-"));
    try {
      const deps = join(root, "debug", "deps");
      mkdirSync(deps, { recursive: true });
      const src = join(root, "src");
      mkdirSync(join(src, "type_info"), { recursive: true });
      writeFileSync(join(src, "type_info", "core.rs"), "sealed gateway source");
      writeFileSync(join(src, "convert.rs"), "allocator source");
      writeFileSync(join(deps, "libverter_semantic-stale.rmeta"), "stale");
      const names = [
        "verter_semantic",
        "verter_session_query",
        "verter_macro_dto",
        "oxc_allocator",
      ];
      const extension = format === "rlib" ? "rlib" : "rmeta";
      const artifacts = names.map((name) => {
        const metadata = join(deps, `lib${name}-current.${extension}`);
        writeFileSync(metadata, name);
        const filenames = [metadata];
        if (format === "both") {
          const library = join(deps, `lib${name}-current.rlib`);
          writeFileSync(library, "metadata plus object code");
          filenames.unshift(library);
        }
        return {
          reason: "compiler-artifact",
          target: { name, kind: ["lib"], src_path: join(src, "lib.rs") },
          filenames,
          executable: null,
        };
      });
      // A sibling left by an earlier build is not part of this Cargo stream.
      if (format === "rlib") {
        writeFileSync(join(deps, "libverter_semantic-current.rmeta"), "stale sibling");
      }
      const macro = join(deps, "libfixture_macro-current.dll");
      writeFileSync(macro, "proc macro library");
      artifacts.push({
        reason: "compiler-artifact",
        target: { name: "fixture_macro", kind: ["proc-macro"], src_path: join(src, "lib.rs") },
        filenames: [macro],
        executable: null,
      });
      const binary = join(deps, "main-current");
      writeFileSync(binary, "test before rebuild");
      artifacts.push({
        reason: "compiler-artifact",
        target: {
          name: "main",
          kind: ["test"],
          src_path: "/repo/crates/verter_semantic/tests/main.rs",
        },
        filenames: [binary],
        executable: binary,
      });
      artifacts.push({ "rust-build-meta": { "target-directory": root } });
      // The unrelated package shares the allocator's target name. Only its
      // Cargo package ID distinguishes it from the transitive dependency.
      for (const artifact of artifacts) {
        if (artifact.target) artifact.package_id = artifact.target.name;
      }
      const unrelated = join(deps, "liboxc_allocator-unrelated.rmeta");
      writeFileSync(unrelated, "outside the fixture closure");
      const allocator = artifacts.find((artifact) => artifact.package_id === "oxc_allocator");
      const other = join(root, "unrelated");
      mkdirSync(other);
      writeFileSync(join(other, "convert.rs"), "wrong version");
      artifacts.splice(artifacts.indexOf(allocator), 0, {
        ...allocator,
        package_id: "unrelated",
        target: { ...allocator.target, src_path: join(other, "lib.rs") },
        filenames: [unrelated],
      });
      const nodes = [
        { id: "verter_semantic", dependencies: ["verter_session_query"] },
        { id: "verter_session_query", dependencies: ["oxc_allocator"] },
        { id: "oxc_allocator", dependencies: ["fixture_macro"] },
        { id: "fixture_macro", dependencies: [] },
        { id: "verter_macro_dto", dependencies: [] },
        { id: "unrelated", dependencies: [] },
      ];
      const bundle = stageFixtureArtifacts(artifacts, nodes);
      assert.throws(() => readFileSync(join(bundle, "liboxc_allocator-unrelated.rmeta")), /ENOENT/);
      assert.equal(readFileSync(join(bundle, "allocator-convert.rs"), "utf8"), "allocator source");
      assert.throws(
        () =>
          stageFixtureArtifacts(
            artifacts,
            nodes.filter(({ id }) => id !== "fixture_macro"),
          ),
        /fixture_macro/,
      );
      assert.equal(bundle, join(root, "compile-fixtures"));
      const manifest = JSON.parse(readFileSync(join(bundle, "manifest.json"), "utf8"));
      assert.deepEqual(manifest.tests, ["debug/deps/main-current"]);
      assert.equal(
        manifest.test_digests[manifest.tests[0]],
        createHash("sha256").update("test before rebuild").digest("hex"),
      );
      assert.equal(manifest.externs.verter_semantic, `libverter_semantic-current.${extension}`);
      assert.deepEqual(manifest.artifacts[manifest.externs.verter_semantic], {
        sha256: createHash("sha256").update("verter_semantic").digest("hex"),
        build_path: `debug/deps/libverter_semantic-current.${extension}`,
      });
      assert.equal(
        readFileSync(join(bundle, manifest.externs.verter_semantic), "utf8"),
        "verter_semantic",
      );
      assert.throws(() => readFileSync(join(bundle, "libverter_semantic-stale.rmeta")), /ENOENT/);
      if (format === "rlib") {
        assert.throws(
          () => readFileSync(join(bundle, "libverter_semantic-current.rmeta")),
          /ENOENT/,
        );
      }
      assert.equal(
        readFileSync(join(bundle, `liboxc_allocator-current.${extension}`), "utf8"),
        "oxc_allocator",
      );
      assert.equal(
        readFileSync(join(bundle, "libfixture_macro-current.dll"), "utf8"),
        "proc macro library",
      );
      assert.equal(
        readFileSync(join(bundle, manifest.sources["src/type_info/core.rs"]), "utf8"),
        "sealed gateway source",
      );
      writeFileSync(binary, "test after rebuild");
      stageFixtureArtifacts(artifacts);
      const rebuilt = JSON.parse(readFileSync(join(bundle, "manifest.json"), "utf8"));
      assert.deepEqual(rebuilt.tests, manifest.tests);
      assert.notEqual(
        rebuilt.test_digests[rebuilt.tests[0]],
        manifest.test_digests[manifest.tests[0]],
      );
      assert.throws(() => stageFixtureArtifacts(artifacts.slice(1)), /verter_semantic/);
      rmSync(join(deps, `liboxc_allocator-current.${extension}`));
      assert.throws(
        () => stageFixtureArtifacts(artifacts),
        /missing compiler artifact:.*liboxc_allocator/,
      );
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}

test("a missing Cargo executable remains a setup failure", () => {
  const root = mkdtempSync(join(tmpdir(), "fixture-missing-cargo-"));
  try {
    const result = spawnSync(
      process.execPath,
      [fileURLToPath(new URL("./compile-fixture-artifacts.mjs", import.meta.url)), "prepare"],
      {
        cwd: root,
        env: { ...process.env, PATH: root },
        encoding: "utf8",
        timeout: 10000,
      },
    );
    assert.equal(result.error, undefined);
    assert.equal(result.status, 127, result.stderr);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
