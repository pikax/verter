import { existsSync, readFileSync, realpathSync } from "node:fs";
import { isBuiltin } from "node:module";
import { dirname, join, resolve } from "node:path";
import { collectModuleSpecifiers, type VerterHost } from "@verter/native";
import { locatedError } from "./diagnostics";
import { installedPackage, runNode } from "./type-check";
import type { DeclarationOptions } from "./types";

/** The comment that carries the source map in the host's declaration text. */
const INLINE_MAP = "//# sourceMappingURL=";

/**
 * The declaration text of one component. Rejects a component the host cannot
 * declare, and one whose declaration imports what no user of the package has:
 * either would type-check as `any`.
 */
export function componentDeclaration(
  host: VerterHost,
  file: string,
  isPublished: (specifier: string) => boolean,
): string {
  const refuse = (reasons: readonly string[]) =>
    locatedError(
      reasons.map((reason) => ({ file, message: `cannot write a declaration file: ${reason}` })),
    );
  const { value, error } = host.getPublicApi(file, "declaration");
  if (value === null) {
    throw refuse([error ? describe(error) : "the compiler has no declaration for it"]);
  }
  const imported = collectModuleSpecifiers(value.code);
  if (imported === null) throw refuse(["the one the compiler has is not valid TypeScript"]);
  const missing = [...new Set(imported)].filter((specifier) => !isPublished(specifier));
  if (missing.length > 0) {
    throw refuse(
      missing.map(
        (specifier) =>
          `it would import "${specifier}", which a user of the package cannot resolve. ` +
          "Import a file of the package by its relative path, and list another package in " +
          '"dependencies" or "peerDependencies"',
      ),
    );
  }
  // The map names the source by its path on this machine; it is not published.
  const map = value.code.lastIndexOf(INLINE_MAP);
  return map === -1 ? value.code : value.code.slice(0, map);
}

interface Manifest {
  name?: string;
  private?: boolean;
  imports?: Record<string, unknown>;
  exports?: unknown;
  dependencies?: Record<string, string>;
  peerDependencies?: Record<string, string>;
  optionalDependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
}

/**
 * Whether an import still resolves in the package built from `root` once it is
 * installed: by its files and its package.json alone, without the aliases of a
 * bundler or a tsconfig. A private package is used in place, where its
 * development dependencies are installed too.
 */
export function publishedImports(root: string): (specifier: string) => boolean {
  const file = manifestOf(resolve(root));
  const manifest: Manifest = file === null ? {} : JSON.parse(readFileSync(file, "utf8"));
  const installed = Object.keys({
    ...manifest.dependencies,
    ...manifest.peerDependencies,
    ...manifest.optionalDependencies,
    ...(manifest.private ? manifest.devDependencies : undefined),
  });
  const own = exportsOf(manifest);
  return (specifier) => {
    if (isRelative(specifier) || isBuiltin(specifier)) return true;
    if (specifier.startsWith("#")) return isListed(manifest.imports ?? {}, specifier);
    const name = specifier.split("/", specifier.startsWith("@") ? 2 : 1).join("/");
    const types = `@types/${name.replace(/^@(.*)\//, "$1__")}`;
    if (name === manifest.name) return isListed(own, `.${specifier.slice(name.length)}`);
    return installed.includes(name) || installed.includes(types);
  };
}

/** The `exports` of a package.json by subpath; without any, a package has its entry alone. */
function exportsOf({ exports }: Manifest): Record<string, unknown> {
  const listed = typeof exports === "object" && exports !== null && !Array.isArray(exports);
  const isBySubpath = listed && Object.keys(exports).every((key) => key.startsWith("."));
  return isBySubpath ? (exports as Record<string, unknown>) : { ".": exports ?? "." };
}

/** Whether `entries` has a target for `specifier`: that of the key nearest to it, which can be `null`. */
function isListed(entries: Record<string, unknown>, specifier: string): boolean {
  const before = (key: string) => (key.includes("*") ? key.indexOf("*") : Infinity);
  const [nearest] = Object.keys(entries)
    .filter((key) => matches(key, specifier))
    .sort((a, b) => before(b) - before(a) || b.length - a.length);
  return nearest !== undefined && entries[nearest] !== null;
}

/** Whether `key` of a package.json's `imports` or `exports`, which can have one `*`, covers `specifier`. */
function matches(key: string, specifier: string): boolean {
  const [before, after] = key.split("*");
  if (after === undefined) return key === specifier;
  return (
    specifier.length >= key.length && specifier.startsWith(before) && specifier.endsWith(after)
  );
}

/** The package.json that `directory` belongs to. */
function manifestOf(directory: string): string | null {
  const file = join(directory, "package.json");
  if (existsSync(file)) return file;
  const above = dirname(directory);
  return above === directory ? null : manifestOf(above);
}

/**
 * Whether the package built from `root` brings the declaration of `file`, which
 * one of its sources names by `specifier`: that of its own files, and of one
 * beside them that a relative path leads to. Another package, linked or
 * installed, brings its own.
 */
export function bringsDeclaration(root: string, specifier: string, file: string): boolean {
  if (isRelative(specifier)) return true;
  const packageOf = (directory: string) => manifestOf(realpathSync(directory));
  return packageOf(dirname(file)) === packageOf(root);
}

function isRelative(specifier: string): boolean {
  return /^\.\.?(\/|$)/.test(specifier);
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

/** Whether the module `file`, which is no part of another, is TypeScript. */
export function isTypeScript(file: string): boolean {
  return /^[^?]+\.[cm]?tsx?$/.test(file);
}

/** Whether `tsc` writes a declaration file for the module `file`. */
export function isDeclaredByTsc(file: string): boolean {
  return isTypeScript(file) && !/\.d\.[cm]?ts$/.test(file);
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
