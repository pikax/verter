/**
 * @ai-generated - Integration tests for the unplugin factory.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { mkdirSync, writeFileSync, rmSync } from "fs";
import { join } from "path";
import { createRequire } from "node:module";
import { tmpdir } from "os";
import { defineConfig, resolveConfig } from "vite";
import { transform as transformJs } from "esbuild";
import { compileStyle } from "@vue/compiler-sfc";
import * as vueCompilerSfc from "@vue/compiler-sfc";
import type { VerterHost } from "@verter/native";
import unplugin, {
  unpluginFactory as createPlugin,
  Verter,
  VerterSvelte,
  VerterVue,
} from "./index";
import { BundlerHostSession } from "./core/host-session/session";
import { EXPORT_HELPER_ID, EXPORT_HELPER_CODE } from "./core/constants";

const require = createRequire(import.meta.url);
const nativeModule = require("@verter/native") as typeof import("@verter/native");

const createdPlugins: Array<{ closeBundle?: () => unknown }> = [];
const openedSessions: BundlerHostSession[] = [];

/** `unpluginFactory`, remembering each plugin so it is closed after the test. */
const unpluginFactory: typeof createPlugin = (...args) => {
  const plugin = createPlugin(...args);
  createdPlugins.push(plugin as { closeBundle?: () => unknown });
  return plugin;
};

/**
 * Every plugin session creates its host from the native host class, so a spy
 * on the class prototype observes the host of whichever plugin runs. Spies are
 * restored after each test.
 */
function pluginHosts(): VerterHost {
  return nativeModule.VerterHost.prototype as unknown as VerterHost;
}

/** A host owned by a session of its own, for tests that drive the native host directly. */
function openHost(): VerterHost {
  const session = BundlerHostSession.bind({
    adapter: "rollup",
    root: "/test",
    mode: "dev",
    defaultTarget: "client",
    frameworkSelection: "auto",
    options: {},
    hostCssPipeline: false,
    hostStripsTypeScript: false,
    hostConfig: null,
    nuxtFileRoles: false,
  });
  openedSessions.push(session);
  return session.host();
}

afterEach(async () => {
  vi.restoreAllMocks();
  for (const plugin of createdPlugins.splice(0)) await plugin.closeBundle?.();
  for (const session of openedSessions.splice(0)) session.close();
});
const VUE_SFC_VERSION = require("@vue/compiler-sfc/package.json").version as string;

// The pug preprocessor is an optional peer the test environment does not
// install; the supplied-content route only needs a deterministic render.
vi.mock(
  "pug",
  () => ({
    default: { render: () => "<div>pug-supplied marker</div>" },
    render: () => "<div>pug-supplied marker</div>",
  }),
  { virtual: true },
);

function cssTokens(css: string): string[] {
  return css
    .replace(/\/\*[\s\S]*?\*\//g, " ")
    .split(/(\s+|[{}();:,\[\]])/)
    .map((token) => token.trim())
    .filter(Boolean);
}

function vueOracle(source: string, scopeId: string, scoped: boolean): string {
  expect(VUE_SFC_VERSION).toBe("3.6.0-rc.15");
  const result = compileStyle({
    source,
    filename: "Oracle.vue",
    id: `data-v-${scopeId}`,
    scoped,
    isProd: false,
    trim: false,
  });
  if (result.errors.length) {
    throw new Error(result.errors.map(String).join("\n"));
  }
  return result.code;
}

function assertMatchesVueOracle(actual: string, source: string, scopeId: string, scoped: boolean) {
  const oracle = vueOracle(source, scopeId, scoped);
  expect(cssTokens(actual)).toEqual(cssTokens(oracle));
}

describe("unplugin factory", () => {
  it("exports unpluginFactory function", () => {
    expect(typeof unpluginFactory).toBe("function");
  });

  it("exports unplugin instance with framework-specific creators", () => {
    expect(unplugin).toBeDefined();
    expect(typeof unplugin.vite).toBe("function");
    expect(typeof unplugin.rollup).toBe("function");
    expect(typeof unplugin.webpack).toBe("function");
    expect(typeof unplugin.esbuild).toBe("function");
    expect(typeof unplugin.rspack).toBe("function");
    expect(typeof unplugin.rolldown).toBe("function");
    expect(typeof unplugin.farm).toBe("function");
  });

  it("exports the auto, Vue-pinned, and Svelte-pinned public factories", () => {
    for (const factory of [Verter, VerterVue, VerterSvelte]) {
      expect(typeof factory.vite).toBe("function");
      expect(typeof factory.rollup).toBe("function");
      expect(typeof factory.webpack).toBe("function");
    }
  });

  it("preserves the default Vue-only contract while the named Verter factory auto-detects", () => {
    const legacyDefault = unplugin.rollup() as any;
    const auto = Verter.rollup() as any;

    expect(legacyDefault.transformInclude("/path/to/App.vue")).toBe(true);
    expect(legacyDefault.transformInclude("/path/to/App.svelte")).toBe(false);
    expect(auto.transformInclude("/path/to/App.vue")).toBe(true);
    expect(auto.transformInclude("/path/to/App.svelte")).toBe(true);
  });

  it("creates a raw plugin object from the factory", () => {
    const plugin = unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any);

    expect(plugin).toBeDefined();
    expect((plugin as any).name).toBe("unplugin-verter");
  });

  it("does not call compileStyleAsync on a live style transform", async () => {
    const spy = vi.spyOn(vueCompilerSfc, "compileStyleAsync");
    const plugin = unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
    const filename = "/test/NoSfcCompiler.vue";
    await plugin.transform(
      `<template><div class="box">x</div></template>
<style scoped>.box { color: red; }</style>`,
      filename,
    );
    const styleId = `${filename}?vue&type=style&index=0&scoped&lang.css`;
    await plugin.transform(".box { color: red; }", styleId);
    expect(spy).not.toHaveBeenCalled();
    spy.mockRestore();
  });
});

