import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { createRequire } from "node:module";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { Window } from "happy-dom";
import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";

const packageRoot = fileURLToPath(new URL("../..", import.meta.url));
const styles = join(packageRoot, "e2e/app/src/components/styles");
const lessDemo = join(styles, "LessDemo.vue");
const require = createRequire(import.meta.url);

/** The parts of a webpack or Rspack configuration a test changes. */
interface Configuration {
  plugins: unknown[];
  module: { rules: Array<{ test: RegExp; use: unknown }> };
}

interface Stats {
  toJson(options: object): { errors?: Array<{ message: string }> };
}

type Bundler = (
  configuration: object,
  done: (error: Error | null, stats?: Stats) => void,
) => { close(done: () => void): void };

const bundlers: Array<[name: string, bundler: () => Bundler]> = [
  ["webpack", () => require("webpack")],
  ["rspack", () => require("@rspack/core").rspack],
];

let directory: string;
let window: Window;

beforeAll(() => {
  directory = mkdtempSync(join(tmpdir(), "verter-bundler-styles-"));
  window = new Window({ url: "http://localhost/" });
  for (const name of ["window", "document", "Element", "SVGElement", "MathMLElement", "Node"]) {
    const value = name === "window" ? window : (window as unknown as Record<string, unknown>)[name];
    Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  }
});

afterAll(() => {
  window.close();
  rmSync(directory, { recursive: true, force: true });
});

beforeEach(() => {
  window.document.head.innerHTML = "";
  window.document.body.innerHTML = '<div id="app"></div>';
});

/**
 * Bundles a component, or several entries, with the configuration of the
 * bundler's example application, changed by `adjust`, and returns the bundle's
 * text.
 */
async function bundle(
  name: string,
  bundler: Bundler,
  entry: string | string[],
  adjust: (rules: Configuration["module"]["rules"]) => Configuration["module"]["rules"] = (rules) =>
    rules,
): Promise<string> {
  const file = require.resolve(`../bundlers/${name}/${name}.config.js`);
  // Every build has a plugin instance of its own.
  delete require.cache[file];
  const configuration = require(file) as Configuration;
  const output = join(directory, name);
  const errors = await new Promise<string[]>((done, fail) => {
    const compiler = bundler(
      {
        ...configuration,
        context: packageRoot,
        entry,
        devtool: false,
        externals: { vue: "commonjs vue" },
        module: { rules: adjust(configuration.module.rules) },
        output: { path: output, filename: "bundle.js", library: { type: "commonjs2" } },
        // Without the page of the example application.
        plugins: configuration.plugins.slice(0, 1),
      },
      (error, stats) => {
        compiler.close(() => {
          if (error) fail(error);
          else done(stats!.toJson({ errors: true }).errors!.map(({ message }) => message));
        });
      },
    );
  });
  if (errors.length > 0) throw new Error(errors.join("\n"));
  return readFileSync(join(output, "bundle.js"), "utf8");
}

/** Mounts the component a bundle exports, with the styles the bundle adds to the page. */
function mount(code: string): void {
  const module = { exports: {} as { default: object } };
  new Function("module", "exports", "require", code)(module, module.exports, require);
  const { createApp } = require("vue") as typeof import("vue");
  createApp(module.exports.default).mount(window.document.querySelector("#app") as never);
}

const colorOf = (selector: string): string =>
  window.getComputedStyle(window.document.querySelector(selector)!).color;

