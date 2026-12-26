import type { HostPreprocessorRequest } from "@verter/native";

/**
 * A function that preprocesses a custom block's content.
 *
 * @param content - Raw content of the block.
 * @param lang - The `lang` attribute value (e.g., "yaml"), or undefined.
 * @param filename - The SFC filename (canonical ID).
 * @returns Preprocessed `{ code, sourceMap? }`, or `null` to skip.
 */
export type BlockPreprocessor = (
  request: StampedBlockPreprocessorRequest,
  filename: string,
) => { code: string; sourceMap?: string } | Promise<{ code: string; sourceMap?: string }> | null;

export type VerterFrameworkLanguage = "auto" | "vue" | "sveltejs";

/** How `declarations` lays out its files. */
export interface DeclarationOptions {
  /**
   * The tsconfig `tsc` writes the declarations of the `.ts` files with, from
   * the project root. It has to state its `rootDir`.
   * @default "tsconfig.json"
   */
  tsconfig?: string;
}

export interface TypeCheckOptions {
  /**
   * The tsconfig that covers the components, from the project root.
   * @default "tsconfig.json"
   */
  tsconfig?: string;
}

export interface VerterPluginOptions {
  /** Framework selection. Auto detects `.vue` and `.svelte` per file. */
  lang?: VerterFrameworkLanguage;
  /** Custom component ID generator */
  componentId?: (filename: string, source: string, isProd: boolean) => string;
  /**
   * Extra carrier suffixes and the framework that compiles them, for example
   * `{ ".md": "vue" }`. They are registered with the native host when the
   * session creates it. A bare `include` never assigns a framework: it only
   * narrows which carriers compile.
   */
  carriers?: Readonly<Record<string, "vue" | "sveltejs">>;
  /** File patterns to include (default follows `lang`). Matches @vitejs/plugin-vue `include`. */
  include?: string | RegExp | (string | RegExp)[];
  /**
   * File patterns to leave out. Matches @vitejs/plugin-vue `exclude`.
   */
  exclude?: string | RegExp | (string | RegExp)[];
  /**
   * Pre-compile all selected carrier files during `buildStart` by scanning the project root.
   * Populates the host cache so that `transform()` calls get instant cache hits
   * when the source hasn't been modified by other plugins.
   * Third-party carrier files in `node_modules` are excluded from scanning.
   * @default false
   */
  preCompile?: boolean;
  /**
   * Cross-file analysis for prop constness optimization.
   * Requires `preCompile: true`. Only effective in production builds.
   * After all files are pre-compiled, analyzes the render tree to determine
   * which props are always passed constant values by every parent component.
   * Those props skip dynamic tracking in the compiled output.
   * @default false
   */
  /** Vue-only cross-file prop-constness optimization. */
  crossFileOptimize?: boolean;
  /**
   * Write a declaration file for every component of the build next to its
   * output, from Verter's own analysis: props, emitted events, slots and
   * generic parameters. `src/Field.vue` gives `Field.d.vue.ts`, the name
   * TypeScript looks up for `import … from "./Field.vue"`. Offered under Vite,
   * Rollup and Rolldown, for Vue components. The files keep the layout of the
   * sources below the `rootDir` of the tsconfig, or below the deepest directory
   * that holds the entries and the components when `tsconfig.json` states none.
   * @default false
   */
  declarations?: boolean | DeclarationOptions;
  /**
   * Check the project's types with `verter-tsc` when a build starts, and fail
   * the build at the first type error. Needs the `verter-tsc` package. A Vite
   * dev server does not check.
   * @default false
   */
  typeCheck?: boolean | TypeCheckOptions;
  /**
   * Template options, in the shape of `@vitejs/plugin-vue`. Builds do not
   * support custom elements or other delimiters: a tag `isCustomElement`
   * accepts, and any `delimiters` but `{{ }}`, are errors. Every other entry
   * is ignored.
   */
  template?: {
    compilerOptions?: {
      isCustomElement?: (tag: string) => boolean;
      delimiters?: [string, string];
      [key: string]: unknown;
    };
    [key: string]: unknown;
  };
  /**
   * Custom block preprocessors keyed by block type.
   * Called when a custom block (e.g., `<i18n>`, `<docs>`) needs preprocessing.
   * @example { i18n: (content, lang) => ({ code: JSON.stringify(yaml.load(content)) }) }
   */
  customBlocks?: Record<string, BlockPreprocessor>;
  /**
   * Custom alias resolver called during `resolveId`.
   * Return an absolute file path to resolve the import, or null/undefined to skip.
   * Used by `@verter/nuxt` to resolve `#`-prefixed Nuxt aliases.
   */
  resolveAlias?: (id: string) => string | null | undefined;
  /**
   * SSR configuration for server/client build splitting.
   */
  ssr?: {
    /**
     * Override SSR auto-detection. When not set, the plugin auto-detects
     * SSR mode from `viteConfig.build.ssr`.
     */
    enabled?: boolean;
    /**
     * Component tag names to strip from SSR output.
     * These are replaced with empty comment nodes in server builds.
     * @example ["GoogleMap", "VideoPlayer"]
     */
    clientOnlyComponents?: string[];
    /**
     * Component tag names to strip from client output.
     * These are replaced with empty comment nodes in client builds.
     * @example ["ServerMetrics", "CrawlerHint"]
     */
    serverOnlyComponents?: string[];
    /**
     * Replace `import.meta.server` / `import.meta.client` / `import.meta.env.SSR`
     * with boolean literals for dead-code elimination.
     * @default true
     */
    deadCodeElimination?: boolean;
  };
}

/**
 * Alias for `VerterPluginOptions`.
 * Provides compatibility with code importing `Options` from `@vitejs/plugin-vue`.
 */
export type Options = VerterPluginOptions;

export type HmrStrategy = "vite" | "webpack" | "none";
export type StampedBlockPreprocessorRequest = HostPreprocessorRequest;