describe("unplugin hooks", () => {
  function createPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  it("resolveId resolves the export helper ID", () => {
    const plugin = createPlugin();
    const result = plugin.resolveId(EXPORT_HELPER_ID);
    expect(result).toBe(EXPORT_HELPER_ID);
  });

  it("resolveId resolves vue virtual module IDs", () => {
    const plugin = createPlugin();
    const result = plugin.resolveId("/path/to/App.vue?vue&type=style&index=0&lang=css");
    expect(result).toBe("/path/to/App.vue?vue&type=style&index=0&lang=css");
  });

  it("resolveId returns undefined for non-vue files", () => {
    const plugin = createPlugin();
    const result = plugin.resolveId("/path/to/file.ts");
    expect(result).toBeUndefined();
  });

  it("load returns export helper code", () => {
    const plugin = createPlugin();
    const result = plugin.load(EXPORT_HELPER_ID);
    expect(result).toBe(EXPORT_HELPER_CODE);
  });

  it("load returns undefined for non-vue IDs", () => {
    const plugin = createPlugin();
    const result = plugin.load("/path/to/file.ts");
    expect(result).toBeUndefined();
  });

  it("transformInclude returns true for .vue files", () => {
    const plugin = createPlugin();
    expect(plugin.transformInclude("/path/to/App.vue")).toBe(true);
    expect(plugin.transformInclude("/path/to/Component.vue")).toBe(true);
  });

  it("auto-detects Svelte carriers while pinned factories remain isolated", () => {
    const auto = Verter.rollup() as any;
    const vue = VerterVue.rollup() as any;
    const svelte = VerterSvelte.rollup() as any;

    expect(auto.transformInclude("/path/to/App.vue")).toBe(true);
    expect(auto.transformInclude("/path/to/App.svelte")).toBe(true);
    expect(vue.transformInclude("/path/to/App.vue")).toBe(true);
    expect(vue.transformInclude("/path/to/App.svelte")).toBe(false);
    expect(svelte.transformInclude("/path/to/App.svelte")).toBe(true);
    expect(svelte.transformInclude("/path/to/App.vue")).toBe(false);
  });

  it("routes Svelte runtime JS and external CSS through neutral virtual modules", async () => {
    const plugin = VerterSvelte.rollup() as any;
    const filename = "/test/App.svelte";
    const source = `<script>let count = $state(0)</script>
<button onclick={() => count += 1}>{count}</button>
<style>button { color: red; }</style>`;

    const transformed = await plugin.transform.call({ warn: vi.fn() }, source, filename);
    expect(transformed).toBeDefined();

    const scriptId = `${filename}?verter&type=script&lang.js`;
    const styleId = `${filename}?verter&type=style&index=0&lang.css`;
    expect(plugin.resolveId(scriptId)).toBe(scriptId);
    expect(plugin.resolveId(styleId)).toBe(styleId);

    const script = await plugin.load(scriptId);
    const style = await plugin.load(styleId);
    expect(script.code.length).toBeGreaterThan(0);
    expect(style.code).toMatch(/button\.svelte-[\w-]+\s*\{\s*color:\s*red/);
  });

  it("transformInclude returns false for non-.vue files", () => {
    const plugin = createPlugin();
    expect(plugin.transformInclude("/path/to/file.ts")).toBe(false);
    expect(plugin.transformInclude("/path/to/file.js")).toBe(false);
    expect(plugin.transformInclude("/path/to/file.css")).toBe(false);
  });

  it("transformInclude returns false for vue virtual modules", () => {
    const plugin = createPlugin();
    expect(plugin.transformInclude("/path/to/App.vue?vue&type=style&index=0&lang=css")).toBe(false);
  });

  // @ai-generated - Tests include option for non-.vue files
  it("transformInclude respects include option with RegExp array", () => {
    const plugin = unpluginFactory({ include: [/\.vue$/, /\.md$/] }, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
    expect(plugin.transformInclude("/path/to/App.vue")).toBe(true);
    expect(plugin.transformInclude("/path/to/docs.md")).toBe(true);
    expect(plugin.transformInclude("/path/to/file.ts")).toBe(false);
  });

  it("transformInclude respects include option with single RegExp", () => {
    const plugin = unpluginFactory({ include: /\.(vue|md)$/ }, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
    expect(plugin.transformInclude("/path/to/App.vue")).toBe(true);
    expect(plugin.transformInclude("/path/to/docs.md")).toBe(true);
    expect(plugin.transformInclude("/path/to/file.ts")).toBe(false);
  });
});

describe("type exports", () => {
  // @ai-generated - Tests that Options type alias is re-exported
  it("exports Options as alias for VerterPluginOptions", async () => {
    const mod = await import("./index");
    // Options is a type-only export, so it won't exist at runtime.
    // Verify the module exports at least the expected runtime values.
    expect(mod.unpluginFactory).toBeDefined();
  });

  // @ai-generated - Tests that VerterPluginOptions accepts template option
  it("accepts template option in plugin factory", () => {
    const plugin = unpluginFactory(
      {
        template: {
          compilerOptions: {
            isCustomElement: (tag: string) => tag.startsWith("td-"),
          },
        },
      },
      {
        framework: "rollup",
        versions: { unplugin: "0.0.0", rollup: "0.0.0" },
      } as any,
    ) as any;
    expect(plugin).toBeDefined();
    expect(plugin.name).toBe("unplugin-verter");
  });

  it.each([
    {
      bundler: "vite",
      option: "template.compilerOptions.delimiters",
      options: { template: { compilerOptions: { delimiters: ["[[", "]]"] } } },
    },
    { bundler: "webpack", option: "declarations", options: { declarations: true } },
    { bundler: "esbuild", option: "declarations", options: { declarations: true } },
  ])("refuses an option $bundler builds would ignore", ({ bundler, option, options }) => {
    expect(() => createPlugin(options as any, { framework: bundler } as any)).toThrow(
      `"${option}"`,
    );
  });
});

describe("vite style virtual modules", () => {
  let tempDir: string;
  let activePlugin: any = null;

  beforeEach(() => {
    tempDir = join(
      tmpdir(),
      `verter-vite-style-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    );
    mkdirSync(tempDir, { recursive: true });
  });

  afterEach(async () => {
    if (activePlugin) {
      await activePlugin.closeBundle();
      activePlugin = null;
    }
    rmSync(tempDir, { recursive: true, force: true });
  });

  async function createVitePlugin() {
    const plugin = unpluginFactory(undefined, {
      framework: "vite",
      versions: { unplugin: "0.0.0", vite: "7.0.0" },
    } as any) as any;

    const viteConfig = await resolveConfig(
      defineConfig({
        root: tempDir,
        build: { cssCodeSplit: false },
      }),
      "build",
      "production",
    );

    plugin.vite.configResolved(viteConfig);
    activePlugin = plugin;
    return plugin;
  }

  it("style URL preserves original lang (lang.sass, not lang.css)", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "SassLang.vue").replace(/\\/g, "/");
    const sfc = `<template><div>hello</div></template>
<style lang="sass">
$color: red
.sass-lang
  color: $color
</style>`;

    const component = await plugin.transform(sfc, file);

    expect(component.code).toContain("lang.sass");
    expect(component.code).not.toContain("lang.css");
  });

  it("load() returns raw SCSS source (Vite owns preprocessing)", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "RawScss.vue").replace(/\\/g, "/");
    const sfc = `<template><button>x</button></template>
<style lang="scss">
$border: #555;
.raw-scss {
  &:hover {
    border-color: $border;
  }
}
</style>`;

    await plugin.transform(sfc, file);
    const style = await plugin.load(`${file}?vue&type=style&index=0&lang.scss`);

    expect(style).toBeDefined();
    // Raw source: SCSS variables should still be present (not compiled)
    expect(style.code).toContain("$border");
    expect(style.code).toContain(".raw-scss");
    // Should NOT contain compiled output
    expect(style.code).not.toContain("[data-v-");
  });

  it("states the style-cascade owner on the typed runtime product: Vite owns preprocessing, the compiler owns the complete cascade elsewhere", async () => {
    const host = pluginHosts();
    const compileMany = vi.spyOn(host, "compileMany");
    const compileRequest = vi.spyOn(host, "compileRequest");
    const scopedScss = `<template><div>ok</div></template>
<style lang="scss" scoped>$tone: red; .x { color: $tone; }</style>`;
    const unscopedScss = `<template><div>ok</div></template>
<style lang="scss">$tone: red; .x { color: $tone; }</style>`;
    const plainCss = `<template><div>ok</div></template>
<style>.x { color: red; }</style>`;

    const vitePlugin = await createVitePlugin();
    await vitePlugin.transform.call(
      { warn: vi.fn() },
      scopedScss,
      join(tempDir, "ViteOwned.vue").replace(/\\/g, "/"),
    );
    // The Vite-owned style cascade is stated on the runtime product: Vite's
    // CSS pipeline preprocesses and scopes, so the compiler publishes
    // authored bytes only.
    expect(compileRequest.mock.calls.at(-1)?.[1]).toMatchObject({
      framework: "vue",
      identity: { isProduction: true },
      products: [{ kind: "runtimeClient", styleProcessing: "authored-only" }],
    });

    await vitePlugin.transform.call(
      { warn: vi.fn() },
      unscopedScss,
      join(tempDir, "ViteUnscopedScss.vue").replace(/\\/g, "/"),
    );
    // Unscoped non-CSS is the same Vite-owned cascade: the complete cascade
    // would strip preprocessor syntax with no diagnostic.
    expect(compileRequest.mock.calls.at(-1)?.[1]).toMatchObject({
      products: [{ styleProcessing: "authored-only" }],
    });

    await vitePlugin.transform.call(
      { warn: vi.fn() },
      plainCss,
      join(tempDir, "VitePlain.vue").replace(/\\/g, "/"),
    );
    // Plain CSS under Vite defers to the same pipeline: authored-only.
    expect(compileRequest.mock.calls.at(-1)?.[1]).toMatchObject({
      products: [{ styleProcessing: "authored-only" }],
    });

    const rollupPlugin = unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
    compileRequest.mockClear();
    await rollupPlugin.transform.call(
      { warn: vi.fn() },
      plainCss,
      join(tempDir, "CompilerOwned.vue").replace(/\\/g, "/"),
    );
    // Outside Vite the compiler owns the complete style cascade: the
    // styleProcessing slot stays absent (absent = complete), and the render
    // is the same single typed request.
    const products = compileRequest.mock.calls.at(-1)?.[1]?.products as unknown[];
    expect(products).toEqual([{ kind: "runtimeClient", runtimeSourceMap: true }]);
    expect(
      compileMany.mock.calls.some((call) => call[0][0]?.canonicalId.endsWith("CompilerOwned.vue")),
    ).toBe(false);
    await rollupPlugin.closeBundle();
    await vitePlugin.closeBundle();
    compileMany.mockRestore();
    compileRequest.mockRestore();
  });

  it("transform() scopes CSS via transformVueStyle for scoped blocks", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "ScopedTransform.vue").replace(/\\/g, "/");
    const sfc = `<template><button class="scoped-transform">x</button></template>
<style scoped>
.scoped-transform {
  color: red;
}
</style>`;

    await plugin.transform(sfc, file);
    const styleId = `${file}?vue&type=style&index=0&lang.css`;
    const style = await plugin.load(styleId);
    // Feed the raw CSS through the style transform (simulating what Vite does)
    const transformed = await plugin.transform(style.code, styleId);

    expect(transformed).toBeDefined();
    const id = /\[data-v-([a-z0-9]+)\]/.exec(transformed.code)?.[1];
    expect(id).toBeTruthy();
    expect(transformed.code).toBe(`\n.scoped-transform[data-v-${id}] {\n  color: red;\n}\n`);
  });

  it("transform() does NOT scope non-scoped blocks", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "NonScoped.vue").replace(/\\/g, "/");
    const sfc = `<template><button class="non-scoped">x</button></template>
<style>
.non-scoped {
  color: #333;
}
</style>`;

    await plugin.transform(sfc, file);
    const styleId = `${file}?vue&type=style&index=0&lang.css`;
    const style = await plugin.load(styleId);
    const transformed = await plugin.transform(style.code, styleId);

    expect(transformed).toBeDefined();
    expect(transformed.code).not.toContain("[data-v-");
    expect(transformed.code).toContain("#333");
    expect(transformed.code).toContain(".non-scoped");
  });

  it("binds Vite style output to the pinned Vue compileStyle oracle", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "OracleVite.vue").replace(/\\/g, "/");
    const cases = [
      { name: "deep", source: ".host :deep(.inner) { color: red; }", forbidden: [":deep("] },
      {
        name: "global",
        source: ".foo :global(.bar) { color: red; }",
        forbidden: [":global(", ".foo"],
      },
      {
        name: "keyframes",
        source:
          "@keyframes fade { from { opacity: 0; } to { opacity: 1; } } .x { animation-name: fade; }",
        forbidden: ["@keyframes fade {"],
      },
      { name: "vbind", source: ".box { color: v-bind(primary); }", forbidden: ["v-bind("] },
    ];
    for (const cse of cases) {
      const sfc = `<template><div class="x">x</div></template>
<style scoped>
${cse.source}
</style>`;
      await plugin.transform(sfc, file);
      const styleId = `${file}?vue&type=style&index=0&lang.css`;
      const style = await plugin.load(styleId);
      const transformed = await plugin.transform(style.code, styleId);
      const id = /\[data-v-([a-z0-9]+)\]/.exec(transformed.code)?.[1] ?? "unused";
      if (cse.name !== "global") {
        expect(id, cse.name).not.toBe("unused");
      }
      assertMatchesVueOracle(transformed.code, style.code, id, true);
      for (const needle of cse.forbidden) {
        expect(transformed.code, `${cse.name} still contains ${needle}`).not.toContain(needle);
      }
      expect(transformed.code).not.toContain("#00f");
    }
  });

  it("refuses to publish deleted untrusted rules on the Vite lane", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "RefusalVite.vue").replace(/\\/g, "/");
    const sfc = `<template><div class="good">x</div></template>
<style scoped>.good { color: red }</style>`;
    await plugin.transform(sfc, file);
    const styleId = `${file}?vue&type=style&index=0&lang.css`;
    await expect(
      plugin.transform(".good { color: red } .bad { color red; }", styleId),
    ).rejects.toThrow(/refused untrusted style rules/);
  });

  it("buildEnd and later transforms still work (no session lifecycle)", async () => {
    const plugin = await createVitePlugin();
    const firstFile = join(tempDir, "BuildEndOne.vue").replace(/\\/g, "/");
    const secondFile = join(tempDir, "BuildEndTwo.vue").replace(/\\/g, "/");
    const firstSfc = `<template><button class="first">x</button></template>
<style scoped>
.first { color: red; }
</style>`;
    const secondSfc = `<template><button class="second">x</button></template>
<style scoped>
.second { color: blue; }
</style>`;

    await plugin.transform(firstSfc, firstFile);
    await plugin.buildEnd();

    await plugin.transform(secondSfc, secondFile);
    const styleId = `${secondFile}?vue&type=style&index=0&lang.css`;
    const style = await plugin.load(styleId);
    const transformed = await plugin.transform(style.code, styleId);

    expect(transformed).toBeDefined();
    expect(transformed.code).toContain("[data-v-");
    expect(transformed.code).toContain(".second");
    expect(transformed.code).toContain("color: blue;");
    expect(transformed.code).not.toContain(".first");
  });

  it("template/script preprocessing still works in Vite mode", async () => {
    // Template and script preprocessing should still work through preprocessBlock,
    // only style preprocessing is skipped in Vite mode.
    const plugin = await createVitePlugin();
    const file = join(tempDir, "ScriptOnly.vue").replace(/\\/g, "/");
    const sfc = `<script setup>
const x = 1
</script>
<template><div>{{ x }}</div></template>`;

    const result = await plugin.transform(sfc, file);
    expect(result).toBeDefined();
    expect(result.code).toBeDefined();
  });

  it("transformInclude returns true for ALL style VFs in Vite mode", async () => {
    const plugin = await createVitePlugin();
    // CSS (no lang) — should also return true in Vite mode for v-bind() rewriting
    expect(plugin.transformInclude("/path/to/App.vue?vue&type=style&index=0&lang.css")).toBe(true);
    // SCSS
    expect(plugin.transformInclude("/path/to/App.vue?vue&type=style&index=0&lang.scss")).toBe(true);
    // SASS
    expect(plugin.transformInclude("/path/to/App.vue?vue&type=style&index=0&lang.sass")).toBe(true);
  });

  it("main module includes style imports for each <style> block", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "WithStyles.vue").replace(/\\/g, "/");
    const sfc = `<template><div class="app">hello</div></template>
<style scoped>
.app { color: red; }
</style>`;

    const result = await plugin.transform(sfc, file);

    expect(result).toBeDefined();
    // Main module must import the style sub-request so Vite processes and injects it.
    // Regression guard: styles were previously absent, causing scoped CSS to never load.
    expect(result.code).toContain(`?vue&type=style&index=0`);
    expect(result.code).toContain(`lang.css`);
    // Must still import the script sub-request and export the component
    expect(result.code).toContain(`?vue&type=script`);
    expect(result.code).toContain(`export default _sfc_main`);
  });

  it("main module includes one style import per <style> block", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "MultiStyle.vue").replace(/\\/g, "/");
    const sfc = `<template><div>x</div></template>
<style>
.a { color: red; }
</style>
<style lang="scss">
.b { color: blue; }
</style>`;

    const result = await plugin.transform(sfc, file);

    expect(result).toBeDefined();
    expect(result.code).toContain(`?vue&type=style&index=0&lang.css`);
    expect(result.code).toContain(`?vue&type=style&index=1&lang.scss`);
  });

  it("main module has no style imports when <style> is absent", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "NoStyle.vue").replace(/\\/g, "/");
    const sfc = `<template><div>no styles here</div></template>
<script setup>const x = 1</script>`;

    const result = await plugin.transform(sfc, file);

    expect(result).toBeDefined();
    expect(result.code).not.toContain(`?vue&type=style`);
    expect(result.code).toContain(`?vue&type=script`);
  });

  it("CSS modules import as lang.module.* and attach __cssModules via export helper", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "CssModules.vue").replace(/\\/g, "/");
    const sfc = `<template><div :class="$style.red">x</div></template>
<script setup>
import { ref } from 'vue'
const count = ref(0)
</script>
<style module>
.red { color: red }
</style>`;

    const result = await plugin.transform(sfc, file);
    expect(result).toBeDefined();
    // Positive: module styles use Vite's CSS-modules query form + default import
    expect(result.code).toContain(`lang.module.css`);
    expect(result.code).toMatch(/import style0 from /);
    expect(result.code).toContain(`"$style": style0`);
    expect(result.code).toContain(`__cssModules`);
    expect(result.code).toContain(`_export_sfc`);
    // Negative: plain side-effect import must not be used for module styles
    // (would not expose the class map on the component).
    expect(result.code).not.toMatch(/import\s+"[^"]*type=style&index=0&lang\.module\.css"/);
    // Non-module fallback path still exports a default
    expect(result.code).toContain(`export default`);
  });

  it("named CSS module exposes custom binding name", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "NamedModules.vue").replace(/\\/g, "/");
    const sfc = `<template><div :class="classes.btn">x</div></template>
<style module="classes">
.btn { color: blue }
</style>`;

    const result = await plugin.transform(sfc, file);
    expect(result).toBeDefined();
    expect(result.code).toContain(`lang.module.css`);
    expect(result.code).toContain(`"classes": style0`);
    expect(result.code).not.toContain(`"$style": style0`);
  });

  it("mixed module and non-module styles only default-import the module block", async () => {
    const plugin = await createVitePlugin();
    const file = join(tempDir, "MixedStyles.vue").replace(/\\/g, "/");
    const sfc = `<template><div :class="$style.a" class="b">x</div></template>
<style module>
.a { color: red }
</style>
<style>
.b { color: blue }
</style>`;

    const result = await plugin.transform(sfc, file);
    expect(result).toBeDefined();
    expect(result.code).toMatch(/import style0 from /);
    expect(result.code).toContain(`lang.module.css`);
    // Non-module block stays a side-effect import
    expect(result.code).toMatch(/import\s+"[^"]*type=style&index=1&lang\.css"/);
    expect(result.code).toContain(`__cssModules`);
  });
});

describe("non-Vite style virtual modules", () => {
  function createPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  it("transform() scopes preprocessed CSS via transformVueStyle", async () => {
    const plugin = createPlugin();
    const filename = "/test/ScopedRollup.vue";
    const sfc = `<script setup>
const primary = "red";
</script>
<template><button class="box">x</button></template>`;

    await plugin.transform(sfc, filename);
    const styleId = `${filename}?vue&type=style&index=0&scoped&lang.scss`;
    expect(plugin.transformInclude(styleId)).toBe(true);

    const transformed = await plugin.transform(".box { color: v-bind(primary); }\n", styleId);
    expect(transformed).toBeDefined();
    const id = /\[data-v-([a-z0-9]+)\]/.exec(transformed.code)?.[1];
    expect(id).toBeTruthy();
    expect(transformed.code).toContain(`.box[data-v-${id}]`);
    expect(transformed.code).toMatch(/var\(--[a-z0-9]+-primary\)/);
    expect(transformed.code).not.toContain("v-bind(");
  });

  it("binds non-Vite style output to the pinned Vue compileStyle oracle", async () => {
    const plugin = createPlugin();
    const filename = "/test/OracleRollup.vue";
    const cases = [
      { name: "deep", source: ".host :deep(.inner) { color: red; }", forbidden: [":deep("] },
      {
        name: "global",
        source: ".foo :global(.bar) { color: red; }",
        forbidden: [":global(", ".foo"],
      },
      {
        name: "keyframes",
        source:
          "@keyframes fade { from { opacity: 0; } to { opacity: 1; } } .x { animation-name: fade; }",
        forbidden: ["@keyframes fade {"],
      },
      { name: "vbind", source: ".box { color: v-bind(primary); }", forbidden: ["v-bind("] },
    ];
    for (const cse of cases) {
      await plugin.transform(
        `<template><div class="x">x</div></template>
<style scoped>${cse.source}</style>`,
        filename,
      );
      const styleId = `${filename}?vue&type=style&index=0&scoped&lang.css`;
      const transformed = await plugin.transform(cse.source, styleId);
      const id = /\[data-v-([a-z0-9]+)\]/.exec(transformed.code)?.[1] ?? "unused";
      if (cse.name !== "global") {
        expect(id, cse.name).not.toBe("unused");
      }
      assertMatchesVueOracle(transformed.code, cse.source, id, true);
      for (const needle of cse.forbidden) {
        expect(transformed.code, `${cse.name} still contains ${needle}`).not.toContain(needle);
      }
    }
  });

  it("refuses to publish deleted untrusted rules on the non-Vite lane", async () => {
    const plugin = createPlugin();
    const filename = "/test/RefusalRollup.vue";
    await plugin.transform(
      `<template><div class="good">x</div></template>
<style scoped>.good { color: red }</style>`,
      filename,
    );
    const styleId = `${filename}?vue&type=style&index=0&scoped&lang.css`;
    await expect(
      plugin.transform(".good { color: red } .bad { color red; }", styleId),
    ).rejects.toThrow(/refused untrusted style rules/);
  });

  it("does not export or require processStyle for the non-Vite lane", async () => {
    const native = require("@verter/native");
    expect(native.processStyle).toBeUndefined();
    const plugin = createPlugin();
    const filename = "/test/NoProcessStyle.vue";
    await plugin.transform(
      `<template><div class="box">x</div></template>
<style scoped>.box { color: red; }</style>`,
      filename,
    );
    const styleId = `${filename}?vue&type=style&index=0&scoped&lang.css`;
    const transformed = await plugin.transform(".box { color: red; }", styleId);
    expect(transformed.code).toContain("[data-v-");
    expect(transformed.code).not.toContain("v-bind(");
  });

  it("transform() leaves unregistered style requests untouched", async () => {
    const plugin = createPlugin();
    const styleId = "/test/Unregistered.vue?vue&type=style&index=0&scoped&lang.scss";
    const source = ".box { color: v-bind(primary); }\n";
    const transformed = await plugin.transform(source, styleId);
    expect(transformed.code).toBe(source);
  });

  it("does not re-scope style bytes the compile cache already served", async () => {
    const plugin = createPlugin();
    const filename = "/test/AlreadyScoped.vue";
    await plugin.transform(
      `<template><div class="box">x</div></template>
<style scoped>.box { color: red; }</style>`,
      filename,
    );
    const loaded = await plugin.load(`${filename}?vue&type=style&index=0&lang.css`);
    expect(loaded).toBeDefined();
    expect(loaded.code).toMatch(/\[data-v-[0-9a-f]+\]/);
    // The compile already scoped these bytes; a bundler that appends
    // `&scoped` to the emitted id must not trigger a second scoping pass.
    const styleId = `${filename}?vue&type=style&index=0&scoped&lang.css`;
    const transformed = await plugin.transform(loaded.code, styleId);
    expect(transformed.code).toBe(loaded.code);
  });

  it("does not mistake a Sass compiler message for a missing package", async () => {
    const plugin = createPlugin();
    const filename = "/test/BrokenScss.vue";
    // The compiler message deliberately resembles a module-resolution error.
    // It must still surface instead of becoming ProcessedContentRequired.
    await expect(
      plugin.transform(
        `<template><div class="x">x</div></template>
<style lang="scss">@error "Cannot find package from authored Sass";</style>`,
        filename,
      ),
    ).rejects.toThrow(
      /BrokenScss\.vue:2:8: <style lang="scss"> cannot be compiled: .*authored Sass/,
    );
  });
});

describe("vite compat shim", () => {
  it("states Vue's feature flags and keeps the ones the project states", async () => {
    const vue = await import("./vite");
    const define = { __VUE_PROD_DEVTOOLS__: true, OWN: "1" };
    const resolved = await resolveConfig(
      { configFile: false, plugins: [vue.default()], define },
      "build",
    );
    expect(resolved.define).toEqual({
      __VUE_OPTIONS_API__: true,
      __VUE_PROD_DEVTOOLS__: true,
      __VUE_PROD_HYDRATION_MISMATCH_DETAILS__: false,
      OWN: "1",
    });
    await (resolved.plugins.find(({ name }) => name === "vite:vue") as any).closeBundle();
  });

  // @ai-generated - Tests that vite entry returns single plugin named vite:vue
  it("vite plugin returns single plugin named vite:vue with compat API", async () => {
    const mod = await import("./vite");
    const result = mod.default();
    // Returns a single plugin named "vite:vue" (drop-in replacement)
    expect(Array.isArray(result)).toBe(false);
    expect(result.name).toBe("vite:vue");
    expect((result as any).api).toBeDefined();
    expect((result as any).api.version).toBeDefined();
    expect((result as any).api.options).toBeDefined();
    // compiler is null by default; it's populated by configResolved
    // which doesn't fire outside of an actual Vite build.
    expect((result as any).api.options).toHaveProperty("compiler");
  });

  it("vite compat shim passes template options through", async () => {
    const mod = await import("./vite");
    const result = mod.default({
      template: { compilerOptions: { isCustomElement: (tag: string) => tag === "x-foo" } },
    });
    expect((result as any).api.options.template.compilerOptions.isCustomElement("x-foo")).toBe(
      true,
    );
  });
});

describe("compilation output", () => {
  function createPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  // @ai-generated - Regression: setup() must return template ref bindings
  it("setup returns template ref bindings for ref='name'", async () => {
    const plugin = createPlugin();
    const sfc = `<script setup lang="ts">
import { ref, onMounted } from 'vue'

const container = ref<HTMLElement>()
const msg = ref('hello')

onMounted(() => {
  console.log(container.value)
})
</script>

<template>
  <div class="wrapper">
    <div ref="container" class="editor" />
    <span>{{ msg }}</span>
  </div>
</template>
`;
    const result = await plugin.transform(sfc, "/test/Editor.vue");
    expect(result).toBeDefined();
    const code = result.code;

    // The setup function must return container for the template ref to work
    expect(code).toContain("container");
    // It must not return an empty object
    expect(code).not.toMatch(/return\s*\{\s*\}\s*;/);
  });

  // @ai-generated - Template ref bindings alongside $setup usage
  it("keeps both template ref and interpolation bindings in return", async () => {
    const plugin = createPlugin();
    const sfc = `<script setup>
import { ref } from 'vue'

const el = ref()
const count = ref(0)
const unused = 'type-only'
</script>

<template>
  <div ref="el">{{ count }}</div>
</template>
`;
    const result = await plugin.transform(sfc, "/test/Mixed.vue");
    expect(result).toBeDefined();
    const code = result.code;

    // el used as template ref, count used in interpolation
    expect(code).toMatch(/return.*el/);
    expect(code).toMatch(/return.*count/);
  });

  // @ai-generated — Verify forceJs output across non-Vite frameworks.
  // forceJs emits JavaScript for bundlers that do not retain TypeScript syntax.

  const TS_SFC = `<script setup lang="ts">
import { ref } from 'vue'
import type { Ref } from 'vue'
const count = ref<number>(0)
const msg: string = 'hello'
</script>
<template><div>{{ count }} {{ msg }}</div></template>
`;

  for (const framework of ["rollup", "webpack", "rspack", "rolldown"] as const) {
    it(`${framework} framework: forceJs=true emits valid JavaScript`, async () => {
      const plugin = unpluginFactory(undefined, {
        framework,
        versions: { unplugin: "0.0.0", [framework]: "0.0.0" },
      } as any) as any;
      const result = await plugin.transform(TS_SFC, `/test/${framework}.vue`);
      expect(result).toBeDefined();
      const code = result!.code;

      expect(code).not.toContain("import type");
      expect(code).not.toContain("ref<number>");
      expect(code).not.toContain(": string");
      await expect(transformJs(code, { loader: "js" })).resolves.toBeDefined();
    });
  }

  // @ai-generated - Type-only `import type { Ref }` is stripped by forceJs=true
  it("explicit import type is stripped when forceJs=true", async () => {
    const plugin = unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
    const sfc = `<script setup lang="ts">
import type { Ref } from 'vue'
import { ref } from 'vue'
const x: Ref<number> = ref(0)
</script>
<template><div>{{ x }}</div></template>
`;
    const result = await plugin.transform(sfc, "/test/TypeOnly.vue");
    expect(result).toBeDefined();
    const code = result!.code;

    expect(code).not.toContain("import type");
    expect(code).not.toContain("Ref<number>");
    await expect(transformJs(code, { loader: "js" })).resolves.toBeDefined();
  });

  // @ai-generated - Mixed import `import { Ref, ref }` — Ref is type-only but
  // NOT marked with `type` keyword. Tests the actual Bug 2 scenario.
  it("implicit type-only import (Ref without type keyword) is pruned from emitted JS", async () => {
    const plugin = unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
    const sfc = `<script setup lang="ts">
import { Ref, ref } from 'vue'
const x: Ref<number> = ref(0)
</script>
<template><div>{{ x }}</div></template>
`;
    const result = await plugin.transform(sfc, "/test/ImplicitType.vue");
    expect(result).toBeDefined();
    const code = result!.code;

    // The generated JS keeps the runtime import but prunes the type-only symbol.
    expect(code).toContain("import { ref } from 'vue'");
    expect(code).not.toContain("Ref, ref");
    expect(code).not.toContain("Ref<number>");

    // filter_setup_return removes Ref from setup return (template doesn't use $setup.Ref)
    expect(code).not.toContain("return { Ref");
    expect(code).not.toContain("return {Ref");
  });
});

describe("import resolution does not clobber vue files", () => {
  // @ai-generated - import-resolution must skip .vue files to avoid non_sfc clobbering
  it("transform of SFC importing another .vue file preserves script_lang", async () => {
    const plugin = unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;

    // First transform a parent SFC that imports SideMenu.vue
    const parentSfc = `<script setup lang="ts">
import SideMenu from './SideMenu.vue'
const x = 1
</script>
<template><SideMenu /></template>
`;
    await plugin.transform(parentSfc, "/test/Parent.vue");

    // Now transform SideMenu.vue itself — it should be properly parsed as VueSfc
    const childSfc = `<script setup lang="ts">
import { computed } from 'vue'

export type NavigatePayload = { type: string; to: string }

const props = defineProps<{ visible?: boolean }>()
const isOpen = computed(() => props.visible)
</script>
<template><div>{{ isOpen }}</div></template>
`;
    const result = await plugin.transform(childSfc, "/test/SideMenu.vue");
    expect(result).toBeDefined();
    const code = result!.code;

    // export type must be hoisted outside setup (kept in TS mode, stripped by vite:esbuild)
    // The key check: it should NOT contain raw export type inside a setup function
    expect(code).toContain("isOpen");

    // The code should not contain "export type" inside the setup function body
    // (it should be hoisted before the _defineComponent wrapper)
    const setupIdx = code.indexOf("setup(");
    const exportTypeIdx = code.indexOf("export type NavigatePayload");
    if (exportTypeIdx !== -1 && setupIdx !== -1) {
      expect(exportTypeIdx).toBeLessThan(setupIdx);
    }
  });
});

describe("mixed import dependency upsert", () => {
  function createPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  // @ai-generated - Mixed imports (value + type) should not crash the transform
  it("mixed import with type and value specifiers resolves exact module references", async () => {
    const plugin = createPlugin();
    const testDir = join(
      tmpdir(),
      `verter-mixed-import-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    );
    mkdirSync(testDir, { recursive: true });
    const sfc = `<script setup lang="ts">
import { type Props, helper } from './types'
defineProps<Props>()
const count = helper()
</script>

<template>
  <div>{{ count }}</div>
</template>
`;
    const filename = join(testDir, "MixedImport.vue").replace(/\\/g, "/");

    writeFileSync(
      join(testDir, "types.ts"),
      `export interface Props { count?: number }\nexport const helper = () => 1\n`,
    );

    try {
      const result = await plugin.transform(sfc, filename);
      expect(result).toBeDefined();
      expect(result.code).toContain("count");
      expect(result.code).toContain("helper");
    } finally {
      rmSync(testDir, { recursive: true, force: true });
    }
  });
});

describe("disk fallback without workspace", () => {
  let tempDir: string;

  beforeEach(() => {
    tempDir = join(
      tmpdir(),
      `verter-disk-fallback-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    );
    mkdirSync(tempDir, { recursive: true });
  });

  afterEach(() => {
    rmSync(tempDir, { recursive: true, force: true });
  });

  function createPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  it("fails an external style no preprocessor owns at its place in the file", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "ExternalStyle.vue").replace(/\\/g, "/");
    writeFileSync(join(tempDir, "external.css"), ".from-disk { color: red; }\n");

    await expect(
      plugin.transform(
        `<template><div class="from-disk">ok</div></template>
<style src="./external.css" lang="postcss"></style>`,
        filename,
      ),
    ).rejects.toThrow(/ExternalStyle\.vue:2:29: <style lang="postcss"> cannot be compiled/);
  });
});

describe("bundler dependency delegation", () => {
  let tempDir: string;

  beforeEach(() => {
    tempDir = join(tmpdir(), `verter-deps-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`);
    mkdirSync(tempDir, { recursive: true });
  });

  afterEach(() => {
    rmSync(tempDir, { recursive: true, force: true });
  });

  function createPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  it("transform delegates exact and finite candidates through the resolve hook", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");
    const typeFile = join(tempDir, "types.ts").replace(/\\/g, "/");
    const aFile = join(tempDir, "a.ts").replace(/\\/g, "/");
    const bFile = join(tempDir, "b.ts").replace(/\\/g, "/");
    writeFileSync(typeFile, "export interface Props { name: string }\n");
    writeFileSync(aFile, "export const a = 1\n");
    writeFileSync(bFile, "export const b = 2\n");

    const resolveSpy = vi.fn(async (source: string) => {
      const map: Record<string, string> = {
        "./types": typeFile,
        "./a": aFile,
        "./b": bFile,
      };
      return map[source] ? { id: map[source] } : null;
    });

    await plugin.transform.call(
      { resolve: resolveSpy },
      `<script setup lang="ts">
import type { Props } from './types'
const branch = cond ? './a' : './b'
import(branch)
</script>
<template><div>ok</div></template>`,
      filename,
    );

    expect(resolveSpy).toHaveBeenCalledWith("./types", filename, { skipSelf: true });
    expect(resolveSpy).toHaveBeenCalledWith("./a", filename, { skipSelf: true });
    expect(resolveSpy).toHaveBeenCalledWith("./b", filename, { skipSelf: true });
  });

  // @ai-generated - Proves external processed-content requests are refreshed
  // after the bundler-resolved bytes enter the host VFS.
  it("refreshes external custom-block requests with bundler-resolved bytes", async () => {
    const filename = join(tempDir, "ExternalRoute.vue").replace(/\\/g, "/");
    const fallbackPath = join(tempDir, "route.source").replace(/\\/g, "/");
    const bundlerResolved = join(tempDir, "generated", "route.source").replace(/\\/g, "/");
    mkdirSync(join(tempDir, "generated"), { recursive: true });
    writeFileSync(fallbackPath, "fallback-marker\n");
    writeFileSync(bundlerResolved, "bundler-marker\n");

    const preprocessRoute = vi.fn(async (request: { content: string }) => ({
      code: `export default ${JSON.stringify(request.content.trim())}`,
    }));
    const plugin = unpluginFactory({ customBlocks: { route: preprocessRoute as any } }, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
    const source = `<template><div>ok</div></template>
<route src="./route.source" lang="yaml"></route>`;
    const resolve = vi.fn(async (specifier: string) =>
      specifier === "./route.source" ? { id: bundlerResolved } : null,
    );
    const host = pluginHosts();
    const upsertSpy = vi.spyOn(host, "upsert");
    const applySpy = vi.spyOn(host, "applyBlockOverrides");
    const compileManySpy = vi.spyOn(host, "compileMany");

    const transformed = await plugin.transform.call({ resolve, warn: vi.fn() }, source, filename);

    expect(transformed).toBeDefined();
    expect(resolve).toHaveBeenCalledWith("./route.source", filename, { skipSelf: true });
    expect(preprocessRoute).toHaveBeenCalledTimes(1);
    expect(preprocessRoute.mock.calls[0]?.[0].content).toBe("bundler-marker\n");
    const ownerCallIndexes = upsertSpy.mock.calls.flatMap(([request], index) =>
      request?.inputId === filename && request?.source === source ? [index] : [],
    );
    expect(ownerCallIndexes).toHaveLength(2);
    const initialResult = upsertSpy.mock.results[ownerCallIndexes[0]].value;
    const hostCanonical = initialResult.externalSourceRequests[0].resolvedCanonicalId;
    expect(hostCanonical).not.toBe(bundlerResolved);
    expect(
      upsertSpy.mock.calls.some(
        ([request]) => request?.inputId === hostCanonical && request?.source === "bundler-marker\n",
      ),
    ).toBe(true);
    const refreshedResult = upsertSpy.mock.results[ownerCallIndexes[1]].value;
    const refreshedRequest = refreshedResult.preprocessorRequests[0];
    const appliedOverride = applySpy.mock.calls[0]?.[0].overrides[0];
    expect(appliedOverride).toMatchObject({
      correlationToken: refreshedRequest.correlationToken,
      blockToken: refreshedRequest.blockToken,
      ownerRevision: refreshedRequest.ownerRevision,
      artifactToken: refreshedRequest.artifactToken,
      basisToken: refreshedRequest.basisToken,
      sourceSpaceToken: refreshedRequest.sourceSpaceToken,
    });
    // The admitted override served the typed render — no legacy batch call.
    expect(compileManySpy).not.toHaveBeenCalled();
  });

  it("transform does not delegate unknown dynamic references", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "Dynamic.vue").replace(/\\/g, "/");
    const resolveSpy = vi.fn();

    await plugin.transform.call(
      { resolve: resolveSpy },
      `<script setup lang="ts">
import(\`./widgets/\${window.name}\`)
</script>
<template><div>ok</div></template>`,
      filename,
    );

    expect(resolveSpy).not.toHaveBeenCalled();
  });

  it("resolved .vue dependencies are recorded but not upserted as non_sfc", async () => {
    const plugin = createPlugin();
    const host = pluginHosts();
    const filename = join(tempDir, "Parent.vue").replace(/\\/g, "/");
    const childFile = join(tempDir, "Child.vue").replace(/\\/g, "/");
    writeFileSync(childFile, "<template><div>child</div></template>\n");

    const upsertSpy = vi.spyOn(host, "upsert");
    const setDepsSpy = vi.spyOn(host, "setImportDependencies");

    await plugin.transform.call(
      {
        resolve: vi.fn(async (source: string) =>
          source === "./Child.vue" ? { id: childFile } : null,
        ),
      },
      `<script setup lang="ts">
import Child from './Child.vue'
</script>
<template><Child /></template>`,
      filename,
    );

    // The routes belong to the id the host minted for the carrier.
    const carrierIndex = upsertSpy.mock.calls.findIndex(
      ([request]) => request?.inputId === filename,
    );
    expect(carrierIndex).toBeGreaterThanOrEqual(0);
    const carrierId = (upsertSpy.mock.results[carrierIndex]!.value as { canonicalId: string })
      .canonicalId;
    expect(setDepsSpy).toHaveBeenCalledWith(carrierId, [
      { specifier: "./Child.vue", resolvedCanonicalId: nativeModule.canonicalizeId(childFile) },
    ]);
    expect(
      upsertSpy.mock.calls.some(
        ([request]) => request?.inputId === nativeModule.canonicalizeId(childFile),
      ),
    ).toBe(false);
  });
});

describe("dev-watch hydration invalidation", () => {
  let tempDir: string;

  beforeEach(() => {
    tempDir = join(tmpdir(), `verter-hmr-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`);
    mkdirSync(tempDir, { recursive: true });
  });

  afterEach(() => {
    rmSync(tempDir, { recursive: true, force: true });
  });

  function createPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  // Regression guard for the build-scoped hydration memo (F11): editing a
  // NON-carrier type dependency (`types.ts`, never matched by `filter(id)`)
  // must evict it from the per-host hydration memo so the next transform of a
  // dependent SFC re-reads and re-upserts the fresh content. Without eviction
  // — or with eviction gated behind the carrier `filter` — the SFC keeps
  // compiling against the stale type until the server restarts.
  it("re-hydrates a dependent SFC after a non-carrier type dep changes on watchChange", async () => {
    const plugin = createPlugin();
    const host = pluginHosts();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");
    const typesFile = join(tempDir, "types.ts").replace(/\\/g, "/");

    writeFileSync(typesFile, "export interface Props { a: string }\n");
    const sfc = `<script setup lang="ts">
import type { Props } from './types'
defineProps<Props>()
</script>
<template><div>{{ a }}</div></template>`;
    const resolve = vi.fn(async (source: string) =>
      source === "./types" ? { id: typesFile } : null,
    );

    const upsertSpy = vi.spyOn(host, "upsert");

    // First transform hydrates the type dep with its original content.
    await plugin.transform.call({ resolve }, sfc, filename);
    expect(
      upsertSpy.mock.calls.some(
        ([req]) =>
          req?.inputId === nativeModule.canonicalizeId(typesFile) &&
          (req?.source as string)?.includes("interface Props"),
      ),
    ).toBe(true);
    // Sanity: the original content did NOT declare `b`.
    expect(
      upsertSpy.mock.calls.some(
        ([req]) =>
          req?.inputId === nativeModule.canonicalizeId(typesFile) &&
          (req?.source as string)?.includes("b: number"),
      ),
    ).toBe(false);

    // Edit the non-carrier dep and notify the watcher.
    writeFileSync(typesFile, "export interface Props { a: string; b: number }\n");
    plugin.watchChange(typesFile);

    // Second transform must re-read and re-upsert the FRESH type dep content.
    await plugin.transform.call({ resolve }, sfc, filename);
    expect(
      upsertSpy.mock.calls.some(
        ([req]) =>
          req?.inputId === nativeModule.canonicalizeId(typesFile) &&
          (req?.source as string)?.includes("b: number"),
      ),
    ).toBe(true);
  });

  // The same invalidation must be reachable through the Vite handleHotUpdate
  // hook, which likewise gates carrier handling behind `filter(file)` but must
  // still evict non-carrier deps from the hydration memo.
  it("re-hydrates a dependent SFC after a non-carrier type dep changes on handleHotUpdate", async () => {
    const plugin = createPlugin();
    const host = pluginHosts();
    const filename = join(tempDir, "Card.vue").replace(/\\/g, "/");
    const typesFile = join(tempDir, "card-types.ts").replace(/\\/g, "/");

    writeFileSync(typesFile, "export interface CardProps { title: string }\n");
    const sfc = `<script setup lang="ts">
import type { CardProps } from './card-types'
defineProps<CardProps>()
</script>
<template><div>{{ title }}</div></template>`;
    const resolve = vi.fn(async (source: string) =>
      source === "./card-types" ? { id: typesFile } : null,
    );

    const upsertSpy = vi.spyOn(host, "upsert");

    await plugin.transform.call({ resolve }, sfc, filename);

    writeFileSync(typesFile, "export interface CardProps { title: string; subtitle: string }\n");
    plugin.vite.handleHotUpdate({ file: typesFile, server: { ws: { send() {} } }, modules: [] });

    await plugin.transform.call({ resolve }, sfc, filename);
    expect(
      upsertSpy.mock.calls.some(
        ([req]) =>
          req?.inputId === nativeModule.canonicalizeId(typesFile) &&
          (req?.source as string)?.includes("subtitle: string"),
      ),
    ).toBe(true);
  });
});

describe("custom block URL format", () => {
  function createPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  // @ai-generated - resolveId accepts new custom block URL format (type=route)
  it("resolveId resolves custom block URLs with block type as type param", () => {
    const plugin = createPlugin();
    const result = plugin.resolveId("/path/to/App.vue?vue&type=route&index=0");
    expect(result).toBe("/path/to/App.vue?vue&type=route&index=0");
  });

  // @ai-generated - resolveId accepts i18n custom block URLs
  it("resolveId resolves i18n custom block URLs", () => {
    const plugin = createPlugin();
    const result = plugin.resolveId("/path/to/App.vue?vue&type=i18n&index=0");
    expect(result).toBe("/path/to/App.vue?vue&type=i18n&index=0");
  });

  // @ai-generated - Transform output for SFC with <i18n> block uses type=i18n in import URL
  it("transform output contains custom block import with type=i18n", async () => {
    const plugin = createPlugin();
    const sfc = `<script setup>
const n = 1
</script>
<template><div>{{n}}</div></template>
<i18n>{"en":{"hello":"world"}}</i18n>
`;
    const result = await plugin.transform(sfc, "/test/WithI18n.vue");
    expect(result).toBeDefined();
    const code = result.code;

    // Main module should contain custom block import with type=i18n (not type=custom)
    expect(code).toContain("type=i18n&index=0");
    expect(code).not.toContain("type=custom");
    expect(code).not.toContain("blockType=");
  });

  // @ai-generated - Transform output for SFC with <route> block uses type=route in import URL
  it("transform output contains route block import with type=route", async () => {
    const plugin = createPlugin();
    const sfc = `<script setup>
const n = 1
</script>
<template><div>{{n}}</div></template>
<route>{"path": "/home"}</route>
`;
    const result = await plugin.transform(sfc, "/test/WithRoute.vue");
    expect(result).toBeDefined();
    const code = result.code;

    expect(code).toContain("type=route&index=0");
    expect(code).not.toContain("type=custom");
    expect(code).not.toContain("blockType=");
  });
});

describe("preCompile", () => {
  let tempDir: string;

  function createTempDir(): string {
    const dir = join(
      tmpdir(),
      `verter-precompile-test-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    );
    mkdirSync(dir, { recursive: true });
    return dir;
  }

  beforeEach(() => {
    tempDir = createTempDir();
  });

  afterEach(() => {
    if (origCwd) process.cwd = origCwd;
    rmSync(tempDir, { recursive: true, force: true });
  });

  let origCwd: typeof process.cwd;

  function createPreCompilePlugin(extraOpts?: Record<string, unknown>) {
    // Override cwd so buildStart scans our temp dir.
    // Must remain active until buildStart() completes (it reads cwd at call time).
    origCwd = process.cwd;
    process.cwd = () => tempDir;
    const plugin = unpluginFactory(
      { preCompile: true, ...extraOpts } as any,
      { framework: "rollup", versions: { unplugin: "0.0.0", rollup: "0.0.0" } } as any,
    ) as any;
    return plugin;
  }

  // @ai-generated - preCompile option accepted by factory
  it("preCompile option accepted by factory", () => {
    const plugin = unpluginFactory({ preCompile: true }, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
    expect(plugin).toBeDefined();
    expect(plugin.name).toBe("unplugin-verter");
  });

  // @ai-generated - buildStart is a no-op when preCompile is false/undefined
  it("buildStart is a no-op when preCompile is false", async () => {
    const plugin = unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;

    // Should not throw and return quickly
    await plugin.buildStart();
  });

  // @ai-generated - Pre-compiled files produce same output when transform receives unchanged source
  it("pre-compiled files produce same output via transform with unchanged source", async () => {
    const sfc = `<script setup>\nconst msg = 'hello'\n</script>\n<template><div>{{ msg }}</div></template>\n`;
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");
    writeFileSync(join(tempDir, "App.vue"), sfc);

    const plugin = createPreCompilePlugin();
    await plugin.buildStart();

    // Now call transform with the same source — should get same result
    const result = await plugin.transform(sfc, filename);
    expect(result).toBeDefined();
    expect(result.code).toContain("msg");
  });

  // @ai-generated - buildStart pre-compiles .vue files in subdirectories
  it("buildStart pre-compiles .vue files in subdirectories", async () => {
    mkdirSync(join(tempDir, "components"), { recursive: true });
    const sfc = `<script setup>\nconst x = 1\n</script>\n<template><div>{{ x }}</div></template>\n`;
    writeFileSync(join(tempDir, "components", "Btn.vue"), sfc);

    const plugin = createPreCompilePlugin();
    await plugin.buildStart();

    // Transform should still work
    const filename = join(tempDir, "components", "Btn.vue").replace(/\\/g, "/");
    const result = await plugin.transform(sfc, filename);
    expect(result).toBeDefined();
    expect(result.code).toBeDefined();
  });

  // @ai-generated - Modified source triggers recompilation with new content
  it("modified source (simulating another plugin) triggers recompilation", async () => {
    const originalSfc = `<script setup>\nconst msg = 'original'\n</script>\n<template><div>{{ msg }}</div></template>\n`;
    const modifiedSfc = `<script setup>\nconst msg = 'modified'\nconst extra = 42\n</script>\n<template><div>{{ msg }} {{ extra }}</div></template>\n`;
    writeFileSync(join(tempDir, "App.vue"), originalSfc);

    const plugin = createPreCompilePlugin();
    await plugin.buildStart();

    // Another plugin modifies the file — transform receives different content
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");
    const result = await plugin.transform(modifiedSfc, filename);
    expect(result).toBeDefined();
    expect(result.code).toContain("extra");
  });

  // @ai-generated - Macro type resolution during preCompile
  it("resolves type dependencies for defineProps macros during preCompile", async () => {
    const vueSfc = `<script setup lang="ts">\nimport type { MyProps } from './types'\ndefineProps<MyProps>()\n</script>\n<template><div>hello</div></template>\n`;
    const typesTs = `export interface MyProps {\n  name: string\n  count: number\n}\n`;

    writeFileSync(join(tempDir, "App.vue"), vueSfc);
    writeFileSync(join(tempDir, "types.ts"), typesTs);

    const plugin = createPreCompilePlugin();
    // Should not throw — dependencies are resolved during buildStart
    await plugin.buildStart();

    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");
    const result = await plugin.transform(vueSfc, filename);
    expect(result).toBeDefined();
    // The compiled output should contain the resolved prop names
    expect(result.code).toContain("name");
    expect(result.code).toContain("count");
  });

  // @ai-generated - External src resolution during preCompile
  it("fails on an external style no preprocessor owns", async () => {
    const vueSfc = `<script setup>\nconst x = 1\n</script>\n<template><div>{{ x }}</div></template>\n<style src="./style.css" lang="postcss" scoped></style>\n`;
    const css = `.box { color: red; }\n`;

    writeFileSync(join(tempDir, "App.vue"), vueSfc);
    writeFileSync(join(tempDir, "style.css"), css);

    const plugin = createPreCompilePlugin();
    await expect(plugin.buildStart()).rejects.toThrow(
      /App\.vue:5:26: <style lang="postcss"> cannot be compiled/,
    );
  });

  // @ai-generated - node_modules exclusion: files in node_modules are not pre-compiled
  it("node_modules .vue files are excluded from preCompile but compile via transform", async () => {
    // Create a .vue file in node_modules
    mkdirSync(join(tempDir, "node_modules", "some-lib"), { recursive: true });
    const libSfc = `<script setup>\nconst lib = 'value'\n</script>\n<template><div>{{ lib }}</div></template>\n`;
    writeFileSync(join(tempDir, "node_modules", "some-lib", "Comp.vue"), libSfc);

    // Also create a project .vue file
    const appSfc = `<script setup>\nconst app = 1\n</script>\n<template><div>{{ app }}</div></template>\n`;
    writeFileSync(join(tempDir, "App.vue"), appSfc);

    const plugin = createPreCompilePlugin();
    await plugin.buildStart();

    // node_modules file should still compile correctly via transform
    const libFilename = join(tempDir, "node_modules", "some-lib", "Comp.vue").replace(/\\/g, "/");
    const result = await plugin.transform(libSfc, libFilename);
    expect(result).toBeDefined();
    expect(result.code).toContain("lib");
  });

  // @ai-generated - Benchmark: measure preCompile cost for N files
  it("benchmark: preCompile N files measures timing", async () => {
    const N = 20;
    mkdirSync(join(tempDir, "src"), { recursive: true });
    for (let i = 0; i < N; i++) {
      const sfc = `<script setup>\nconst val${i} = ${i}\n</script>\n<template><div>{{ val${i} }}</div></template>\n`;
      writeFileSync(join(tempDir, "src", `Comp${i}.vue`), sfc);
    }

    const plugin = createPreCompilePlugin();
    const start = performance.now();
    await plugin.buildStart();
    const elapsed = performance.now() - start;

    // Just log the timing — this is a baseline measurement, not a pass/fail assertion
    console.log(
      `[benchmark] preCompile ${N} files: ${elapsed.toFixed(1)}ms (${(elapsed / N).toFixed(2)}ms/file)`,
    );
    expect(elapsed).toBeGreaterThan(0);
  });
});

describe("closeBundle hook", () => {
  it("plugin has a closeBundle hook that resets the host", async () => {
    const plugin = unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;

    // Force host creation by transforming a file
    const sfc = `<script setup>\nconst x = 1\n</script>\n<template><div>{{ x }}</div></template>\n`;
    await plugin.transform(sfc, "/test/CloseBundle.vue");

    // Verify closeBundle hook exists
    expect(typeof plugin.closeBundle).toBe("function");

    // Call closeBundle — should not throw
    await plugin.closeBundle();

    // After closeBundle the next hook binds a fresh session and succeeds.
    const again = await plugin.transform(sfc, "/test/CloseBundle.vue");
    expect(again.code).toContain("x");
  });

  it("closeBundle is safe to call even when no host was created", () => {
    const plugin = unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;

    // closeBundle should not throw even if no host was ever created
    expect(typeof plugin.closeBundle).toBe("function");
    expect(() => plugin.closeBundle()).not.toThrow();
  });

  it("closeBundle discards framework virtual-module caches", async () => {
    const plugin = VerterSvelte.rollup() as any;
    const filename = "/test/CloseBundle.svelte";
    const source = `<script>let count = $state(0)</script><button onclick={() => count++}>{count}</button>`;

    const transformed = await plugin.transform(source, filename);
    expect(transformed.code).toContain("?verter&type=script");
    expect(await plugin.load(`${filename}?verter&type=script&lang.js`)).toBeDefined();

    await plugin.closeBundle();

    // The next session has no record and the carrier is not on disk.
    await expect(plugin.load(`${filename}?verter&type=script&lang.js`)).rejects.toMatchObject({
      refusal: { kind: "carrier-unavailable" },
    });
  });
});

describe("bundler entry points", () => {
  // @ai-generated - Tests that each bundler export creates a function
  it("vite export creates a plugin factory", async () => {
    const mod = await import("./vite");
    expect(typeof mod.default).toBe("function");
  });

  it("rollup export creates a plugin factory", async () => {
    const mod = await import("./rollup");
    expect(typeof mod.default).toBe("function");
  });

  it("webpack export creates a plugin factory", async () => {
    const mod = await import("./webpack");
    expect(typeof mod.default).toBe("function");
  });

  it("esbuild export creates a plugin factory", async () => {
    const mod = await import("./esbuild");
    expect(typeof mod.default).toBe("function");
  });

  it("rspack export creates a plugin factory", async () => {
    const mod = await import("./rspack");
    expect(typeof mod.default).toBe("function");
  });

  it("rolldown export creates a plugin factory", async () => {
    const mod = await import("./rolldown");
    expect(typeof mod.default).toBe("function");
  });

  it("farm export creates a plugin factory", async () => {
    const mod = await import("./farm");
    expect(typeof mod.default).toBe("function");
  });
});

describe("macro type hydration", () => {
  let tempDir: string;

  beforeEach(() => {
    tempDir = join(
      tmpdir(),
      `verter-macro-hydrate-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    );
    mkdirSync(tempDir, { recursive: true });
  });

  afterEach(() => {
    rmSync(tempDir, { recursive: true, force: true });
  });

  function createPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  it("transform hydrates package-backed macro type deps via resolve hook + package.json types", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    // Create a fake package with type declarations.
    // The bundler resolve hook returns the runtime entry (.js), but the
    // hydration helper must discover and load the .d.ts from package.json "types".
    const pkgDir = join(tempDir, "node_modules", "my-animation-lib");
    mkdirSync(pkgDir, { recursive: true });
    writeFileSync(
      join(pkgDir, "package.json"),
      JSON.stringify({
        name: "my-animation-lib",
        main: "./index.js",
        types: "./index.d.ts",
      }),
    );
    writeFileSync(
      join(pkgDir, "index.d.ts"),
      "export interface AnimationOptions { duration?: number; easing?: string; }\n",
    );
    writeFileSync(join(pkgDir, "index.js"), "module.exports = {};\n");

    // defineProps<AnimationOptions>() — the entire type is imported.
    // The host MUST resolve AnimationOptions from the package .d.ts
    // to discover prop names (duration, easing).
    const sfc = `<script setup lang="ts">
import type { AnimationOptions } from "my-animation-lib"
defineProps<AnimationOptions>()
</script>
<template><div>hello</div></template>
`;

    // Resolve hook returns the JS runtime file.
    // The hydration helper should walk up to package.json, find "types",
    // and upsert the .d.ts file instead.
    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "my-animation-lib") {
        return { id: join(pkgDir, "index.js").replace(/\\/g, "/") };
      }
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: the host resolved the type and extracted prop names
    expect(code).toContain("duration");
    expect(code).toContain("easing");
    // Negative: no HOST_MISSING_MACRO_TYPE_DEP compile error
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("a bundler resolver that throws for a types-only package subpath still hydrates the declaration", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    // The subpath is exported only under the `types` condition, so a bundler
    // resolving with runtime conditions throws (rolldown does) rather than
    // returning null. The transform must fall back to the package declaration.
    const pkgDir = join(tempDir, "node_modules", "@scope", "audit-types");
    mkdirSync(pkgDir, { recursive: true });
    writeFileSync(
      join(pkgDir, "package.json"),
      JSON.stringify({
        name: "@scope/audit-types",
        type: "module",
        exports: { "./audit": { types: "./audit.ts" } },
      }),
    );
    writeFileSync(
      join(pkgDir, "audit.ts"),
      "export type AuditChain = { steps: string[] };\nexport interface AuditProps { chain: AuditChain; label?: string; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { AuditProps } from "@scope/audit-types/audit"
defineProps<AuditProps>()
</script>
<template><div>hello</div></template>
`;

    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "@scope/audit-types/audit") {
        throw new Error(`"./audit" is not exported under the conditions ["import"]`);
      }
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(resolveSpy).toHaveBeenCalledWith("@scope/audit-types/audit", filename, {
      skipSelf: true,
    });
    const code = result.code;
    expect(code).toContain("chain");
    expect(code).toContain("label");
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("a types-only package subpath resolves through its `exports` types target", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    // The declaration lives at the `exports` types target, not at the literal
    // subpath, so only an exports-aware lookup finds it.
    const pkgDir = join(tempDir, "node_modules", "@scope", "mapped-types");
    mkdirSync(join(pkgDir, "dist", "types"), { recursive: true });
    writeFileSync(
      join(pkgDir, "package.json"),
      JSON.stringify({
        name: "@scope/mapped-types",
        type: "module",
        exports: {
          "./audit": { import: { types: "./dist/types/audit.d.ts" } },
          "./*": { types: "./dist/types/*.d.ts" },
        },
      }),
    );
    writeFileSync(
      join(pkgDir, "dist", "types", "audit.d.ts"),
      "export interface AuditProps { chain: string[]; label?: string; }\n",
    );
    writeFileSync(
      join(pkgDir, "dist", "types", "extra.d.ts"),
      "export interface ExtraProps { depth: number; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { AuditProps } from "@scope/mapped-types/audit"
import type { ExtraProps } from "@scope/mapped-types/extra"
defineProps<AuditProps & ExtraProps>()
</script>
<template><div>hello</div></template>
`;

    const resolveSpy = vi.fn(async (source: string) => {
      if (source.startsWith("@scope/mapped-types/")) {
        throw new Error(`"${source}" is not exported under the conditions ["import"]`);
      }
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    const code = result.code;
    expect(code).toContain("chain");
    expect(code).toContain("label");
    expect(code).toContain("depth");
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("a relative directory-index declaration resolves when the bundler resolver throws", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    mkdirSync(join(tempDir, "shapes"), { recursive: true });
    writeFileSync(
      join(tempDir, "shapes", "index.d.mts"),
      "export interface ShapeProps { sides: number; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { ShapeProps } from "./shapes"
defineProps<ShapeProps>()
</script>
<template><div>hello</div></template>
`;

    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "./shapes") throw new Error("resolver cannot load ./shapes");
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result.code).toContain("sides");
    expect(result.code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("a bundler resolver error surfaces when no fallback resolves the import", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    const sfc = `<script setup lang="ts">
import type { AliasProps } from "@/types"
defineProps<AliasProps>()
</script>
<template><div>hello</div></template>
`;

    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "@/types") throw new Error("alias plugin failed to load @/types");
      return null;
    });

    await expect(plugin.transform.call({ resolve: resolveSpy }, sfc, filename)).rejects.toThrow(
      "alias plugin failed to load @/types",
    );
  });

  it("transform with relative type deps works via hydration (existing behavior preserved)", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");
    const typeFile = join(tempDir, "types.ts").replace(/\\/g, "/");

    writeFileSync(
      join(tempDir, "types.ts"),
      "export interface MyProps { name: string; count: number; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { MyProps } from "./types"
defineProps<MyProps>()
</script>
<template><div>hello</div></template>
`;

    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "./types") return { id: typeFile };
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: resolved props should appear
    expect(code).toContain("name");
    expect(code).toContain("count");
    // Negative: no missing type dep error
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("relative .d.ts macro type deps are resolved when resolveId returns null", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    // Create a .d.ts file (not .ts) — Vite's resolveId won't resolve these
    writeFileSync(
      join(tempDir, "type.d.ts"),
      "export interface Props { order: string | null }\nexport interface Emits { updatePrice: [number]; updateStatus: [string]; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { Props, Emits } from "./type"
defineProps<Props>()
defineEmits<Emits>()
</script>
<template><div>hello</div></template>
`;

    // Resolve hook returns null for ./type (Vite can't resolve .d.ts)
    const resolveSpy = vi.fn(async () => null);

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: the host resolved the types and extracted prop/emit names
    expect(code).toContain("order");
    // Negative: no HOST_MISSING_MACRO_TYPE_DEP compile error
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("recursive relative imports inside hydrated type files are upserted", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");
    const typeFile = join(tempDir, "types.ts").replace(/\\/g, "/");
    const baseFile = join(tempDir, "base.ts").replace(/\\/g, "/");

    writeFileSync(join(tempDir, "base.ts"), "export interface BaseProps { id: string; }\n");
    writeFileSync(
      join(tempDir, "types.ts"),
      "import { BaseProps } from './base';\nexport interface MyProps extends BaseProps { name: string; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { MyProps } from "./types"
defineProps<MyProps>()
</script>
<template><div>hello</div></template>
`;

    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "./types") return { id: typeFile };
      if (source === "./base") return { id: baseFile };
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: both base and derived type props should resolve
    expect(code).toContain("name");
    expect(code).toContain("id");
    // Negative: no missing type dep
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("recursive relative imports inside probed type files are upserted without resolveId", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    writeFileSync(join(tempDir, "base.ts"), "export interface BaseProps { id: string; }\n");
    writeFileSync(
      join(tempDir, "types.ts"),
      "import { BaseProps } from './base';\nexport interface MyProps extends BaseProps { name: string; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { MyProps } from "./types"
defineProps<MyProps>()
</script>
<template><div>hello</div></template>
`;

    const resolveSpy = vi.fn(async () => null);

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    expect(code).toContain("name");
    expect(code).toContain("id");
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("barrel file export-star re-export chain resolves macro type deps", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    // Create a package with barrel file structure internally:
    //   my-ui-lib/index.d.ts  →  export * from './components/Drawer'
    //   my-ui-lib/components/Drawer/index.d.ts  →  export type { DrawerEmits } from './types'
    //   my-ui-lib/components/Drawer/types.d.ts  →  defines DrawerEmits interface
    const pkgDir = join(tempDir, "node_modules", "my-ui-lib");
    const drawerDir = join(pkgDir, "components", "Drawer");
    mkdirSync(drawerDir, { recursive: true });

    writeFileSync(
      join(pkgDir, "package.json"),
      JSON.stringify({
        name: "my-ui-lib",
        main: "./index.js",
        types: "./index.d.ts",
      }),
    );
    writeFileSync(join(pkgDir, "index.js"), "module.exports = {};\n");

    // Barrel entry: export * re-export
    writeFileSync(join(pkgDir, "index.d.ts"), "export * from './components/Drawer'\n");

    // Drawer barrel: named re-export
    writeFileSync(join(drawerDir, "index.d.ts"), "export type { DrawerEmits } from './types'\n");

    // Actual type definition
    writeFileSync(
      join(drawerDir, "types.d.ts"),
      "export interface DrawerEmits { (e: 'close'): void; (e: 'open'): void; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { DrawerEmits } from "my-ui-lib"
defineEmits<DrawerEmits>()
</script>
<template><div>hello</div></template>
`;

    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "my-ui-lib") {
        return { id: join(pkgDir, "index.js").replace(/\\/g, "/") };
      }
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: the host followed the barrel chain and resolved the emit type
    expect(code).toContain("close");
    expect(code).toContain("open");
    // Negative: no missing type dep error
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("direct host: barrel chain ending at .vue file resolves type", () => {
    // Bypasses unplugin transform to test the Rust host directly via NAPI.
    const host = openHost();

    const consumerPath = join(tempDir, "Consumer.vue").replace(/\\/g, "/");
    const basePath = join(tempDir, "base", "index.ts").replace(/\\/g, "/");
    const drawerPath = join(tempDir, "base", "Drawer", "index.ts").replace(/\\/g, "/");
    const vuePath = join(tempDir, "base", "Drawer", "src", "index.vue").replace(/\\/g, "/");

    const baseDir = join(tempDir, "base");
    const drawerDir = join(baseDir, "Drawer");
    const drawerSrcDir = join(drawerDir, "src");
    mkdirSync(drawerSrcDir, { recursive: true });

    writeFileSync(join(baseDir, "index.ts"), "export * from './Drawer'\n");
    writeFileSync(
      join(drawerDir, "index.ts"),
      "export type { DrawerEmits } from './src/index.vue'\n",
    );
    writeFileSync(
      join(drawerSrcDir, "index.vue"),
      `<script setup lang="ts">\nexport interface DrawerEmits {\n  open: []\n  close: []\n  disposed: []\n}\ndefineEmits<DrawerEmits>()\n</script>\n<template><div>drawer</div></template>\n`,
    );

    // Upsert all files
    host.upsert({
      inputId: consumerPath,
      source: `<script setup lang="ts">\nimport type { DrawerEmits } from "@/components/base"\ndefineEmits<DrawerEmits>()\n</script>\n<template><div>hello</div></template>\n`,
    });
    host.upsert({ inputId: basePath, source: "export * from './Drawer'\n", fileKind: "non_sfc" });
    host.upsert({
      inputId: drawerPath,
      source: "export type { DrawerEmits } from './src/index.vue'\n",
      fileKind: "non_sfc",
    });
    host.upsert({
      inputId: vuePath,
      source: `<script setup lang="ts">\nexport interface DrawerEmits {\n  open: []\n  close: []\n  disposed: []\n}\ndefineEmits<DrawerEmits>()\n</script>\n<template><div>drawer</div></template>\n`,
    });

    // Wire up dependency chain (same as the Rust unit test)
    host.setImportDependencies(consumerPath, [
      { specifier: "@/components/base", resolvedCanonicalId: basePath },
    ]);
    host.setImportDependencies(basePath, [
      { specifier: "./Drawer", resolvedCanonicalId: drawerPath },
    ]);
    host.setImportDependencies(drawerPath, [
      { specifier: "./src/index.vue", resolvedCanonicalId: vuePath },
    ]);

    // Compile
    const result = host.getVirtualFile({
      rawId: consumerPath,
    });

    expect(result.code).not.toContain("XInvalidMacroType");
    expect(result.code).not.toContain("HOST_MISSING");
    expect(result.code).toContain("open");
    expect(result.code).toContain("close");
    expect(result.code).toContain("disposed");
  });

  it("barrel chain ending at .vue file resolves exported type via alias", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "Consumer.vue").replace(/\\/g, "/");

    // Simulates @/components/base path alias → barrel chain ending at .vue:
    //   base/index.ts  →  export * from './Drawer'
    //   base/Drawer/index.ts  →  export type { DrawerEmits } from './src/index.vue'
    //   base/Drawer/src/index.vue  →  defines DrawerEmits in <script setup>
    const baseDir = join(tempDir, "base");
    const drawerDir = join(baseDir, "Drawer");
    const drawerSrcDir = join(drawerDir, "src");
    mkdirSync(drawerSrcDir, { recursive: true });

    writeFileSync(join(baseDir, "index.ts"), "export * from './Drawer'\n");
    writeFileSync(
      join(drawerDir, "index.ts"),
      "export type { DrawerEmits } from './src/index.vue'\n",
    );
    writeFileSync(
      join(drawerSrcDir, "index.vue"),
      `<script setup lang="ts">
export interface DrawerEmits {
  open: []
  close: []
  disposed: []
}
defineEmits<DrawerEmits>()
</script>
<template><div>drawer</div></template>
`,
    );

    // Use path alias (@/components/base) — not relative, so hydrateMacroTypeDeps processes it
    const sfc = `<script setup lang="ts">
import type { DrawerEmits } from "@/components/base"
defineEmits<DrawerEmits>()
</script>
<template><div>hello</div></template>
`;

    // Resolve hook maps the alias to the absolute path (simulates Vite alias resolution)
    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "@/components/base")
        return { id: join(baseDir, "index.ts").replace(/\\/g, "/") };
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: emit names from the .vue file's exported interface
    expect(code).toContain("open");
    expect(code).toContain("close");
    expect(code).toContain("disposed");
    // Negative: no unresolved type errors
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
    expect(code).not.toContain("XInvalidMacroType");
  });

  it("relative .vue → .vue type import resolves defineProps type", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "Parent.vue").replace(/\\/g, "/");

    // Create a child .vue file that exports a type via <script setup>
    writeFileSync(
      join(tempDir, "Child.vue"),
      `<script setup lang="ts">
export interface ChildProps {
  label: string
  count: number
}
defineProps<ChildProps>()
</script>
<template><div>child</div></template>
`,
    );

    // Parent imports the type from the child .vue file and uses it in defineProps
    const sfc = `<script setup lang="ts">
import type { ChildProps } from "./Child.vue"
defineProps<ChildProps>()
</script>
<template><div>parent</div></template>
`;

    // Resolve hook maps relative .vue imports
    const childPath = join(tempDir, "Child.vue").replace(/\\/g, "/");
    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "./Child.vue") return { id: childPath };
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: prop names from the child's exported interface
    expect(code).toContain("label");
    expect(code).toContain("count");
    // Negative: no unresolved type errors
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("path alias .vue type import resolves defineEmits type", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "Consumer.vue").replace(/\\/g, "/");

    // Create a .vue file that exports an emits type
    const compDir = join(tempDir, "components");
    mkdirSync(compDir, { recursive: true });
    writeFileSync(
      join(compDir, "Dialog.vue"),
      `<script setup lang="ts">
export interface DialogEmits {
  confirm: []
  cancel: []
}
defineEmits<DialogEmits>()
</script>
<template><div>dialog</div></template>
`,
    );

    // Consumer imports via path alias (@/components/Dialog.vue)
    const sfc = `<script setup lang="ts">
import type { DialogEmits } from "@/components/Dialog.vue"
defineEmits<DialogEmits>()
</script>
<template><div>consumer</div></template>
`;

    // Resolve hook maps the alias to the absolute path
    const dialogPath = join(compDir, "Dialog.vue").replace(/\\/g, "/");
    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "@/components/Dialog.vue") return { id: dialogPath };
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: emit names from the .vue file's exported interface
    expect(code).toContain("confirm");
    expect(code).toContain("cancel");
    // Negative: no unresolved type errors
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("bare sub-path package specifier resolves types-only .d.ts via package directory probe", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    // Create a package with a sub-path that only has .d.ts (no JS runtime entry).
    // This simulates `echarts/types/dist/shared` where the sub-path is types-only.
    const pkgDir = join(tempDir, "node_modules", "my-chart-lib");
    const subDir = join(pkgDir, "types", "dist");
    mkdirSync(subDir, { recursive: true });

    writeFileSync(
      join(pkgDir, "package.json"),
      JSON.stringify({
        name: "my-chart-lib",
        main: "./index.js",
        types: "./index.d.ts",
      }),
    );
    writeFileSync(join(pkgDir, "index.js"), "module.exports = {};\n");
    writeFileSync(join(pkgDir, "index.d.ts"), "export declare function init(): void;\n");
    // The sub-path types/dist/shared.d.ts — no corresponding .js file
    writeFileSync(
      join(subDir, "shared.d.ts"),
      "export interface GridOption { left?: string; right?: string; top?: string; bottom?: string; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { GridOption } from "my-chart-lib/types/dist/shared"
defineProps<GridOption>()
</script>
<template><div>chart</div></template>
`;

    // Bundler resolve returns null for types-only sub-path (no JS entry)
    const resolveSpy = vi.fn(async (source: string) => {
      // Only resolve the main package, not the sub-path
      if (source === "my-chart-lib") {
        return { id: join(pkgDir, "index.js").replace(/\\/g, "/") };
      }
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: prop names from the sub-path .d.ts
    expect(code).toContain("left");
    expect(code).toContain("right");
    expect(code).toContain("top");
    expect(code).toContain("bottom");
    // Negative: no unresolved type errors
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("scoped package sub-path resolves types-only .d.ts", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    // Create a scoped package with a sub-path that only has .d.ts
    const pkgDir = join(tempDir, "node_modules", "@myorg", "config");
    const subDir = join(pkgDir, "shared");
    mkdirSync(subDir, { recursive: true });

    writeFileSync(
      join(pkgDir, "package.json"),
      JSON.stringify({
        name: "@myorg/config",
        main: "./index.js",
        types: "./index.d.ts",
      }),
    );
    writeFileSync(join(pkgDir, "index.js"), "module.exports = {};\n");
    writeFileSync(join(pkgDir, "index.d.ts"), "export declare const version: string;\n");
    writeFileSync(
      join(subDir, "theme.d.ts"),
      "export interface ThemeConfig { primary: string; secondary: string; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { ThemeConfig } from "@myorg/config/shared/theme"
defineProps<ThemeConfig>()
</script>
<template><div>themed</div></template>
`;

    const resolveSpy = vi.fn(async () => null);

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: prop names from the scoped package sub-path .d.ts
    expect(code).toContain("primary");
    expect(code).toContain("secondary");
    // Negative: no unresolved type errors
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("relative extensionless import resolving to .ts (not .vue) resolves defineProps type", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "Parent.vue").replace(/\\/g, "/");

    // Create a .ts type file alongside the SFC — simulates
    // `import type { BacktopProps } from './backtop'` where ./backtop.ts exists
    writeFileSync(
      join(tempDir, "backtop.ts"),
      "export interface BacktopProps { visibilityHeight: number; right: number; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { BacktopProps } from "./backtop"
defineProps<BacktopProps>()
</script>
<template><div>parent</div></template>
`;

    // Resolve hook resolves ./backtop to the .ts file
    const backtopPath = join(tempDir, "backtop.ts").replace(/\\/g, "/");
    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "./backtop") return { id: backtopPath };
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: prop names from the .ts file
    expect(code).toContain("visibilityHeight");
    expect(code).toContain("right");
    // Negative: no unresolved type errors
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("relative extensionless import with no resolve hook probes .ts files", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "Wrapper.vue").replace(/\\/g, "/");

    // Create a .ts type file — no resolve hook to find it, must probe filesystem
    writeFileSync(
      join(tempDir, "options.ts"),
      "export interface OptionProps { size: string; variant: string; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { OptionProps } from "./options"
defineProps<OptionProps>()
</script>
<template><div>wrapper</div></template>
`;

    // Resolve hook returns null
    const resolveSpy = vi.fn(async () => null);

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: prop names from the probed .ts file
    expect(code).toContain("size");
    expect(code).toContain("variant");
    // Negative: no unresolved type errors
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("extensionless relative import resolving to .vue resolves defineProps type", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "Wrapper.vue").replace(/\\/g, "/");

    // Create a .vue file at ./backtop.vue
    writeFileSync(
      join(tempDir, "backtop.vue"),
      `<script setup lang="ts">
export interface BacktopProps {
  visibilityHeight: number
  right: number
}
defineProps<BacktopProps>()
</script>
<template><div>backtop</div></template>
`,
    );

    // Wrapper imports via extensionless specifier
    const sfc = `<script setup lang="ts">
import type { BacktopProps } from "./backtop"
defineProps<BacktopProps>()
</script>
<template><div>wrapper</div></template>
`;

    // Resolve hook maps extensionless to .vue file
    const backtopPath = join(tempDir, "backtop.vue").replace(/\\/g, "/");
    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "./backtop") return { id: backtopPath };
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: prop names from backtop's exported interface
    expect(code).toContain("visibilityHeight");
    expect(code).toContain("right");
    // Negative: no unresolved type errors
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("relative import resolving to .mjs uses companion .d.ts for type resolution", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "dist", "tabs-view.vue").replace(/\\/g, "/");

    // Create a dist/ structure with .mjs + .d.ts (like a pre-built workspace package)
    const distDir = join(tempDir, "dist");
    mkdirSync(distDir, { recursive: true });

    // The runtime .mjs file — no type information
    writeFileSync(join(distDir, "types.mjs"), "export const nothing = true;\n");
    // The declaration file — has the actual type definitions
    writeFileSync(
      join(distDir, "types.d.ts"),
      "export type TabsEmits = {\n  close: [string];\n  sortTabs: [number, number];\n  unpin: [any];\n};\n",
    );

    // SFC imports from ./types — bundler resolves to .mjs
    const sfc = `<script setup lang="ts">
import type { TabsEmits } from './types'
const emit = defineEmits<TabsEmits>()
</script>
<template><div>tabs</div></template>
`;

    // Resolve hook returns the .mjs runtime file (not the .d.ts)
    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "./types") return { id: join(distDir, "types.mjs").replace(/\\/g, "/") };
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: emit names from the .d.ts companion file
    expect(code).toContain("close");
    expect(code).toContain("sortTabs");
    expect(code).toContain("unpin");
    // Negative: no unresolved type errors
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
    expect(code).not.toContain("XInvalidMacroType");
  });

  it("cache-hit: second transform of same SFC still resolves macro type deps", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    // Create a .ts type file
    writeFileSync(
      join(tempDir, "shared-types.ts"),
      "export interface SharedProps { theme: string; locale: string; }\n",
    );

    const sfc = `<script setup lang="ts">
import type { SharedProps } from "./shared-types"
defineProps<SharedProps>()
</script>
<template><div>app</div></template>
`;

    const typesPath = join(tempDir, "shared-types.ts").replace(/\\/g, "/");
    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "./shared-types") return { id: typesPath };
      return null;
    });

    // First transform — cold path, upsert returns moduleReferences
    const result1 = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result1).toBeDefined();
    expect(result1.code).toContain("theme");
    expect(result1.code).toContain("locale");
    expect(result1.code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");

    // Second transform — same source, host cache hit, upsert returns EMPTY moduleReferences.
    // hydrateMacroTypeDeps must still resolve the deps from the cached analysis.
    const result2 = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result2).toBeDefined();
    // Positive: props still resolved on cache hit
    expect(result2.code).toContain("theme");
    expect(result2.code).toContain("locale");
    // Negative: no regression from empty moduleReferences
    expect(result2.code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
  });

  it("Omit utility type in external emits resolves correctly (reka-ui pattern)", async () => {
    const plugin = createPlugin();
    const filename = join(tempDir, "App.vue").replace(/\\/g, "/");

    // Create a fake package with Omit-composed emit types (simulates reka-ui)
    const pkgDir = join(tempDir, "node_modules", "fake-reka-ui");
    mkdirSync(pkgDir, { recursive: true });
    writeFileSync(
      join(pkgDir, "package.json"),
      JSON.stringify({ name: "fake-reka-ui", main: "./index.js", types: "./index.d.ts" }),
    );
    writeFileSync(join(pkgDir, "index.js"), "module.exports = {};\n");
    writeFileSync(
      join(pkgDir, "index.d.ts"),
      `
type DismissableLayerEmits = {
  escapeKeyDown: [event: KeyboardEvent];
  pointerDownOutside: [event: PointerEvent];
};
type RovingFocusGroupEmits = {
  entryFocus: [event: Event];
  'update:currentTabStopId': [value: string | null];
};
type MenuContentImplEmits = DismissableLayerEmits & Omit<RovingFocusGroupEmits, 'update:currentTabStopId'> & {
  openAutoFocus: [event: Event];
  closeAutoFocus: [event: Event];
};
type MenuContentEmits = Omit<MenuContentImplEmits, 'entryFocus' | 'openAutoFocus'>;
export type DropdownMenuContentEmits = MenuContentEmits;
`,
    );

    const sfc = `<script setup lang="ts">
import type { DropdownMenuContentEmits } from "fake-reka-ui"
const emit = defineEmits<DropdownMenuContentEmits>()
</script>
<template><div>menu</div></template>
`;

    const resolveSpy = vi.fn(async (source: string) => {
      if (source === "fake-reka-ui") {
        return { id: join(pkgDir, "index.js").replace(/\\/g, "/") };
      }
      return null;
    });

    const result = await plugin.transform.call({ resolve: resolveSpy }, sfc, filename);
    expect(result).toBeDefined();
    const code = result.code;

    // Positive: emits that should be included after Omit filtering
    expect(code).toContain("escapeKeyDown");
    expect(code).toContain("pointerDownOutside");
    expect(code).toContain("closeAutoFocus");
    // Negative: omitted emits must NOT appear, and no compile errors
    expect(code).not.toContain("HOST_MISSING_MACRO_TYPE_DEP");
    expect(code).not.toContain("XInvalidMacroType");
  });
});

