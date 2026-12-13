import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, isAbsolute, join, relative } from "node:path";
import { pathToFileURL } from "node:url";

const EXTERNS = ["verter_semantic", "verter_session_query", "verter_macro_dto"];

// Passing CARGO_PROFILE_TEST_STRIP through the environment changes sccache
// keys even for dependencies whose rustc arguments stay identical. Give
// both nextest invocations the same Cargo option so the archive stays fresh.
function profileArgs(args) {
  return args.flatMap((arg) =>
    arg === "--strip-symbols" ? ["--config", 'profile.test.strip="symbols"'] : [arg],
  );
}

export function fixtureArchiveArgs(args) {
  return profileArgs(args.filter((arg) => arg !== "--timings"));
}

export function fixtureBuildArgs(args) {
  const buildArgs = [];
  for (let index = 0; index < args.length; index++) {
    const [option] = args[index].split("=", 1);
    if (["--archive-file", "--archive-format", "--zstd-level"].includes(option)) {
      if (args[index] === option) index++;
    } else buildArgs.push(args[index]);
  }
  return profileArgs(buildArgs);
}

function fileDigest(path) {
  return createHash("sha256").update(readFileSync(path)).digest("hex");
}

// The semantic fixtures invoke rustc with just EXTERNS as roots. Keep every
// reachable Cargo package (including build, dev and proc-macro dependencies).
// A package ID distinguishes versions and sources with the same crate name.
function fixturePackages(artifacts, nodes) {
  const edges = new Map(nodes.map(({ id, dependencies }) => [id, dependencies]));
  const pending = artifacts
    .filter(({ target }) => EXTERNS.includes(target.name))
    .map(({ package_id }) => package_id);
  const selected = new Set();
  while (pending.length) {
    const id = pending.pop();
    if (selected.has(id)) continue;
    const dependencies = edges.get(id);
    if (!dependencies) throw new Error(`missing fixture dependency graph node: ${id}`);
    selected.add(id);
    pending.push(...dependencies);
  }
  return selected;
}

