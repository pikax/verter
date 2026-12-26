import type { VerterHost } from "@verter/native";
import { locatedError } from "./diagnostics";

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

/** The deepest directory that holds every file, as `tsc` derives its `rootDir`; paths use `/`. */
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
