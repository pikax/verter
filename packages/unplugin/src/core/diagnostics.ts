import type { HostDiagnosticsSnapshot } from "@verter/native";

/** A place in an authored file, as bundlers read it: 1-based line, 0-based UTF-16 column. */
export interface SourceLocation {
  readonly file: string;
  readonly line: number;
  readonly column: number;
}

/** One reason a file cannot be built. */
export interface BuildProblem {
  readonly message: string;
  /** UTF-16 offset into the authored file; absent when no place in it can be named. */
  readonly offset?: number;
  readonly code?: string;
}

/** A problem whose place is already worked out. */
export interface LocatedProblem {
  readonly message: string;
  readonly file?: string;
  readonly loc?: SourceLocation;
  readonly code?: string;
}

/** The error a hook throws; bundlers print `id` and `loc` with it. */
export interface BuildError extends Error {
  id?: string;
  loc?: SourceLocation;
  /** The compiler's own diagnostic code. */
  code?: string;
  cause?: unknown;
}

export function locationOf(file: string, source: string, offset: number): SourceLocation {
  const lines = source.slice(0, offset).split(/\r\n|\r|\n/);
  return { file, line: lines.length, column: lines[lines.length - 1].length };
}

/** The error that stops a build for `problems` of `file`. */
export function buildError(
  file: string,
  source: string,
  problems: readonly BuildProblem[],
  cause?: unknown,
): BuildError {
  return locatedError(
    problems.map(({ message, offset, code }) => ({
      message,
      code,
      file,
      loc: offset === undefined ? undefined : locationOf(file, source, offset),
    })),
    cause,
  );
}

/**
 * One error for every problem. The text names each as `file:line:column` with a
 * 1-based column, because not every bundler prints `loc`; `id`, `loc` and
 * `code` are those of the first problem with a place, else of the first.
 */
export function locatedError(problems: readonly LocatedProblem[], cause?: unknown): BuildError {
  const text = problems.map(({ message, file, loc }) => {
    if (loc) return `${loc.file}:${loc.line}:${loc.column + 1}: ${message}`;
    return file ? `${file}: ${message}` : message;
  });
  const error = new Error(`[verter] ${text.join("\n")}`) as BuildError;
  const { file, loc, code } = problems.find((problem) => problem.loc) ?? problems[0] ?? {};
  if (file) error.id = file;
  if (loc) error.loc = loc;
  if (code) error.code = code;
  if (cause !== undefined) error.cause = cause;
  return error;
}

/** The error-severity diagnostics of a compile, with the place each names. */
export function problemsOf(
  snapshot: HostDiagnosticsSnapshot | undefined,
  source: string,
): BuildProblem[] {
  const problems: BuildProblem[] = [];
  for (const diagnostic of snapshot?.diagnostics ?? []) {
    if (diagnostic.severity !== "error") continue;
    problems.push({
      message: diagnostic.message,
      code: diagnostic.code,
      offset: offsetOf(diagnostic, source),
    });
  }
  return problems;
}

/** The start of a diagnostic's span. A span over the whole file names no place in it. */
export function offsetOf(
  span: { spanStart?: number; spanEnd?: number; spanEncoding?: string },
  source: string,
): number | undefined {
  const { spanStart, spanEnd } = span;
  if (spanStart === undefined || span.spanEncoding !== "utf16.v1") return undefined;
  if (spanStart > source.length) return undefined;
  if (spanStart === 0 && (spanEnd ?? 0) >= source.length) return undefined;
  return spanStart;
}