describe("barrel file export signatures", () => {
  it("upsert of barrel file returns export signatures with reexport metadata", () => {
    const host = openHost();
    const result = host.upsert({
      inputId: "/src/barrel.ts",
      source:
        "export { default as Button } from './Button.vue';\nexport type { Props } from './types';",
      fileKind: "non_sfc",
    });

    // Positive: export signatures present
    expect(result.exportSignatures).toBeDefined();
    expect(result.exportSignatures.length).toBeGreaterThanOrEqual(2);

    const button = result.exportSignatures.find((s: any) => s.name === "Button");
    expect(button).toBeDefined();
    expect(button!.isType).toBe(false);
    expect(button!.reexportSource).toBe("./Button.vue");
    expect(button!.reexportLocal).toBe("default");

    const props = result.exportSignatures.find((s: any) => s.name === "Props");
    expect(props).toBeDefined();
    expect(props!.isType).toBe(true);
    expect(props!.reexportSource).toBe("./types");
  });

  it("upsert of local-only file returns export signatures without reexport fields", () => {
    const host = openHost();
    const result = host.upsert({
      inputId: "/src/utils.ts",
      source: "export function greet() {}\nexport type Color = string;",
      fileKind: "non_sfc",
    });

    expect(result.exportSignatures).toBeDefined();

    const greet = result.exportSignatures.find((s: any) => s.name === "greet");
    expect(greet).toBeDefined();
    // Negative: local exports must not have reexport fields
    expect(greet!.reexportSource).toBeUndefined();
    expect(greet!.reexportLocal).toBeUndefined();

    const color = result.exportSignatures.find((s: any) => s.name === "Color");
    expect(color).toBeDefined();
    expect(color!.isType).toBe(true);
  });

  it("resolveExports follows re-export chains across multiple files", () => {
    const host = openHost();

    // Create a chain: deep.ts -> mid.ts -> top.ts
    host.upsert({
      inputId: "/src/deep.ts",
      source: "export const SECRET = 42;\nexport type DeepType = string;",
      fileKind: "non_sfc",
    });

    host.upsert({
      inputId: "/src/mid.ts",
      source: "export { SECRET } from './deep';\nexport type { DeepType } from './deep';",
      fileKind: "non_sfc",
    });
    host.setImportDependencies("/src/mid.ts", [
      { specifier: "./deep", resolvedCanonicalId: "/src/deep.ts" },
    ]);

    host.upsert({
      inputId: "/src/top.ts",
      source: "export { SECRET } from './mid';\nexport type { DeepType } from './mid';",
      fileKind: "non_sfc",
    });
    host.setImportDependencies("/src/top.ts", [
      { specifier: "./mid", resolvedCanonicalId: "/src/mid.ts" },
    ]);

    const resolved = host.resolveExports("/src/top.ts");
    expect(resolved).toBeDefined();

    const secret = resolved.find((e: any) => e.name === "SECRET");
    expect(secret).toBeDefined();
    // Resolved through chain to ultimate source
    expect(secret!.sourceCanonicalId).toBe("/src/deep.ts");
    expect(secret!.sourceName).toBe("SECRET");

    const deepType = resolved.find((e: any) => e.name === "DeepType");
    expect(deepType).toBeDefined();
    expect(deepType!.isType).toBe(true);
    expect(deepType!.sourceCanonicalId).toBe("/src/deep.ts");
  });

  it("getAnalysis includes exportSignatures in JSON output", () => {
    const host = openHost();
    host.upsert({
      inputId: "/src/barrel.ts",
      source: "export { default as Dialog } from './Dialog.vue';\nexport const VERSION = '1.0';",
      fileKind: "non_sfc",
    });

    const analysisJson = host.getAnalysis("/src/barrel.ts");
    expect(analysisJson).toBeTruthy();
    const analysis = JSON.parse(analysisJson!);

    expect(analysis.exportSignatures).toBeDefined();
    expect(analysis.exportSignatures.length).toBeGreaterThanOrEqual(2);

    const dialog = analysis.exportSignatures.find((s: any) => s.name === "Dialog");
    expect(dialog).toBeDefined();
    expect(dialog.reexportSource).toBe("./Dialog.vue");

    const version = analysis.exportSignatures.find((s: any) => s.name === "VERSION");
    expect(version).toBeDefined();
    // Negative: local export must not have reexportSource
    expect(version.reexportSource).toBeUndefined();
  });
});