// Select from Cargo's fresh artifact stream, never from a target-directory glob:
// shared caches can hold several incompatible revisions and feature sets.
export function stageFixtureArtifacts(messages, nodes) {
  const artifacts = messages.filter((message) => message.reason === "compiler-artifact");
  const tests = artifacts.filter(
    (artifact) =>
      artifact.executable &&
      artifact.target.kind.includes("test") &&
      artifact.target.src_path
        .replaceAll("\\", "/")
        .endsWith("/crates/verter_semantic/tests/main.rs"),
  );
  if (tests.length === 0) return null;
  const targetDir = messages.find((message) => message["rust-build-meta"])?.["rust-build-meta"][
    "target-directory"
  ];
  if (!targetDir) throw new Error("missing nextest target-directory metadata");
  const deps = dirname(tests[0].executable);
  const relativeDeps = relative(targetDir, deps);
  if (relativeDeps.startsWith("..") || isAbsolute(relativeDeps)) {
    throw new Error("compile fixture dependencies must be inside the Cargo target directory");
  }
  if (basename(deps) !== "deps" || tests.some((test) => dirname(test.executable) !== deps)) {
    throw new Error("compile fixtures require one Cargo dependency directory");
  }
  const packages = nodes && fixturePackages(artifacts, nodes);
  const selected = packages
    ? artifacts.filter((artifact) => packages.has(artifact.package_id))
    : artifacts;
  const files = new Map();
  const externs = {};
  const sources = {};
  for (const artifact of selected) {
    for (const filename of artifact.filenames) {
      // An rlib carries metadata too. Prefer standalone metadata only when
      // Cargo reports it, never an assumed (possibly stale) sibling.
      if (
        filename.endsWith(".rlib") &&
        artifact.filenames.includes(filename.replace(/\.rlib$/, ".rmeta"))
      )
        continue;
      const metadata = filename;
      const procMacro =
        artifact.target.kind.includes("proc-macro") && /\.(dll|so|dylib)$/.test(metadata);
      if (!/\.(rmeta|rlib)$/.test(metadata) && !procMacro) continue;
      if (!existsSync(metadata)) throw new Error(`missing compiler artifact: ${metadata}`);
      const name = basename(metadata);
      if (files.has(name) && files.get(name) !== metadata) {
        throw new Error(`ambiguous compiler artifact: ${name}`);
      }
      files.set(name, metadata);
      if (EXTERNS.includes(artifact.target.name) && dirname(metadata) === deps) {
        if (externs[artifact.target.name] && externs[artifact.target.name] !== name) {
          throw new Error(`ambiguous fixture dependency: ${artifact.target.name}`);
        }
        externs[artifact.target.name] = name;
      }
    }
  }
  for (const name of EXTERNS) {
    if (!externs[name]) throw new Error(`missing fixture dependency: ${name}`);
  }
  for (const [crate, relative, diagnosticPath, bundledName] of [
    ["verter_semantic", "type_info/core.rs", "src/type_info/core.rs", "semantic-core.rs"],
    [
      "oxc_allocator",
      "convert.rs",
      "$CARGO/oxc_allocator-$VERSION/src/convert.rs",
      "allocator-convert.rs",
    ],
  ]) {
    const artifact = selected.find(
      (artifact) => artifact.target.name === crate && artifact.target.kind.includes("lib"),
    );
    if (!artifact) throw new Error(`missing fixture source owner: ${crate}`);
    const source = join(dirname(artifact.target.src_path), relative);
    if (!existsSync(source)) throw new Error(`missing fixture diagnostic source: ${source}`);
    files.set(bundledName, source);
    sources[diagnosticPath] = bundledName;
  }
  const bundle = join(targetDir, "compile-fixtures");
  const staging = `${bundle}.staging-${process.pid}`;
  // Both directories are fixed children of the target directory nextest named.
  rmSync(staging, { recursive: true, force: true });
  mkdirSync(staging, { recursive: true });
  try {
    for (const [name, source] of files) copyFileSync(source, join(staging, name));
    const testDigests = Object.fromEntries(
      tests.map((test) => [
        relative(targetDir, test.executable).replaceAll("\\", "/"),
        fileDigest(test.executable),
      ]),
    );
    const metadataArtifacts = Object.fromEntries(
      Object.values(externs).map((name) => [
        name,
        {
          sha256: fileDigest(join(staging, name)),
          build_path: relative(targetDir, files.get(name)).replaceAll("\\", "/"),
        },
      ]),
    );
    writeFileSync(
      join(staging, "manifest.json"),
      JSON.stringify({
        tests: tests.map((test) => relative(targetDir, test.executable).replaceAll("\\", "/")),
        test_digests: testDigests,
        artifacts: metadataArtifacts,
        externs,
        sources,
      }),
    );
    rmSync(bundle, { recursive: true, force: true });
    renameSync(staging, bundle);
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
  return bundle;
}

function runCargo(args, capture = false) {
  const result = spawnSync("cargo", args, {
    stdio: capture ? ["inherit", "pipe", "inherit"] : "inherit",
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    windowsHide: true,
  });
  if (result.error) throw Object.assign(result.error, { exitCode: 127 });
  if (result.signal || result.status !== 0) {
    throw Object.assign(new Error(`cargo ${args[0]} failed: ${result.signal ?? result.status}`), {
      exitCode: result.status ?? 1,
    });
  }
  return result.stdout;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const [mode, ...args] = process.argv.slice(2);
    if (mode !== "archive" && mode !== "prepare") {
      throw new Error(
        "usage: compile-fixture-artifacts.mjs archive|prepare [--strip-symbols] [nextest build options]",
      );
    }
    const buildArgs = fixtureBuildArgs(args);
    const output = runCargo(
      [
        "nextest",
        "list",
        "--list-type",
        "binaries-only",
        "--cargo-message-format",
        "json",
        "--message-format",
        "json",
        ...buildArgs,
      ],
      true,
    );
    let messages;
    try {
      messages = [JSON.parse(output)];
    } catch {
      messages = output
        .trim()
        .split(/\r?\n/)
        .map((line) => JSON.parse(line));
    }
    // A default workspace archive and Cargo metadata resolve the same feature
    // set. Custom selectors and features, and local prepare-only runs, keep
    // the complete artifact stream instead of inferring a different graph.
    const options = fixtureBuildArgs(
      args.filter((arg) => arg !== "--timings" && arg !== "--strip-symbols"),
    );
    const workspace = options.length === 1 && options[0] === "--workspace";
    const nodes =
      mode === "archive" && workspace
        ? JSON.parse(runCargo(["metadata", "--locked", "--format-version", "1"], true)).resolve
            .nodes
        : undefined;
    const bundle = stageFixtureArtifacts(messages, nodes);
    if (bundle) process.stderr.write(`Compile fixture metadata: ${bundle}\n`);
    // The list built the test universe. This second Cargo invocation checks
    // freshness and archives it without compiling another dependency graph.
    if (mode === "archive") runCargo(["nextest", "archive", ...fixtureArchiveArgs(args)]);
  } catch (error) {
    process.stderr.write(`${error.stack}\n`);
    process.exitCode = error.exitCode ?? 1;
  }
}
