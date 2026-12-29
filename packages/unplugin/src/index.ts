import type { UnpluginFactory } from "unplugin";
import { createUnplugin } from "unplugin";
import { existsSync, statSync } from "node:fs";
import { dirname, isAbsolute } from "node:path";
import { fileURLToPath } from "node:url";
import type { ResolvedConfig, UserConfig } from "vite";
import type { VerterPluginOptions, VerterFrameworkLanguage } from "./core/types";
import { EXPORT_HELPER_CODE } from "./core/constants";
import { canonicalizeId, collectModuleSpecifiers } from "@verter/native";
import { graphMode, graphTarget } from "./core/host-session/identity";
import type {
  BundlerGraphKind,
  HookInvocationId,
  HostCanonicalId,
} from "./core/host-session/identity";
import { BundlerHostSession } from "./core/host-session/session";
import { carriersFromInclude } from "./core/host-session/session";
import type { HookGraphContext, SessionBindingInput } from "./core/host-session/session";
import { typeTargetOf } from "./core/macro-type-hydration";
import { CarrierPipeline } from "./core/pipeline/carrier-demand";
import type { DemandContext } from "./core/pipeline/carrier-demand";
import {
  executeLoad,
  executeTransform,
  planLoad,
  planTransform,
  scopingAfterLoader,
  transformIncludes,
} from "./core/pipeline/plan";
import type { HookOutput } from "./core/pipeline/plan";
import { typeFileAccess } from "./core/pipeline/type-hydration";
import {
  assertPublished,
  bringsDeclaration,
  componentDeclaration,
  declarationName,
  declarationRoot,
  isDeclaredByTsc,
  isReachedInPlace,
  isTypeScript,
  publishedImports,
} from "./core/declarations";
import { locatedError } from "./core/diagnostics";
import { checkTypes } from "./core/type-check";
import { styleRequestOf, type ScopedStyleLoaderOptions } from "./scoped-style-loader";

export type {
  VerterPluginOptions,
  VerterFrameworkLanguage,
  HmrStrategy,
  Options,
  DeclarationOptions,
  TypeCheckOptions,
} from "./core/types";

type RuntimeFramework = Exclude<VerterFrameworkLanguage, "auto">;

/** Detect if a project uses Nuxt by checking for nuxt.config.* or .nuxt/ directory. */
function detectNuxt(root: string): boolean {
  const normalizedRoot = canonicalizeId(root);
  const configFiles = ["nuxt.config.ts", "nuxt.config.js", "nuxt.config.mts", "nuxt.config.mjs"];
  for (const f of configFiles) {
    const path = `${normalizedRoot}/${f}`;
    if (existsSync(path)) return true;
  }
  const nuxtDir = `${normalizedRoot}/.nuxt`;
  return existsSync(nuxtDir) && statSync(nuxtDir).isDirectory();
}

/** What the hook's plugin context lends one demand. */
interface HookContextLike {
  readonly resolve?: unknown;
  readonly warn?: unknown;
  readonly addWatchFile?: unknown;
  readonly environment?: HookGraphContext["environment"];
}

/** What a bundler with Rollup's output hooks lends `generateBundle`. */
interface GenerateContextLike extends HookContextLike {
  getModuleIds(): Iterable<string>;
  emitFile(file: { type: "asset"; fileName: string; source: string }): unknown;
}

/** What the plugin adds to a webpack or Rspack configuration. */
interface LoaderCompilerLike {
  options: { module: { rules: unknown[] } };
}

type OutputBundleLike = Record<string, { isEntry?: boolean; facadeModuleId?: string | null }>;

/** The bundlers whose output hooks declaration files are written through. */
const DECLARATION_BUNDLERS = new Set(["vite", "rollup", "rolldown"]);

/** Options that would change the output of a compiler that has them, and do not here. */
function refuseUnsupportedOptions(opts: VerterPluginOptions, bundler: string): void {
  const delimiters = opts.template?.compilerOptions?.delimiters;
  if (delimiters && (delimiters[0] !== "{{" || delimiters[1] !== "}}")) {
    throw new Error(
      `[verter] "template.compilerOptions.delimiters" is not supported: templates use {{ }}`,
    );
  }
  if (opts.declarations && !DECLARATION_BUNDLERS.has(bundler)) {
    throw new Error(`[verter] "declarations" is not offered for ${bundler}`);
  }
}

