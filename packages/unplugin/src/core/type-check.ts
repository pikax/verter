import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { locatedError, type LocatedProblem } from "./diagnostics";
import type { TypeCheckOptions } from "./types";

/** What a finished run of the checker's process left behind. */
export interface CheckerRun {
  /** `null` when a signal ended the process. */
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

/** `file(line,column): error CODE: text`; the position is left out when the checker has none. */
const DIAGNOSTIC = /^(?:(.+?)(?:\((\d+),(\d+)\))?: )?(error|warning) ((?:TS|VTER)\d+): (.*)$/;

/** The errors in the checker's output, each with the lines that continue it. */
export function checkerProblems(stdout: string): LocatedProblem[] {
  const problems: Array<LocatedProblem & { severity: string }> = [];
  for (const line of stdout.split(/\r?\n/)) {
    const [, file, row, column, severity, code, message] = DIAGNOSTIC.exec(line) ?? [];
    if (code !== undefined) {
      const loc = file && row ? { file, line: Number(row), column: Number(column) - 1 } : undefined;
      problems.push({ severity, file, loc, code, message: `${code}: ${message}` });
    } else if (line.trim() !== "" && problems.length > 0) {
      const last = problems[problems.length - 1];
      problems[problems.length - 1] = { ...last, message: `${last.message}\n${line}` };
    }
  }
  return problems.filter((problem) => problem.severity === "error");
}

/**
 * The error a checker run stops the build with; `null` only for a run that
 * finished, checked at least one component and reported no error.
 */
export function checkerFailure(tsconfig: string, run: CheckerRun): Error | null {
  const problems = checkerProblems(run.stdout);
  if (problems.length > 0) return locatedError(problems);
  if (run.status !== 0) {
    const output = `${run.stderr}\n${run.stdout}`.trim();
    const end = run.status === null ? "was stopped" : `ended with exit code ${run.status}`;
    return new Error(`[verter] type checking ${tsconfig} ${end}:\n${output}`);
  }
  const checked = /checking (\d+) \.vue file/.exec(run.stderr);
  if (checked === null || checked[1] === "0") {
    return new Error(
      `[verter] type checking ${tsconfig} covered no component: name the tsconfig whose "include" ` +
        `covers the .vue files with "typeCheck: { tsconfig }"`,
    );
  }
  return null;
}

/** Check the project at `root` with `verter-tsc`. Rejects with the first error's place as `loc`. */
export async function checkTypes(root: string, options: TypeCheckOptions): Promise<void> {
  const tsconfig = resolve(root, options.tsconfig ?? "tsconfig.json");
  if (!existsSync(tsconfig)) {
    throw new Error(`[verter] "typeCheck" needs a tsconfig, and ${tsconfig} does not exist`);
  }
  const run = await runNode([checkerLauncher(root), "-p", tsconfig], root);
  const failure = checkerFailure(tsconfig, run);
  if (failure) throw failure;
}

/** The launcher of the `verter-tsc` package installed for the project, or for this package. */
function checkerLauncher(root: string): string {
  const directory = installedPackage(root, "verter-tsc");
  if (directory !== null) return join(directory, "bin/run.js");
  throw new Error(
    `[verter] "typeCheck" needs the "verter-tsc" package, which is not installed for ${root}`,
  );
}

/** The directory of a package installed for the project, or for this package. */
export function installedPackage(root: string, name: string): string | null {
  for (const from of [join(resolve(root), "package.json"), import.meta.url]) {
    try {
      return dirname(createRequire(from).resolve(`${name}/package.json`));
    } catch {
      // Not installed there.
    }
  }
  return null;
}

/** Runs a script of an installed package in a process of its own. */
export function runNode(args: readonly string[], cwd: string): Promise<CheckerRun> {
  return new Promise((done, fail) => {
    const child = spawn(process.execPath, args, { cwd, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8").on("data", (text: string) => (stdout += text));
    child.stderr.setEncoding("utf8").on("data", (text: string) => (stderr += text));
    child.once("error", fail);
    child.once("close", (status) => done({ status, stdout, stderr }));
  });
}
