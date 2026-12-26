/** What this loader reads of the context webpack and Rspack give a loader. */
interface LoaderContext {
  /** The style request, as the plugin's own virtual module path. */
  readonly resource: string;
  readonly context: string;
  readonly loaderIndex: number;
  readonly loaders: ReadonlyArray<{ readonly path: string; readonly request: string }>;
  readonly utils: { contextify(context: string, request: string): string };
  getOptions(): ScopedStyleLoaderOptions;
  async(): (error: Error | null, code?: string, map?: unknown, meta?: unknown) => void;
}

export interface ScopedStyleLoaderOptions {
  /**
   * The scoping a style request still needs once the bundler's loader has
   * compiled it; `null` for a request that needs none.
   */
  scopingOf(resource: string): Promise<((css: string) => string) | null>;
}

/** The id the plugin gave a style request, from the path of the virtual module it became. */
export function styleRequestOf(resource: string): string | null {
  const name = resource.split(/[\\/]/).pop() ?? "";
  if (!/%3Fvue%26type%3Dstyle%26/.test(name)) return null;
  // Rspack's virtual modules are files of a directory; webpack's have a prefix.
  return decodeURIComponent(name.replace(/^_virtual_/, ""));
}

const isCssLoader = (loader: { readonly path: string } | undefined): boolean =>
  loader !== undefined && /[\\/]css-loader[\\/]/.test(loader.path);

/**
 * Selectors are scoped in CSS, so between the loader that compiles Less or
 * Stylus and `css-loader`, which turns CSS into JavaScript. No rule of a plugin
 * can name that place in a rule of the user. The plugin therefore adds this
 * loader in front of all others, and from there it requests the style again
 * with the same loaders and itself behind `css-loader`.
 */
export async function pitch(this: LoaderContext): Promise<string | undefined> {
  const { loaders, loaderIndex, resource } = this;
  if (isCssLoader(loaders[loaderIndex - 1])) return undefined;
  if ((await this.getOptions().scopingOf(resource)) === null) return undefined;

  const others = loaders.slice(loaderIndex + 1);
  const css = others.findIndex(isCssLoader);
  // The last loader is the plugin's own, which reads the block.
  if (css === -1 || css + 1 >= others.length - 1) {
    throw new Error(
      `[verter] ${styleRequestOf(resource)}: a scoped style in this language needs a rule ` +
        `with css-loader and the loader of the language behind it`,
    );
  }
  others.splice(css + 1, 0, loaders[loaderIndex]);
  // `!!` keeps the configured rules from adding their loaders a second time.
  const request = `!!${[...others.map((loader) => loader.request), resource].join("!")}`;
  return `import ${JSON.stringify(this.utils.contextify(this.context, request))};`;
}

export default function scopeStyle(
  this: LoaderContext,
  code: string,
  map?: unknown,
  meta?: unknown,
): void {
  const done = this.async();
  if (!isCssLoader(this.loaders[this.loaderIndex - 1])) {
    done(null, code, map, meta);
    return;
  }
  this.getOptions()
    .scopingOf(this.resource)
    .then((scope) => (scope === null ? done(null, code, map, meta) : done(null, scope(code))))
    .catch((error: Error) => done(error));
}