function boundMethod<T>(owner: object | undefined, method: unknown): T | null {
  return typeof method === "function" ? (method.bind(owner) as T) : null;
}

/** Vue's bundler build reads these flags, and warns in the browser when nothing states them. */
const VUE_FEATURE_FLAGS = {
  __VUE_OPTIONS_API__: true,
  __VUE_PROD_DEVTOOLS__: false,
  __VUE_PROD_HYDRATION_MISMATCH_DETAILS__: false,
};

function createFrameworkFactory(
  pinnedFramework?: RuntimeFramework,
): UnpluginFactory<VerterPluginOptions | undefined> {
  return (options, meta) => {
    const opts = options ?? {};
    refuseUnsupportedOptions(opts, meta.framework);
    const frameworkSelection = pinnedFramework ?? opts.lang ?? "auto";
    // A framework entry's `include` means "these files are that framework".
    const pinnedCarriers = pinnedFramework
      ? carriersFromInclude(opts.include, pinnedFramework)
      : null;

    // The plugin instance's one bound session and its pipeline: identity,
    // published modules and native host all live there, so nothing is shared
    // between instances.
    let session: BundlerHostSession | null = null;
    let pipeline: CarrierPipeline | null = null;
    // What `configResolved` stated; a session closed by `closeBundle` is bound
    // again from it by the next hook.
    let lastInput: SessionBindingInput | null = null;
    // A Vite dev server (or a Vitest run) transforms for display; only builds check types.
    let serving = false;

    function inputFromEnvironment(): SessionBindingInput {
      return {
        adapter: meta.framework,
        root: null,
        mode: process.env.NODE_ENV === "production" ? "prod" : "dev",
        defaultTarget: opts.ssr?.enabled ? "ssr" : "client",
        frameworkSelection,
        options: opts,
        carriers: pinnedCarriers,
        hostCssPipeline: false,
        hostStripsTypeScript: false,
        hostConfig: null,
        nuxtFileRoles: false,
      };
    }

    function ensureSession(): { active: BundlerHostSession; pipeline: CarrierPipeline } {
      if (!session || session.state !== "open" || !pipeline) {
        pipeline?.dispose();
        session = BundlerHostSession.bind(lastInput ?? inputFromEnvironment());
        pipeline = new CarrierPipeline(session);
      }
      return { active: session, pipeline };
    }

    function closeSession(): void {
      pipeline?.dispose();
      session?.close();
      pipeline = null;
      session = null;
    }

    /** The graph of one hook call, from the Vite environment the hook runs in when it has one. */
    function graphOf(active: BundlerHostSession, hookThis: unknown): BundlerGraphKind {
      const environment = (hookThis as HookContextLike | undefined)?.environment;
      return active.graphFor({ environment });
    }

    function demandContext(active: BundlerHostSession, hookThis: unknown): DemandContext {
      const self = hookThis as (HookContextLike & object) | undefined;
      return {
        invocation: active.nextInvocation() as HookInvocationId,
        resolve: boundMethod(self, self?.resolve),
        warn: boundMethod(self, self?.warn),
        addWatchFile: boundMethod(self, self?.addWatchFile),
      };
    }

    function hookResult(output: HookOutput | undefined) {
      if (!output) return undefined;
      if (output.lang === undefined) return { code: output.code, map: output.map };
      return { code: output.code, map: output.map, meta: { vite: { lang: output.lang } } } as any;
    }

    /**
     * One declaration file for every component of the finished module graph, and
     * each one written by hand that these lead to: `tsc` writes neither.
     */
    async function emitDeclarations(
      this: GenerateContextLike,
      output: { dir?: string; file?: string },
      bundle: OutputBundleLike,
    ): Promise<void> {
      if (!opts.declarations) return;
      const { active, pipeline } = ensureSession();
      const graph = graphOf(active, this);
      const ctx = demandContext(active, this);
      // Neither a package's file, which brings its declaration, nor a virtual module.
      const authored = (file: string): boolean =>
        isAbsolute(file) && !file.includes("/node_modules/");

      const isPublished = publishedImports(active.binding.root);
      const access = typeFileAccess(active.workspace());
      const root = canonicalizeId(active.binding.root);
      const declarations = new Map<HostCanonicalId, string>();
      const handWritten = new Map<string, string>();
      const leads = new Map<string, string[]>();
      // The components and the TypeScript files, by id, with their raw paths.
      const files = new Map<string, string>();
      const note = (file: string, rawPath = file): void => {
        if (!authored(file) || files.has(file)) return;
        if (isTypeScript(file) || active.includesCarrier(rawPath)) files.set(file, rawPath);
      };
      for (const id of this.getModuleIds()) {
        if (isTypeScript(id)) note(canonicalizeId(id));
        const module = active.identify(id, graph);
        if (module.kind === "carrier-module" && module.request.marker === undefined) {
          note(module.request.canonicalId, module.request.rawPath);
        }
      }
      // A file that another one only names for a type is in no bundle, and the
      // declaration of that one still imports it. The loop reaches it as well.
      for (const [file, rawPath] of files) {
        let code: string | null;
        if (isTypeScript(file)) code = await access.readFile(file);
        else if (active.frameworkFor(rawPath) !== "vue") continue;
        else {
          const carrier = file as HostCanonicalId;
          await pipeline.demand({ carrier, rawPath, graph }, { kind: "disk" }, ctx);
          code = componentDeclaration(active.host(), rawPath, isPublished);
          declarations.set(carrier, code);
        }
        if (code === null) continue;
        if (isTypeScript(file) && !isDeclaredByTsc(file)) handWritten.set(file, code);
        const specifiers = collectModuleSpecifiers(code);
        if (specifiers === null) {
          ctx.warn?.({
            id: file,
            message: "cannot read its imports: a component that it names may get no declaration",
          });
          continue;
        }
        for (const specifier of new Set(specifiers)) {
          const named = await typeTargetOf(file, specifier, ctx.resolve, access);
          if (named !== null && bringsDeclaration(root, specifier, named)) {
            note(named);
            leads.set(file, [...(leads.get(file) ?? []), named]);
          }
        }
      }

      if (declarations.size === 0) return;
      // What a component leads to without a `.ts` file between them is published
      // for certain; of a `.ts` file, `tsc` may leave the import out.
      const published = new Set<string>(declarations.keys());
      for (const file of published) {
        for (const named of leads.get(file) ?? []) {
          if (handWritten.has(named)) published.add(named);
        }
      }

      const entries = Object.values(bundle)
        .filter((chunk) => chunk.isEntry && chunk.facadeModuleId)
        .map((chunk) => canonicalizeId(chunk.facadeModuleId as string))
        .filter(authored);
      const base = canonicalizeId(
        await declarationRoot(
          active.binding.root,
          opts.declarations === true ? {} : opts.declarations,
          [...entries, ...declarations.keys(), ...[...files.keys()].filter(isDeclaredByTsc)],
        ),
      );
      const directory = output.dir ?? dirname(output.file ?? "");
      for (const [file, source] of [...declarations, ...handWritten]) {
        const isCopy = handWritten.has(file);
        if (isCopy && published.has(file)) {
          assertPublished(file, collectModuleSpecifiers(source) ?? [], isPublished);
        }
        if (!file.startsWith(`${base}/`)) {
          if (isCopy && (!published.has(file) || isReachedInPlace(base, directory, file))) continue;
          const message =
            `cannot write a declaration file: it is outside "rootDir", ${base}. ` +
            "State one that holds it, as tsc needs too";
          throw locatedError([{ file, message }]);
        }
        const path = file.slice(base.length + 1);
        const fileName = isCopy ? path : declarationName(path);
        this.emitFile({ type: "asset", fileName, source });
      }
    }

    /** Scopes the styles that a loader of webpack or Rspack compiles. */
    function addScopedStyleLoader(compiler: LoaderCompilerLike): void {
      const options: ScopedStyleLoaderOptions = {
        scopingOf(resource) {
          const { active, pipeline } = ensureSession();
          const identified = active.identify(
            styleRequestOf(resource) ?? resource,
            graphOf(active, undefined),
          );
          return scopingAfterLoader(
            identified,
            active.binding,
            pipeline,
            demandContext(active, undefined),
          );
        },
      };
      compiler.options.module.rules.push({
        enforce: "post",
        resource: (path: string) => styleRequestOf(path) !== null,
        use: [
          {
            loader: fileURLToPath(new URL("./scoped-style-loader.cjs", import.meta.url)),
            options,
          },
        ],
      });
    }

    // Build instrumentation: VERTER_TIMING=1 prints the pipeline's work counters at buildEnd.
    const timing = process.env.VERTER_TIMING === "1";

    return {
      name: "unplugin-verter",

      // Loaders run from the last to the first. The plugin serves a style, so
      // the loaders of the user's rule for it have to come after the plugin's.
      ...(meta.framework === "webpack" || meta.framework === "rspack"
        ? { enforce: "pre" as const }
        : {}),

      resolveId(id) {
        const { active } = ensureSession();
        const identified = active.identify(id, graphOf(active, this));
        if (identified.kind === "generated") return id;
        if (identified.kind === "rejected") {
          throw new Error(`[verter] ${identified.raw}: ${identified.reason}`);
        }
        if (identified.kind === "carrier-module" && identified.request.marker !== undefined) {
          return id;
        }
        // Pluggable alias resolution (used by @verter/nuxt for #-prefixed imports)
        if (opts.resolveAlias) {
          const resolved = opts.resolveAlias(id);
          if (resolved) return resolved;
        }
      },

      load(id) {
        const { active, pipeline } = ensureSession();
        const identified = active.identify(id, graphOf(active, this));
        const plan = planLoad(identified, active.binding);
        if (plan.kind === "skip") return;
        if (plan.kind === "generated") return EXPORT_HELPER_CODE;
        return executeLoad(plan, pipeline, demandContext(active, this)).then((output) =>
          output ? { code: output.code, map: output.map ?? undefined } : undefined,
        ) as any;
      },

      transformInclude(id) {
        const { active } = ensureSession();
        return transformIncludes(active.identify(id, graphOf(active, this)), active.binding);
      },

      async buildStart() {
        const { active, pipeline } = ensureSession();
        if (opts.typeCheck && !serving) {
          await checkTypes(active.binding.root, opts.typeCheck === true ? {} : opts.typeCheck);
        }
        if (!opts.preCompile) return;

        const graph = graphOf(active, this);
        const { scanCarrierFiles } = await import("./core/scanner");
        const files = await scanCarrierFiles(
          active.binding.root,
          (file) => active.includesCarrier(file),
          active.workspace(),
        );
        if (files.size === 0) return;

        // Pre-compile is the same demand a transform makes, with the scanned bytes.
        const ctx = demandContext(active, this);
        for (const [filename, source] of files) {
          await pipeline.demand(
            { carrier: canonicalizeId(filename) as HostCanonicalId, rawPath: filename, graph },
            { kind: "bundler", code: source },
            ctx,
          );
        }

        // Cross-file optimization: analyze render tree for prop constness
        const isProduction = graphMode(graph) === "prod" && graphTarget(graph) === "client";
        if (opts.crossFileOptimize && isProduction && frameworkSelection !== "sveltejs") {
          const result = JSON.parse(active.host().computeCrossFileOptimizations());
          // Recompile files whose constness hints changed
          for (const file of result.changedFiles) {
            if (active.frameworkFor(file) !== "vue") continue;
            const cached = active.catalog.record(file as HostCanonicalId, graph);
            const source = cached ? files.get(cached.rawPath) : undefined;
            if (!cached || source === undefined) continue;
            pipeline.invalidate(cached.rawPath);
            await pipeline.demand(
              { carrier: cached.carrier, rawPath: cached.rawPath, graph },
              { kind: "bundler", code: source },
              ctx,
            );
          }
          // Emit diagnostics as warnings
          for (const diag of result.diagnostics) {
            console.warn(`[verter] ${diag.code}: ${diag.message} (${diag.fileId})`);
          }
        }
      },

      async transform(code, id) {
        const { active, pipeline } = ensureSession();
        const identified = active.identify(id, graphOf(active, this));
        const plan = planTransform(identified, active.binding);
        if (plan.kind === "skip") return;
        return hookResult(
          await executeTransform(plan, code, pipeline, active.binding, demandContext(active, this)),
        );
      },

      async closeBundle() {
        closeSession();
      },

      async buildEnd() {
        if (!timing || !pipeline) return;
        const counters = pipeline.counters();
        const lines = [
          `[verter] Build work: hooks=${counters.hookInvocations}  registrations=${counters.registrations}  compiles=${counters.compileRequests}  hydrationReads=${counters.hydrationReads}  routePushes=${counters.routePushes}`,
          `  supersededFlights=${counters.supersededFlights}  staleDiscards=${counters.staleDiscards}  mapCompositions=${counters.mapCompositions}`,
        ];
        const host = session?.peekHost();
        const metrics = (host as any)?.getMetrics?.();
        if (metrics) {
          lines.push(
            `  host metrics: upserts=${metrics.upserts}  compileRequests=${metrics.compileRequests}  cacheHits=${metrics.compileCacheHits}  hitRate=${(metrics.compileCacheHitRate * 100).toFixed(1)}%`,
            `    rustParseTotal=${(metrics.sliceHashTimeUsTotal / 1000).toFixed(0)}ms  rustCompileTotal=${(metrics.compileTimeUsTotal / 1000).toFixed(0)}ms`,
          );
        }
        console.log(lines.join("\n"));
      },

      watchChange(id) {
        // A changed carrier or dependency file (type .d.ts/.ts, hydrated .vue
        // dep) is recompiled or re-hydrated on its next demand.
        ensureSession().pipeline.invalidate(id);
      },

      rollup: { generateBundle: emitDeclarations as never },
      rolldown: { generateBundle: emitDeclarations as never },

      webpack: addScopedStyleLoader as never,
      rspack: addScopedStyleLoader as never,

      // Vite-specific hooks
      vite: {
        generateBundle: emitDeclarations as never,

        config({ define }: UserConfig) {
          if (frameworkSelection === "sveltejs") return;
          return {
            define: Object.fromEntries(
              Object.entries(VUE_FEATURE_FLAGS).filter(([flag]) => define?.[flag] === undefined),
            ),
          };
        },

        configResolved(resolvedConfig: ResolvedConfig) {
          serving = resolvedConfig.command === "serve";
          lastInput = {
            adapter: meta.framework,
            root: resolvedConfig.root,
            mode: resolvedConfig.command === "build" ? "prod" : "dev",
            defaultTarget:
              (opts.ssr?.enabled ?? Boolean(resolvedConfig.build?.ssr)) ? "ssr" : "client",
            frameworkSelection,
            options: opts,
            carriers: pinnedCarriers,
            hostCssPipeline: true,
            hostStripsTypeScript: meta.framework === "vite",
            hostConfig: resolvedConfig,
            nuxtFileRoles: detectNuxt(resolvedConfig.root),
          };
          // A session bound from an earlier input would keep serving the old configuration.
          closeSession();
        },

        handleHotUpdate({ file, server, modules }) {
          const { active, pipeline } = ensureSession();
          pipeline.invalidate(file);
          if (!active.includesCarrier(file)) return;

          const affectedModules = modules.filter((m) => m.file === file);
          if (affectedModules.length > 0) {
            server.ws.send({
              type: "full-reload",
              path: file,
            });
          }
        },
      },
    };
  };
}

const autoUnpluginFactory = createFrameworkFactory();
// Preserve the historical default/raw factory contract: existing consumers
// remain Vue-pinned. The additive `Verter` named export is the auto-detecting
// entry for mixed Vue/Svelte projects.
export const unpluginFactory = createFrameworkFactory("vue");
const svelteUnpluginFactory = createFrameworkFactory("sveltejs");

export const Verter = createUnplugin(autoUnpluginFactory);
export const VerterVue = createUnplugin(unpluginFactory);
export const VerterSvelte = createUnplugin(svelteUnpluginFactory);

export default VerterVue;
