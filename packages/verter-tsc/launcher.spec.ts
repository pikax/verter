import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, expect, it } from "vitest";

let directory: string;

beforeEach(() => {
  directory = mkdtempSync(join(tmpdir(), "verter-tsc-launcher-"));
});

afterEach(() => {
  rmSync(directory, { recursive: true, force: true });
});

// A package manager puts the launcher itself on PATH, under the binary's name.
it("names the missing platform package instead of starting itself again", () => {
  const launcher = join(directory, "bin", "run.js");
  mkdirSync(join(directory, "bin"));
  copyFileSync(new URL("./bin/run.js", import.meta.url), launcher);
  const onPath = join(directory, "path");
  mkdirSync(onPath);
  // Ends the second time, so that a launcher that goes on is a failure and not a hang.
  const shim = `#!/bin/sh
[ -z "$SHIM_STARTED" ] || exit 7
SHIM_STARTED=1 exec "${process.execPath}" "${launcher}" "$@"
`;
  writeFileSync(join(onPath, "verter-tsc"), shim, { mode: 0o755 });

  const { status, stderr } = spawnSync(process.execPath, [launcher, "--version"], {
    encoding: "utf8",
    // Node does not start on Windows without `SystemRoot`.
    env: {
      SystemRoot: process.env.SystemRoot,
      PATH: onPath,
      CARGO_TARGET_DIR: join(directory, "target"),
    },
  });

  expect(stderr).toMatch(/no binary for this platform: the package '@verter\/tsc-.+' is not/);
  expect(status).toBe(1);
});