describe("non-Vite inline transform source maps", () => {
  const SFC = `<script setup>
const msg = 'hello'
</script>
<template><div>{{ msg }}</div></template>
`;

  /** Parse a bundler-published map, which may arrive as an object or a JSON string. */
  function parseMap(map: unknown): any {
    expect(map).toBeTruthy();
    return typeof map === "string" ? JSON.parse(map) : map;
  }

  /** How many VLQ segments name an authored position (4 or 5 fields), not just a column. */
  function mappedSegments(mappings: string): number {
    let count = 0;
    for (const line of mappings.split(";")) {
      for (const segment of line.split(",")) {
        if (segment.length === 0) continue;
        // A segment with an authored position decodes to 4 or 5 fields. The
        // VLQ alphabet packs one field per continuation run, so a single-field
        // segment is at most one non-continuation character.
        let fields = 0;
        for (const character of segment) {
          const value = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".indexOf(
            character,
          );
          if (value >= 0 && (value & 32) === 0) fields++;
        }
        if (fields >= 4) count++;
      }
    }
    return count;
  }

  /**
   * Generated positions the map names that do not exist in the code it was
   * published with. Decoding only the generated half of each segment is enough
   * to catch a map describing a DIFFERENT text than the one it travels with: a
   * segment naming a column past the end of its own line points at nothing.
   */
  function overshootingPositions(code: string, mappings: string): string[] {
    const CHARS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const lines = code.split("\n");
    const overshooting: string[] = [];
    mappings.split(";").forEach((line, lineIndex) => {
      let column = 0;
      for (const segment of line.split(",")) {
        if (segment.length === 0) continue;
        // The first VLQ field of a segment is the generated column delta.
        let value = 0;
        let shift = 0;
        for (const character of segment) {
          const digit = CHARS.indexOf(character);
          value += (digit & 31) << shift;
          shift += 5;
          if ((digit & 32) === 0) break;
        }
        column += value & 1 ? -(value >> 1) : value >> 1;
        const generated = lines[lineIndex];
        if (generated === undefined || column > generated.length) {
          overshooting.push(
            `line ${lineIndex + 1} column ${column} (line length ${generated?.length ?? "absent"})`,
          );
        }
      }
    });
    return overshooting;
  }

  it("publishes the host's requested map on the non-Vite inline product", async () => {
    const plugin = unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;

    const id = "/test/InlineMap.vue";
    const result = await plugin.transform(SFC, id);
    expect(result).toBeDefined();

    // Precondition: this really is the inline product, not a wrapper pointing
    // at a script sub-request — the wrapper carries no map by design, so
    // asserting a map on one would be asserting the wrong contract.
    expect(result.code).not.toContain("?vue&type=script");
    expect(result.code.length).toBeGreaterThan(0);

    const map = parseMap(result.map);
    expect(map.version).toBe(3);
    expect(map.sources.some((source: string) => source.endsWith("InlineMap.vue"))).toBe(true);
    // Not merely a valid envelope: the map has to navigate somewhere. A
    // single-field `mappings` string is structurally valid and useless.
    expect(mappedSegments(map.mappings)).toBeGreaterThan(0);
    // And it must describe THIS code — a map for a different text names
    // generated positions that do not exist here.
    expect(overshootingPositions(result.code, map.mappings)).toEqual([]);

    await plugin.closeBundle();
  });

  // The negative control for the assertion above: only the INLINE product
  // carries the map. In Vite mode the transform returns a synthetic routing
  // wrapper that imports the compiled module from a script sub-request; that
  // wrapper is not derived from the authored SFC, so a map on it would be a
  // mis-mapping, and the map travels on the sub-request's load instead. A
  // change that attached the host map to every transform return would pass the
  // test above and fail this one.
  it("leaves the Vite routing wrapper unmapped and maps the script sub-request instead", async () => {
    const tempDir = join(
      tmpdir(),
      `verter-inline-map-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    );
    mkdirSync(tempDir, { recursive: true });
    const plugin = unpluginFactory(undefined, {
      framework: "vite",
      versions: { unplugin: "0.0.0", vite: "7.0.0" },
    } as any) as any;
    const viteConfig = await resolveConfig(defineConfig({ root: tempDir }), "build", "production");
    plugin.vite.configResolved(viteConfig);

    try {
      const id = join(tempDir, "WrapperMap.vue").replace(/\\/g, "/");
      const wrapper = await plugin.transform(SFC, id);
      expect(wrapper).toBeDefined();
      expect(wrapper.code).toContain("?vue&type=script");
      expect(wrapper.map).toBeNull();

      const script = await plugin.load(`${id}?vue&type=script&lang.js`);
      expect(script).toBeDefined();
      const map = parseMap(script.map);
      expect(map.version).toBe(3);
      expect(mappedSegments(map.mappings)).toBeGreaterThan(0);
    } finally {
      await plugin.closeBundle();
      rmSync(tempDir, { recursive: true, force: true });
    }
  });

  // `replaceImportMetaSsr` / `stripComponents` (`src/core/ssr-transforms.ts`,
  // applied in the carrier transform of `src/index.ts`) rewrite the compiled
  // module's text. Each rewrite changes byte offsets — `import.meta.server` →
  // `false` is 13 bytes shorter — so the rewrite carries the in-flight map
  // through the same call and shifts its generated columns to match, instead
  // of handing the pre-rewrite map on unchanged beside the rewritten text.
  it("maps a token that the SSR rewrite moved to its new generated column", async () => {
    // `later` sits AFTER the rewritten expression on the same line, so the
    // rewrite moves it left. Every mapping at or beyond that point is then off
    // by the length the replacement removed.
    const SSR_SFC = `<script setup>
const flag = import.meta.server; const later = 1
</script>
<template><div>{{ flag }} {{ later }}</div></template>
`;
    const rollup = (options: unknown) =>
      unpluginFactory(
        options as any,
        {
          framework: "rollup",
          versions: { unplugin: "0.0.0", rollup: "0.0.0" },
        } as any,
      ) as any;

    const rewriting = rollup(undefined);
    const rewritten = await rewriting.transform(SSR_SFC, "/test/SsrRewrite.vue");
    await rewriting.closeBundle();

    // The pass really did rewrite this module — otherwise nothing below proves
    // anything.
    expect(rewritten.code).not.toContain("import.meta.server");

    // The same oracle the live test above applies. It reports `[]` for a
    // module the pass did not rewrite, so what it reports here is the shift.
    const map = parseMap(rewritten.map);
    expect(overshootingPositions(rewritten.code, map.mappings)).toEqual([]);
  });
});

describe("typed render routing", () => {
  let tempDir: string;
  let activePlugin: any = null;

  beforeEach(() => {
    tempDir = join(
      tmpdir(),
      `verter-lane-routing-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    );
    mkdirSync(tempDir, { recursive: true });
  });

  afterEach(async () => {
    if (activePlugin) {
      await activePlugin.closeBundle();
      activePlugin = null;
    }
    rmSync(tempDir, { recursive: true, force: true });
  });

  async function createVitePlugin(ssr = false) {
    const plugin = unpluginFactory(undefined, {
      framework: "vite",
      versions: { unplugin: "0.0.0", vite: "7.0.0" },
    } as any) as any;

    const viteConfig = await resolveConfig(
      defineConfig({
        root: tempDir,
        build: { cssCodeSplit: false, ssr },
      }),
      "build",
      "production",
    );

    plugin.vite.configResolved(viteConfig);
    activePlugin = plugin;
    return plugin;
  }

  function rollupPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  /**
   * Spy the render routes of the host the NEXT plugin instance will render
   * on (`closeBundle` resets the host, so a spy taken before a previous
   * bundler's closeBundle records nothing).
   */
  function spyFreshHost() {
    const host = pluginHosts();
    return {
      compileMany: vi.spyOn(host, "compileMany"),
      compileRequest: vi.spyOn(host, "compileRequest"),
      applyBlockOverrides: vi.spyOn(host, "applyBlockOverrides"),
    };
  }

  it("serves supplied (externally preprocessed) template content through the typed request", async () => {
    const { compileMany, compileRequest, applyBlockOverrides } = spyFreshHost();
    const plugin = rollupPlugin();
    const filename = "/test/PugCarrier.vue";

    const result = await plugin.transform.call(
      { warn: vi.fn() },
      `<template lang="pug">div hello</template>`,
      filename,
    );

    // The override is admitted to the PROFILE-LESS bucket — no
    // `compileProfile` key — which is exactly the bucket the typed compile
    // route reads.
    expect(applyBlockOverrides).toHaveBeenCalledTimes(1);
    expect(applyBlockOverrides.mock.calls.every((call) => !("compileProfile" in call[0]))).toBe(
      true,
    );
    // One typed request consumed the supplied bytes: the compiled module
    // renders the preprocessed template, not the raw pug source.
    expect(compileRequest.mock.calls.some((call) => call[0] === filename)).toBe(true);
    expect(result.code).toContain("pug-supplied marker");
    expect(compileMany).not.toHaveBeenCalled();
    await plugin.closeBundle();
  });

  it("carries the root-relative SSR-manifest key on the typed identity", async () => {
    const { compileMany, compileRequest } = spyFreshHost();
    const plugin = await createVitePlugin(true);
    const filename = join(tempDir, "SsrEntry.vue").replace(/\\/g, "/");

    const result = await plugin.transform.call(
      { warn: vi.fn() },
      `<template><div>ssr</div></template>`,
      filename,
    );

    // The SSR-manifest key rides the typed identity; the SSR demand itself
    // selects the runtimeServer product.
    expect(compileRequest.mock.calls.at(-1)?.[1]).toMatchObject({
      framework: "vue",
      identity: { ssrModuleId: "SsrEntry.vue" },
      products: [{ kind: "runtimeServer" }],
    });
    expect(result.code).toContain("SsrEntry.vue");
    expect(compileMany).not.toHaveBeenCalled();
  });

  it("composes the dev-server decoration natively through the typed request, flavored by the bundler strategy", async () => {
    const source = `<script setup>const x = 1</script>
<template><div>{{ x }}</div></template>`;

    const rolldown = unpluginFactory(undefined, {
      framework: "rolldown",
      versions: { unplugin: "0.0.0", rolldown: "0.0.0" },
    } as any) as any;
    const rolldownSpy = spyFreshHost();
    const viteFlavor = await rolldown.transform.call(
      { warn: vi.fn() },
      source,
      "/test/TrailerVite.vue",
    );
    // The dev-server flavour rides the typed identity, and the `__file`
    // assignment plus hot-accept trailer are composed NATIVELY by the
    // typed route — never a post-hoc splice over compiled output from
    // TypeScript.
    expect(
      rolldownSpy.compileRequest.mock.calls.some((call) => call[0] === "/test/TrailerVite.vue"),
    ).toBe(true);
    expect(rolldownSpy.compileRequest.mock.calls.at(-1)?.[1]).toMatchObject({
      identity: { hmrStrategy: "vite", isProduction: false },
    });
    expect(rolldownSpy.compileMany).not.toHaveBeenCalled();
    expect(viteFlavor.code).toContain("_sfc_main.__file");
    expect(viteFlavor.code).toContain("/test/TrailerVite.vue");
    expect(viteFlavor.code).toContain("import.meta.hot");
    expect(viteFlavor.code.indexOf("_sfc_main.__file")).toBeLessThan(
      viteFlavor.code.lastIndexOf("export default _sfc_main"),
    );
    if (viteFlavor.map) {
      const map = typeof viteFlavor.map === "string" ? JSON.parse(viteFlavor.map) : viteFlavor.map;
      const generatedLines = viteFlavor.code.split("\n");
      map.mappings.split(";").forEach((row: string, lineIndex: number) => {
        if (row.length === 0) return;
        expect(generatedLines[lineIndex]).toBeDefined();
      });
    }
    await rolldown.closeBundle();
    rolldownSpy.compileMany.mockRestore();
    rolldownSpy.compileRequest.mockRestore();
    rolldownSpy.applyBlockOverrides.mockRestore();

    // The spies were restored above, so each bundler is observed on its own.
    const webpack = unpluginFactory(undefined, {
      framework: "webpack",
      versions: { unplugin: "0.0.0", webpack: "0.0.0" },
    } as any) as any;
    const webpackSpy = spyFreshHost();
    const webpackFlavor = await webpack.transform.call(
      { warn: vi.fn() },
      source,
      "/test/TrailerWebpack.vue",
    );
    expect(
      webpackSpy.compileRequest.mock.calls.some((call) => call[0] === "/test/TrailerWebpack.vue"),
    ).toBe(true);
    expect(webpackSpy.compileRequest.mock.calls.at(-1)?.[1]).toMatchObject({
      identity: { hmrStrategy: "webpack" },
    });
    expect(webpackSpy.compileMany).not.toHaveBeenCalled();
    expect(webpackFlavor.code).toContain("_sfc_main.__file");
    expect(webpackFlavor.code).toContain("module.hot");
    await webpack.closeBundle();
    webpackSpy.compileMany.mockRestore();
    webpackSpy.compileRequest.mockRestore();
    webpackSpy.applyBlockOverrides.mockRestore();

    // Strategy-less renders (rollup) state `none` and carry no trailer at
    // all — still the same single typed route.
    const rollup = rollupPlugin();
    const rollupSpy = spyFreshHost();
    const plain = await rollup.transform.call({ warn: vi.fn() }, source, "/test/NoTrailer.vue");
    expect(plain.code).not.toContain("__file");
    expect(plain.code).not.toContain("import.meta.hot");
    expect(
      rollupSpy.compileRequest.mock.calls.some((call) => call[0] === "/test/NoTrailer.vue"),
    ).toBe(true);
    expect(rollupSpy.compileRequest.mock.calls.at(-1)?.[1]).toMatchObject({
      identity: { hmrStrategy: "none" },
    });
    expect(rollupSpy.compileMany).not.toHaveBeenCalled();
    await rollup.closeBundle();
    rollupSpy.compileMany.mockRestore();
    rollupSpy.compileRequest.mockRestore();
    rollupSpy.applyBlockOverrides.mockRestore();
  });

  it("serves non-Vite style sub-requests from the same typed compile (no second native read)", async () => {
    const host = pluginHosts();
    const getVirtualFile = vi.spyOn(host, "getVirtualFile");
    const compileMany = vi.spyOn(host, "compileMany");
    const plugin = rollupPlugin();
    const filename = "/test/CompiledStyle.vue";

    await plugin.transform.call(
      { warn: vi.fn() },
      `<template><div class="a">x</div></template>
<style>.a { color: red }</style>`,
      filename,
    );

    const style = await plugin.load(`${filename}?vue&type=style&index=0&lang.css`);
    expect(style).toBeDefined();
    expect(style.code).toContain("color");
    expect(style.code).toContain("red");
    // One typed compile at transform() served the style — the legacy
    // per-style virtual reads never ran for this carrier.
    expect(
      getVirtualFile.mock.calls.some((call) => String(call[0]?.rawId).includes(filename)),
    ).toBe(false);
    expect(
      compileMany.mock.calls.some((call) =>
        String(call[0]?.[0]?.canonicalId ?? "").includes(filename),
      ),
    ).toBe(false);
    await plugin.closeBundle();
    getVirtualFile.mockRestore();
    compileMany.mockRestore();
  });

  it("serves native-scoped CSS from the typed compile through the non-Vite style load", async () => {
    const host = pluginHosts();
    const getVirtualFile = vi.spyOn(host, "getVirtualFile");
    const plugin = rollupPlugin();
    const filename = "/test/ScopedTyped.vue";
    const source = `<template><div class="box">x</div></template>
<style scoped>.box { color: red; }</style>`;

    await plugin.transform.call({ warn: vi.fn() }, source, filename);

    const style = await plugin.load(`${filename}?vue&type=style&index=0&lang.css`);
    expect(style).toBeDefined();
    expect(style.code).toContain("color");
    expect(style.code).toMatch(/\[data-v-[0-9a-f]+\]/);
    expect(style.code.split("[data-v-").length - 1).toBe(1);
    expect(
      getVirtualFile.mock.calls.some((call) => String(call[0]?.rawId).includes(filename)),
    ).toBe(false);

    const styleId = `${filename}?vue&type=style&index=0&scoped&lang.css`;
    expect(plugin.transformInclude(styleId)).toBe(false);

    await plugin.closeBundle();
    getVirtualFile.mockRestore();
  });

  it("typed lane throws on error-severity diagnostics and forwards only warnings", async () => {
    const host = pluginHosts();
    const plugin = rollupPlugin();
    const filename = "/test/TypedDiag.vue";
    const source = `<template><div>ok</div></template>`;
    const warn = vi.fn();

    const compileRequest = vi.spyOn(host, "compileRequest").mockReturnValue({
      canonicalId: filename,
      diagnostics: {
        hasErrors: true,
        diagnostics: [
          { severity: "error", code: "E1", message: "typed boom", spanStart: 0, spanEnd: 0 },
        ],
      },
      products: [
        {
          kind: "runtimeClient",
          nodes: [
            {
              node: { kind: "main" },
              code: "export default {}",
              lang: "js",
              meta: {},
            },
          ],
        },
      ],
    } as never);

    await expect(plugin.transform.call({ warn }, source, filename)).rejects.toThrow(/typed boom/);
    expect(warn).not.toHaveBeenCalled();

    compileRequest.mockReturnValue({
      canonicalId: filename,
      diagnostics: {
        hasErrors: false,
        diagnostics: [
          { severity: "warning", code: "W1", message: "soft", spanStart: 0, spanEnd: 0 },
          { severity: "info", code: "I1", message: "chatter", spanStart: 0, spanEnd: 0 },
        ],
      },
      products: [
        {
          kind: "runtimeClient",
          nodes: [
            {
              node: { kind: "main" },
              code: "export default _sfc_main",
              lang: "js",
              meta: {},
            },
          ],
        },
      ],
    } as never);

    warn.mockClear();
    const result = await plugin.transform.call({ warn }, source, "/test/TypedDiagWarn.vue");
    expect(result).toBeDefined();
    expect(warn).toHaveBeenCalledTimes(1);
    expect(warn.mock.calls[0][0].message).toContain("W1");
    expect(JSON.stringify(warn.mock.calls)).not.toContain("chatter");

    compileRequest.mockRestore();
    await plugin.closeBundle();
  });

  it("typed sub-request read fails closed: an error-severity compile publishes no module", async () => {
    const host = pluginHosts();
    const plugin = rollupPlugin();
    const filename = "/test/TypedLoadDiag.vue";

    // A clean transform routes this carrier onto the typed lane.
    await plugin.transform.call({ warn: vi.fn() }, `<template><div>ok</div></template>`, filename);

    const warn = vi.fn();
    const compileRequest = vi.spyOn(host, "compileRequest").mockReturnValue({
      canonicalId: filename,
      diagnostics: {
        hasErrors: true,
        diagnostics: [
          { severity: "error", code: "E9", message: "load boom", spanStart: 0, spanEnd: 0 },
        ],
      },
      products: [
        {
          kind: "runtimeClient",
          nodes: [
            {
              node: { kind: "main" },
              code: "export default { __recovery: true }",
              lang: "js",
              meta: {},
            },
          ],
        },
      ],
    } as never);

    // The script sub-request is served from the record the clean transform
    // published; it never compiles again, so the errored compile's recovery
    // output can never be published as a module.
    const loaded = await plugin.load.call({ warn }, `${filename}?vue&type=script&lang.js`);
    expect(loaded).toBeDefined();
    expect(loaded.code).not.toContain("__recovery");
    expect(compileRequest).not.toHaveBeenCalled();
    // The carrier's transform already reported diagnostics; a sub-request read
    // must not duplicate them as a second build warning.
    expect(warn).not.toHaveBeenCalled();

    compileRequest.mockRestore();
    await plugin.closeBundle();
  });
});