describe.each(bundlers)("inline styles under %s", (name, load) => {
  // The first build of a process loads the native compiler, the types of Vue and
  // the hundreds of modules of the bundler and of its loaders, which takes
  // seconds from a cold disk. No test measures that. The entries need all of it
  // and no inline style of another language.
  beforeAll(async () => {
    const less = join(directory, "plain.less");
    writeFileSync(less, ".plain { color: red; }\n");
    await bundle(name, load(), [less, join(styles, "ScopedCss.vue")]);
    require("vue");
  }, 60_000);

  it("compiles Less with the bundler's own loader and scopes the result", async () => {
    mount(await bundle(name, load(), lessDemo));

    // Less writes the value of the variable in hexadecimal.
    expect(colorOf('[data-testid="less-text"]')).toBe("#008000");
    const css = window.document.head.textContent;
    expect(css).toMatch(/\.primary\[data-v-[\w-]+\]/);
    expect(css).not.toContain("@primary-color");
  });

  it("gives Stylus to the bundler's own loader and scopes only the scoped block", async () => {
    const component = join(directory, "Stylus.vue");
    writeFileSync(
      component,
      '<template><p class="note">note</p></template>\n' +
        '<style lang="stylus">\npaper = rgb(4, 5, 6)\n.note\n  background-color paper\n</style>\n' +
        '<style lang="stylus" scoped>\nshade = rgb(1, 2, 3)\n.note\n  color shade\n</style>\n',
    );
    // In the place of `stylus-loader`: it answers the authored Stylus only.
    const loader = join(directory, "stylus-loader.cjs");
    writeFileSync(
      loader,
      `const compiled = ${JSON.stringify({
        "paper = rgb(4, 5, 6)\n.note\n  background-color paper":
          ".note { background-color: rgb(4, 5, 6); }",
        "shade = rgb(1, 2, 3)\n.note\n  color shade": ".note { color: rgb(1, 2, 3); }",
      })};\n` +
        "module.exports = (source) => {\n" +
        "  const css = compiled[source.trim()];\n" +
        "  if (!css) throw new Error(`not the authored Stylus: ${source}`);\n" +
        "  return css;\n" +
        "};\n",
    );
    const code = await bundle(name, load(), component, (rules) => [
      ...rules,
      { test: /\.stylus$/, use: ["style-loader", "css-loader", loader] },
    ]);
    mount(code);

    const css = window.document.head.textContent;
    expect(css).toMatch(/\.note \{ background-color: rgb\(4, 5, 6\)/);
    expect(css).toMatch(/\.note\[data-v-[\w-]+\]\s*\{\s*color: rgb\(1, 2, 3\)/);
    expect(colorOf(".note")).toBe("rgb(1, 2, 3)");
  });

  it("fails the build when no loader takes the language", async () => {
    await expect(
      bundle(name, load(), lessDemo, (rules) => rules.filter(({ test }) => !test.test("a.less"))),
    ).rejects.toThrow(/LessDemo\.vue/);
  });
});

describe("a stylesheet named by src in the Vite server", () => {
  it("reaches the page from a directory whose name a URL has to encode", async () => {
    const root = join(realpathSync.native(directory), "100% café");
    mkdirSync(root);
    writeFileSync(
      join(root, "Note.vue"),
      '<template><p class="note">note</p></template>\n<style src="./note.css" scoped></style>\n',
    );
    writeFileSync(join(root, "note.css"), ".note { color: rgb(1, 2, 3); }\n");

    const { createServer } = await import("vite");
    const { default: verter } = require("@verter/unplugin/vite") as typeof import("../../src/vite");
    const vite = await createServer({
      root,
      configFile: false,
      appType: "custom",
      cacheDir: join(directory, "vite-cache"),
      logLevel: "silent",
      optimizeDeps: { noDiscovery: true },
      plugins: [verter()],
      resolve: {
        alias: { vue: join(packageRoot, "node_modules/vue/dist/vue.runtime.esm-bundler.js") },
      },
      server: { middlewareMode: true, hmr: false, watch: null },
    });
    const http = createHttpServer(vite.middlewares);
    try {
      await new Promise<void>((done) => http.listen(0, "127.0.0.1", done));
      const { port } = http.address() as AddressInfo;
      // As a browser asks for a module.
      const get = (url: string) =>
        fetch(new URL(url, `http://127.0.0.1:${port}`), {
          headers: { "sec-fetch-dest": "script" },
        });

      const component = await (await get("/Note.vue")).text();
      const [, style] = /["']([^"']*note\.css[^"']*)["']/.exec(component) ?? [];
      expect(style, component).toBeDefined();
      const module = await get(style);
      expect(module.headers.get("content-type")).toMatch(/javascript/);
      expect(await module.text()).toMatch(/\.note\[data-v-[\w-]+\]\s*\{\s*color: rgb\(1, 2, 3\)/);
    } finally {
      await new Promise((done) => http.close(done));
      await vite.close();
    }
  });
});
