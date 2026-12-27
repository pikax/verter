import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import type { VerterHost } from "@verter/native";
import { locatedError } from "./diagnostics";
import { installedPackage, runNode } from "./type-check";
import type { DeclarationOptions } from "./types";

/** The comment that carries the source map in the host's declaration text. */
const INLINE_MAP = "//# sourceMappingURL=";

/**
 * The declaration text of one component. Rejects a component the host cannot
 * declare: a package without the declaration would type-check as `any`.
 */
export function componentDeclaration(host: VerterHost, file: string): string {
  const { value, error } = host.getPublicApi(file, "declaration");
  if (value === null) {
    const reason = error ? describe(error) : "the compiler has no declaration for it";
    throw locatedError([{ file, message: `cannot write a declaration file: ${reason}` }]);
  }
  // The map names the source by its path on this machine; it is not published.
  const map = value.code.lastIndexOf(INLINE_MAP);
  return map === -1 ? value.code : value.code.slice(0, map);
}

function describe(error: { detailCode: string; declarationShapeReason?: string | null }): string {
  const { detailCode, declarationShapeReason } = error;
  return declarationShapeReason ? `${detailCode} (${declarationShapeReason})` : detailCode;
}

/** `dir/Field.vue` gives `dir/Field.d.vue.ts`, what TypeScript looks up for an import of the file. */
export function declarationName(file: string): string {
  const dot = file.lastIndexOf(".");
  return `${file.slice(0, dot)}.d${file.slice(dot)}.ts`;
}

/** The deepest directory that holds every file; paths use `/`. */
export function commonDirectory(files: readonly string[]): string {
  const [first = [], ...others] = files.map((file) => file.split("/").slice(0, -1));
  let depth = first.length;
  for (const other of others) {
    let shared = 0;
    while (shared < depth && other[shared] === first[shared]) shared += 1;
    depth = shared;
  }
  return first.slice(0, depth).join("/");
}

/** Whether `tsc` writes a declaration file for the module `file`, which is no part of another. */
export function isDeclaredByTsc(file: string): boolean {
  return /^[^?]+\.[cm]?tsx?$/.test(file) && !/\.d\.[cm]?ts$/.test(file);
}

/**
 * The directory whose layout the declarations of the components keep: the
 * `rootDir` of the tsconfig `tsc` declares the `.ts` files with, as TypeScript
 * itself reads it. A declaration imports the ones of `tsc` by relative paths, so
 * a tsconfig that states none stops the build. Without a tsconfig and a `.ts`
 * file among `sources` there is nothing to agree with, and it is the deepest
 * directory that holds them all.
 */
export async function declarationRoot(
  root: string,
  options: DeclarationOptions,
  sources: readonly string[],
): Promise<string> {
  const tsconfig = resolve(root, options.tsconfig ?? "tsconfig.json");
  const exists = existsSync(tsconfig);
  if (options.tsconfig === undefined && !exists && !sources.some(isDeclaredByTsc)) {
    return commonDirectory(sources);
  }
  const remedy =
    "state it there, or name the tsconfig tsc writes your declarations with, " +
    'as in declarations: { tsconfig: "tsconfig.build.json" }';
  const missing = `[verter] "declarations" needs "rootDir" in ${tsconfig}`;
  if (!exists) throw new Error(`${missing}, which does not exist: ${remedy}`);
  const typescript = installedPackage(root, "typescript");
  if (typescript === null) {
    throw new Error(`[verter] "declarations" reads ${tsconfig} with TypeScript: install it`);
  }

  const tsc = join(typescript, "bin/tsc");
  const { status, stdout, stderr } = await runNode([tsc, "-p", tsconfig, "--showConfig"], root);
  if (status !== 0) {
    const output = `${stderr}${stdout}`.trim();
    throw new Error(`${missing}, which tsc cannot read: ${remedy}\n${output}`);
  }
  const { rootDir } =
    (JSON.parse(stdout) as { compilerOptions?: { rootDir?: string } }).compilerOptions ?? {};
  if (rootDir === undefined) throw new Error(`${missing}: ${remedy}`);
  return resolve(dirname(tsconfig), rootDir);
}