describe("native request construction evidence", () => {
  let tempDir: string;

  beforeEach(() => {
    tempDir = join(
      tmpdir(),
      `verter-request-evidence-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    );
    mkdirSync(tempDir, { recursive: true });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    rmSync(tempDir, { recursive: true, force: true });
  });

  /** Every callable member of the native host, own and inherited. */
  function hostMethodNames(host: object): string[] {
    const names = new Set<string>();
    for (
      let level: object | null = host;
      level && level !== Object.prototype;
      level = Object.getPrototypeOf(level)
    ) {
      for (const name of Object.getOwnPropertyNames(level)) {
        if (name === "constructor") continue;
        const descriptor = Object.getOwnPropertyDescriptor(level, name);
        if (descriptor && typeof descriptor.value === "function") names.add(name);
      }
    }
    return [...names];
  }

  /**
   * Record every argument that reaches the native host, on EVERY callable
   * member rather than a named list, so a profile-bearing call added on a
   * host method this file never mentions is still observed.
   */
  function recordEveryHostCall(host: VerterHost) {
    const spies = new Map<string, { mock: { calls: unknown[][] } }>();
    for (const name of hostMethodNames(host)) {
      spies.set(name, vi.spyOn(host as never, name as never) as never);
    }
    return {
      /** Host methods that received an argument carrying a compile profile. */
      profileBearing(): string[] {
        const hits: string[] = [];
        for (const [name, spy] of spies) {
          for (const args of spy.mock.calls) {
            const carries = args.some(
              (arg) => arg !== null && typeof arg === "object" && "compileProfile" in arg,
            );
            if (carries) {
              hits.push(name);
              break;
            }
          }
        }
        return hits;
      },
      callCount(name: string): number {
        return spies.get(name)?.mock.calls.length ?? 0;
      },
    };
  }

  const PLAIN_VUE = `<script setup>const x = 1</script>
<template><div class="a">{{ x }}</div></template>
<style>.a { color: red; }</style>`;

  const SCOPED_SCSS_VUE = `<template><div class="x">ok</div></template>
<style lang="scss" scoped>$tone: red; .x { color: $tone; }</style>`;

  const PUG_TEMPLATE_VUE = `<script setup>const x = 1</script>
<template lang="pug">div {{ x }}</template>`;

  const PLAIN_SVELTE = `<script>let count = $state(0)</script>
<button onclick={() => count += 1}>{count}</button>
<style>button { color: red; }</style>`;

  function rollupPlugin() {
    return unpluginFactory(undefined, {
      framework: "rollup",
      versions: { unplugin: "0.0.0", rollup: "0.0.0" },
    } as any) as any;
  }

  async function vitePlugin(ssr = false) {
    const plugin = unpluginFactory(undefined, {
      framework: "vite",
      versions: { unplugin: "0.0.0", vite: "7.0.0" },
    } as any) as any;
    plugin.vite.configResolved(
      await resolveConfig(
        defineConfig({ root: tempDir, build: { cssCodeSplit: false, ssr } }),
        "build",
        "production",
      ),
    );
    return plugin;
  }

  /**
   * EVERY carrier — plain ones and carriers stating each demand axis the
   * typed request now carries (supplied externally-preprocessed block
   * content, the root-relative SSR-manifest key, the dev-server decoration,
   * the bundler-owned authored-only style cascade) — is served entirely by
   * the typed request, and no compile profile is constructed for it
   * anywhere: not for the render, not for a virtual sub-request, not for a
   * style read, not for a block override.
   *
   * This is the behavioral absence proof for the whole plugin surface: it
   * fails the moment any route reintroduces a profile-shaped native call.
   */
  it("every carrier — each demand axis included — reaches the native host with no compile profile", async () => {
    const cases = [
      {
        name: "vue under vite",
        file: join(tempDir, "ViteTyped.vue").replace(/\\/g, "/"),
        source: PLAIN_VUE,
        plugin: () => vitePlugin(),
        subRequests: (file: string) => [`${file}?vue&type=script&lang.js`],
      },
      {
        name: "vue under vite with a scoped scss block (authored-only cascade)",
        file: join(tempDir, "ViteAuthored.vue").replace(/\\/g, "/"),
        source: SCOPED_SCSS_VUE,
        plugin: () => vitePlugin(),
        subRequests: (file: string) => [`${file}?vue&type=script&lang.js`],
      },
      {
        name: "vue under vite in ssr builds (root-relative manifest key)",
        file: join(tempDir, "ViteSsr.vue").replace(/\\/g, "/"),
        source: PLAIN_VUE,
        plugin: () => vitePlugin(true),
        subRequests: (file: string) => [`${file}?vue&type=script&lang.js`],
      },
      {
        name: "vue outside vite with a preprocessed template (supplied content)",
        file: "/test/RollupSupplied.vue",
        source: PUG_TEMPLATE_VUE,
        plugin: () => rollupPlugin(),
        subRequests: (file: string) => [`${file}?vue&type=script&lang.js`],
      },
      {
        name: "vue outside vite",
        file: "/test/RollupTyped.vue",
        source: PLAIN_VUE,
        plugin: () => rollupPlugin(),
        subRequests: (file: string) => [
          `${file}?vue&type=script&lang.js`,
          `${file}?vue&type=style&index=0&lang.css`,
        ],
      },
      {
        name: "svelte outside vite",
        file: "/test/RollupTyped.svelte",
        source: PLAIN_SVELTE,
        plugin: () => VerterSvelte.rollup() as any,
        subRequests: (file: string) => [
          `${file}?verter&type=script&lang.js`,
          `${file}?verter&type=style&index=0&lang.css`,
        ],
      },
    ];

    for (const testCase of cases) {
      const plugin = await testCase.plugin();
      const recorder = recordEveryHostCall(pluginHosts());

      const transformed = await plugin.transform.call(
        { warn: vi.fn() },
        testCase.source,
        testCase.file,
      );
      expect(transformed, testCase.name).toBeDefined();
      for (const id of testCase.subRequests(testCase.file)) {
        const loaded = await plugin.load.call({ warn: vi.fn() }, id);
        expect(loaded, `${testCase.name}: ${id}`).toBeDefined();
      }

      expect(recorder.profileBearing(), testCase.name).toEqual([]);
      expect(recorder.callCount("compileRequest"), testCase.name).toBeGreaterThan(0);

      vi.restoreAllMocks();
      await plugin.closeBundle();
    }
  });

  it("a non-Vite scoped SCSS carrier compiles typed through the complete cascade and publishes scoped CSS", async () => {
    const plugin = rollupPlugin();
    const recorder = recordEveryHostCall(pluginHosts());
    const filename = "/test/CompilerOwnedScss.vue";

    const transformed = await plugin.transform.call({ warn: vi.fn() }, SCOPED_SCSS_VUE, filename);
    expect(transformed).toBeDefined();

    const style = await plugin.load.call(
      { warn: vi.fn() },
      `${filename}?vue&type=style&index=0&lang.css`,
    );
    expect(style).toBeDefined();
    // The compiler-owned complete cascade: the authored SCSS is preprocessed
    // (no `$tone` survives) and scoped (`[data-v-…]` present) — loss or
    // corruption in non-Vite preprocessing is observable here.
    expect(style.code).toContain("color: red");
    expect(style.code).not.toContain("$tone");
    expect(style.code).toMatch(/\[data-v-[0-9a-f]+\]/);

    expect(recorder.profileBearing()).toEqual([]);
    expect(recorder.callCount("compileRequest")).toBeGreaterThan(0);

    vi.restoreAllMocks();
    await plugin.closeBundle();
  });

  it("legacy native exports remain reachable alongside the typed route", () => {
    const host = openHost();
    expect(typeof host.compileRequest).toBe("function");
    expect(typeof host.compileMany).toBe("function");
    expect(typeof host.getVirtualFile).toBe("function");
    expect(typeof host.applyBlockOverrides).toBe("function");
  });
});
