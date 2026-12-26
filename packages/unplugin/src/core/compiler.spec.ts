/**
 * @ai-generated - Tests for host-based compiler module.
 * Tests the VerterHost integration replacing the old compileForVite direct calls.
 *
 * Note: NAPI-RS converts snake_case Rust fields to camelCase at JS runtime,
 * so we use camelCase for all object properties despite the TS types showing snake_case.
 */
import { describe, it, expect, afterEach, beforeEach, vi } from "vitest";
import { createHash } from "node:crypto";
import type { VerterHost } from "@verter/native";
import { generateComponentId, getHash } from "./compiler";
import { BundlerHostSession } from "./host-session/session";

const sessions: BundlerHostSession[] = [];

/** A host owned by a freshly bound session, closed by `closeHosts`. */
function openHost(): VerterHost {
  const session = BundlerHostSession.bind({
    adapter: "vite",
    root: "/test",
    mode: "dev",
    defaultTarget: "client",
    frameworkSelection: "auto",
    options: {},
    hostCssPipeline: true,
    hostStripsTypeScript: true,
    hostConfig: null,
    nuxtFileRoles: false,
  });
  sessions.push(session);
  return session.host();
}

function closeHosts(): void {
  for (const session of sessions.splice(0)) session.close();
}

afterEach(() => {
  closeHosts();
});

describe("a bound session's host", () => {
  it("is a VerterHost with the expected methods", () => {
    const host = openHost();
    expect(host).toBeDefined();
    expect(typeof host.upsert).toBe("function");
    expect(typeof host.resolve).toBe("function");
    expect(typeof host.getVirtualFile).toBe("function");
    expect(typeof host.applyBlockOverrides).toBe("function");
    expect(typeof host.listVirtualFiles).toBe("function");
    expect(typeof host.remove).toBe("function");
  });

  it("is distinct for every session", () => {
    expect(openHost()).not.toBe(openHost());
  });
});

describe("generateComponentId", () => {
  // @ai-generated - Match Vue's @vitejs/plugin-vue behavior:
  // Dev:  hash(relativePath)
  // Prod: hash(relativePath + source)

  it("dev mode hashes only the relative path (matches Vue)", () => {
    const id = generateComponentId("/project/src/App.vue", "source", false, "/project");
    expect(id).toBe(getHash("src/App.vue"));
  });

  it("prod mode hashes relative path + source (matches Vue)", () => {
    const id = generateComponentId("/project/src/App.vue", "source", true, "/project");
    expect(id).toBe(getHash("src/App.vue" + "source"));
  });

  it("normalizes Windows backslashes in relative path", () => {
    const unix = generateComponentId("/project/src/App.vue", "s", false, "/project");
    const win = generateComponentId("\\project\\src\\App.vue", "s", false, "\\project");
    expect(unix).toBe(win);
  });

  it("falls back to full normalized path when root is not provided", () => {
    const id = generateComponentId("/path/to/App.vue", "source", false);
    expect(id).toBe(getHash("/path/to/App.vue"));
  });

  it("falls back to full normalized path when root is not provided (prod)", () => {
    const id = generateComponentId("/path/to/App.vue", "source", true);
    expect(id).toBe(getHash("/path/to/App.vue" + "source"));
  });
});

describe("style wrappers", () => {
  const SOURCE = ".foo { color: red }";
  // Minimal surgical edit: the scoped-selector rewrite inserts the scope
  // attribute right after the compound, touching NOTHING else — an exact
  // byte pin, not a substring search, so a stray reformat/normalization
  // (e.g. a re-introduced full AST reprint) fails this test.
  const EXPECTED = ".foo[data-v-abc123] { color: red }";

  it("does not export processStyle", async () => {
    const mod = await import("./compiler");
    expect(typeof (mod as { processStyle?: unknown }).processStyle).toBe("undefined");
  });

  it("exports transformVueStyle as the live native wrapper", async () => {
    const mod = await import("./compiler");
    expect(typeof mod.transformVueStyle).toBe("function");
  });

  it("transformVueStyle scopes with a surgical selector edit", async () => {
    const mod = await import("./compiler");
    const result = mod.transformVueStyle(SOURCE, {
      scopeId: "abc123",
      scoped: true,
    });
    expect(result.code).toBe(EXPECTED);
  });

  it("leaves bytes a Vue-owned transform does not touch identical to the authored input", async () => {
    const mod = await import("./compiler");
    const result = mod.transformVueStyle(SOURCE, {
      scopeId: "abc123",
      scoped: false,
    });
    expect(result.code).toBe(SOURCE);
  });

  it("transformVueStyle reports an empty refusals list on an ordinary successful transform", async () => {
    const mod = await import("./compiler");
    const result = mod.transformVueStyle(SOURCE, {
      scopeId: "abc123",
      scoped: true,
    });
    expect(result.refusals).toEqual([]);
  });
});

describe("host: upsert + getVirtualFile", () => {
  beforeEach(() => {
    closeHosts();
  });

  it("compiles a simple SFC and returns main module code", () => {
    const host = openHost();
    const sfc = [
      "<script setup>",
      "const msg = 'hello'",
      "</script>",
      "<template><div>{{ msg }}</div></template>",
    ].join("\n");

    host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);

    const main = host.getVirtualFile({
      rawId: "/test/App.vue",
    } as any);

    expect(main.code).toContain("_sfc_main");
    expect(main.code).toContain("export default");
  });

  it("main module imports styles as virtual modules", () => {
    const host = openHost();
    const sfc = [
      "<script setup>const x = 1</script>",
      "<template><div>{{ x }}</div></template>",
      "<style scoped>.red { color: red }</style>",
    ].join("\n");

    host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);

    const main = host.getVirtualFile({
      rawId: "/test/App.vue",
    } as any);

    expect(main.code).toContain("import");
    expect(main.code).toContain("type=style");
  });

  it("returns style virtual file content", () => {
    const host = openHost();
    const sfc = [
      "<script setup>const x = 1</script>",
      "<template><div>{{ x }}</div></template>",
      "<style>.red { color: red }</style>",
    ].join("\n");

    host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);

    const style = host.getVirtualFile({
      rawId: "/test/App.vue?vue&type=style&index=0",
    } as any);

    expect(style.code).toContain("color");
    expect(style.code).toContain("red");
  });

  it("returns scoped style with scope attribute", () => {
    const host = openHost();
    const sfc = [
      "<script setup>const x = 1</script>",
      "<template><div>{{ x }}</div></template>",
      "<style scoped>.red { color: red }</style>",
    ].join("\n");

    host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);

    const style = host.getVirtualFile({
      rawId: "/test/App.vue?vue&type=style&index=0",
    } as any);

    // Scoped styles should contain the scope attribute selector
    expect(style.code).toContain("[data-v-");
  });

  // @ai-generated - Verifies caching: same file upserted twice, second reports no change
  it("caching: unchanged re-upsert reports no change", () => {
    const host = openHost();
    const sfc = "<script setup>const x = 1</script>\n<template><div>{{ x }}</div></template>";
    const first = host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);
    expect(first.changed).toBe(true);

    const second = host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);
    expect(second.changed).toBe(false);
  });

  // @ai-generated - Verifies compile cache: getVirtualFile returns same code on repeated calls
  it("getVirtualFile returns identical code on repeated calls (compile cache)", () => {
    const host = openHost();
    const sfc = "<script setup>const x = 1</script>\n<template><div>{{ x }}</div></template>";
    host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);

    const first = host.getVirtualFile({ rawId: "/test/App.vue" } as any);
    const second = host.getVirtualFile({ rawId: "/test/App.vue" } as any);

    expect(first.code).toBe(second.code);
  });

  it("production and development identities produce different output", () => {
    const host = openHost();
    const sfc = "<script setup>const x = 1</script>\n<template><div>{{ x }}</div></template>";

    host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);

    const render = (isProduction: boolean) =>
      host.compileRequest("/test/App.vue", {
        framework: "vue",
        identity: { isProduction, forceJs: false },
        products: [{ kind: "runtimeClient", runtimeSourceMap: false }],
        options: { backend: "inferred", ssr: false, isCustomElement: [], babelParserPlugins: [] },
      });

    const mainCode = (response: any) =>
      response.products
        .flatMap((product: any) => product.nodes ?? [])
        .find((node: any) => node.node.kind === "main")?.code;

    const dev = mainCode(render(false));
    const prod = mainCode(render(true));

    expect(dev).toBeTypeOf("string");
    expect(prod).toBeTypeOf("string");
    expect(dev).not.toBe(prod);
  });

  it("custom block virtual files are served", () => {
    const host = openHost();
    const sfc = [
      "<script setup>const x = 1</script>",
      "<template><div>{{ x }}</div></template>",
      '<i18n>{"en":{"hello":"Hello"}}</i18n>',
    ].join("\n");

    host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);

    const custom = host.getVirtualFile({
      rawId: "/test/App.vue?vue&type=i18n&index=0",
    } as any);

    expect(custom.code).toContain("hello");
  });
});

describe("host: resolve", () => {
  beforeEach(() => {
    closeHosts();
  });

  it("resolves a style virtual module ID", () => {
    const host = openHost();
    const resolved = host.resolve("/test/App.vue?vue&type=style&index=0");
    expect(resolved).not.toBeNull();
    expect(resolved!.nodeKind.kind).toBe("style");
    expect(resolved!.nodeKind.index).toBe(0);
  });

  it("resolves a template virtual module ID", () => {
    const host = openHost();
    const resolved = host.resolve("/test/App.vue?vue&type=template");
    expect(resolved).not.toBeNull();
    expect(resolved!.nodeKind.kind).toBe("template");
  });

  it("resolves a script virtual module ID", () => {
    const host = openHost();
    const resolved = host.resolve("/test/App.vue?vue&type=script");
    expect(resolved).not.toBeNull();
    expect(resolved!.nodeKind.kind).toBe("script");
  });

  it("resolves a plain .vue file as main", () => {
    const host = openHost();
    const resolved = host.resolve("/test/App.vue");
    expect(resolved).not.toBeNull();
    expect(resolved!.nodeKind.kind).toBe("main");
  });

  it("resolves with existsInHost=false for unregistered files", () => {
    const host = openHost();
    const resolved = host.resolve("/test/Unknown.vue");
    expect(resolved).not.toBeNull();
    expect(resolved!.existsInHost).toBe(false);
  });

  it("resolves with existsInHost=true after upsert", () => {
    const host = openHost();
    host.upsert({
      inputId: "/test/App.vue",
      source: "<template><div>hi</div></template>",
    } as any);

    const resolved = host.resolve("/test/App.vue");
    expect(resolved).not.toBeNull();
    expect(resolved!.existsInHost).toBe(true);
  });
});

describe("host: remove", () => {
  beforeEach(() => {
    closeHosts();
  });

  it("removes a registered file", () => {
    const host = openHost();
    host.upsert({
      inputId: "/test/App.vue",
      source: "<template><div>hi</div></template>",
    } as any);

    const result = host.remove("/test/App.vue");
    expect(result).not.toBeNull();
    expect(result!.canonicalId).toBe("/test/App.vue");
  });

  it("getVirtualFile throws after removal", () => {
    const host = openHost();
    host.upsert({
      inputId: "/test/App.vue",
      source: "<template><div>hi</div></template>",
    } as any);

    host.remove("/test/App.vue");

    expect(() => {
      host.getVirtualFile({
        rawId: "/test/App.vue",
      } as any);
    }).toThrow();
  });

  it("returns null for unregistered file", () => {
    const host = openHost();
    const result = host.remove("/test/Unknown.vue");
    expect(result).toBeNull();
  });
});

describe("host: listVirtualFiles", () => {
  beforeEach(() => {
    closeHosts();
  });

  it("lists all virtual nodes for a file with script, template, and style", () => {
    const host = openHost();
    const sfc = [
      "<script setup>const x = 1</script>",
      "<template><div>{{ x }}</div></template>",
      "<style>.red { color: red }</style>",
    ].join("\n");

    host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);

    const nodes = host.listVirtualFiles("/test/App.vue");
    const kinds = nodes.map((n: any) => n.kind);

    expect(kinds).toContain("main");
    expect(kinds).toContain("script");
    expect(kinds).toContain("template");
    expect(kinds).toContain("style");
  });
});

describe("host: applyBlockOverrides", () => {
  beforeEach(() => {
    closeHosts();
  });

  // @ai-generated - A sealed, stamped result replaces one processed block without re-upsert.
  it("admits one stamped result and rejects correlation replay", () => {
    const host = openHost();
    const authoredPreprocessorSyntax = "$authored-color: red";
    const sfc = [
      "<script setup>const x = 1</script>",
      "<template><div>{{ x }}</div></template>",
      `<style lang="postcss">${authoredPreprocessorSyntax}; .authored-only { color: $authored-color }</style>`,
    ].join("\n");

    const styleRequest = {
      rawId: "/test/App.vue?vue&type=style&index=0",
    };

    const update = host.upsert({
      inputId: "/test/App.vue",
      source: sfc,
    } as any);

    const request = update.preprocessorRequests[0];
    expect(request.availability).toBe("processedContentRequired");
    expect(request.content).toContain(authoredPreprocessorSyntax);
    expect(() => host.getVirtualFile(styleRequest as any)).toThrow(/ProcessedContentRequired/);

    const code = ".supplied-only { color: green }";

    host.applyBlockOverrides({
      canonicalId: "/test/App.vue",
      overrides: [
        {
          correlationToken: request.correlationToken,
          blockToken: request.blockToken,
          ownerRevision: request.ownerRevision,
          artifactToken: request.artifactToken,
          expectedLanguage: request.expectedLanguage,
          priorBasisToken: request.priorBasisToken,
          basisToken: request.basisToken,
          sourceSpaceToken: request.sourceSpaceToken,
          code,
          codeHash: `sha256:${createHash("sha256")
            .update("verter.block-content.bytes.v1\0")
            .update(code)
            .digest("hex")}`,
          suppliedProvenance: "compiler.spec",
        },
      ],
    } as any);

    const compiledStyle = host.getVirtualFile(styleRequest as any);
    expect(compiledStyle.code).toContain(".supplied-only");
    expect(compiledStyle.code).toContain("color: green");
    expect(compiledStyle.code).not.toContain(authoredPreprocessorSyntax);
    expect(compiledStyle.code).not.toContain(".authored-only");

    expect(() =>
      host.applyBlockOverrides({
        canonicalId: "/test/App.vue",
        overrides: [
          {
            correlationToken: request.correlationToken,
            blockToken: request.blockToken,
            ownerRevision: request.ownerRevision,
            artifactToken: request.artifactToken,
            expectedLanguage: request.expectedLanguage,
            priorBasisToken: request.priorBasisToken,
            basisToken: request.basisToken,
            sourceSpaceToken: request.sourceSpaceToken,
            code,
            codeHash: `sha256:${createHash("sha256")
              .update("verter.block-content.bytes.v1\0")
              .update(code)
              .digest("hex")}`,
          },
        ],
      } as any),
    ).toThrow(/correlation.*terminal/i);
  });
});

describe("typed render request construction", () => {
  const base = {
    filename: "/test/App.vue",
    componentId: "abc123",
    isProduction: false,
    customElement: false,
    ssr: false,
    forceJs: false,
    hmrStrategy: "vite" as const,
    sourceMap: true,
  };

  it("builds one Vue client runtime product with identity and option axes", async () => {
    const { typedRenderRequest } = await import("./compiler");
    const request = typedRenderRequest(base, "vue");
    expect(request.framework).toBe("vue");
    expect(request.products).toEqual([{ kind: "runtimeClient", runtimeSourceMap: true }]);
    expect(request.identity).toMatchObject({
      isProduction: false,
      forceJs: false,
      filename: "/test/App.vue",
      componentId: "abc123",
    });
    expect(request.options).toMatchObject({
      backend: "inferred",
      ssr: false,
      scriptCustomElement: false,
      isCustomElement: [],
      babelParserPlugins: [],
    });
  });

  it("selects the runtimeServer product for SSR demands", async () => {
    const { typedRenderRequest } = await import("./compiler");
    const request = typedRenderRequest({ ...base, ssr: true }, "vue");
    expect(request.products).toEqual([{ kind: "runtimeServer", runtimeSourceMap: true }]);
    expect(request.options).toMatchObject({ ssr: true });
  });

  it("builds the neutral svelte request shape", async () => {
    const { typedRenderRequest } = await import("./compiler");
    const request = typedRenderRequest(base, "sveltejs");
    expect(request.framework).toBe("svelte");
    expect(request.products).toEqual([{ kind: "runtimeClient", runtimeSourceMap: true }]);
    expect(request.options).toEqual({});
  });
});

describe("typed render request assembly axes", () => {
  const profile = {
    filename: "/test/App.vue",
    componentId: "abc123",
    isProduction: true,
    customElement: false,
    ssr: true,
    ssrModuleId: "src/App.vue",
    forceJs: false,
    hmrStrategy: "none" as const,
    sourceMap: false,
  };

  it("carries the SSR-manifest key and dev-server flavour on the identity", async () => {
    const { typedRenderRequest } = await import("./compiler");
    const request = typedRenderRequest(profile, "vue");
    expect(request.identity).toMatchObject({
      ssrModuleId: "src/App.vue",
      hmrStrategy: "none",
    });

    const without = typedRenderRequest({ ...profile, ssrModuleId: undefined }, "vue");
    expect(without.identity.ssrModuleId).toBeUndefined();

    const dev = typedRenderRequest({ ...profile, isProduction: false, hmrStrategy: "vite" }, "vue");
    expect(dev.identity.hmrStrategy).toBe("vite");
  });

  it("states the authored-only style cascade only when the bundler owns styles", async () => {
    const { typedRenderRequest } = await import("./compiler");
    const authoredOnly = typedRenderRequest(profile, "vue", { authoredOnlyStyles: true });
    expect(authoredOnly.products).toEqual([
      { kind: "runtimeServer", runtimeSourceMap: false, styleProcessing: "authored-only" },
    ]);

    const complete = typedRenderRequest(profile, "vue");
    expect(complete.products).toEqual([{ kind: "runtimeServer", runtimeSourceMap: false }]);
  });
});

describe("typed response readers", () => {
  beforeEach(() => {
    closeHosts();
  });

  it("one typed compile publishes the Main node and indexed style artifacts", async () => {
    const { typedRenderRequest, runtimeMainNode, runtimeStyleArtifacts } =
      await import("./compiler");
    const host = openHost();
    host.upsert({
      inputId: "/test/TypedReader.vue",
      source: [
        "<script setup>const x = 1</script>",
        "<template><div>{{ x }}</div></template>",
        "<style>.a { color: red }</style>",
        "<style>.b { color: blue }</style>",
      ].join("\n"),
    });

    const response = host.compileRequest(
      "/test/TypedReader.vue",
      typedRenderRequest(
        {
          filename: "/test/TypedReader.vue",
          isProduction: true,
          customElement: false,
          ssr: false,
          forceJs: false,
          hmrStrategy: "none",
          sourceMap: false,
        },
        "vue",
      ),
    );

    const main = runtimeMainNode(response, false);
    expect(main).toBeDefined();
    expect(main?.code).toContain("_sfc_main");
    expect(main?.code).toContain("export default");

    const styles = runtimeStyleArtifacts(response, false);
    expect(styles).toHaveLength(2);
    expect(styles[0].code).toContain("red");
    expect(styles[1].code).toContain("blue");
    expect(styles[0].lang).toBe("css");
  });
});

describe("typed compile diagnostic disposition", () => {
  it("throws on error-severity diagnostics, at the place the first one names", async () => {
    const { forwardTypedDiagnostics } = await import("./compiler");
    const source = "<template>\r\n  <p>é{{ a + }}</p>\r\n</template>";
    const spanStart = source.indexOf("a + ");
    let thrown: unknown;
    try {
      forwardTypedDiagnostics("/test/App.vue", source, {
        canonicalId: "/test/App.vue",
        diagnostics: {
          hasErrors: true,
          diagnostics: [
            {
              severity: "error",
              code: "E1",
              message: "typed boom",
              spanStart,
              spanEnd: spanStart + 3,
              spanEncoding: "utf16.v1",
            },
          ],
        },
        products: [],
      });
    } catch (error) {
      thrown = error;
    }
    expect(thrown).toMatchObject({
      message: "[verter] /test/App.vue:2:10: typed boom",
      id: "/test/App.vue",
      loc: { file: "/test/App.vue", line: 2, column: 9 },
      code: "E1",
    });
  });

  it("throws when hasErrors is set even without an error item", async () => {
    const { forwardTypedDiagnostics } = await import("./compiler");
    expect(() =>
      forwardTypedDiagnostics("/test/App.vue", "", {
        canonicalId: "/test/App.vue",
        diagnostics: { hasErrors: true, diagnostics: [] },
        products: [],
      }),
    ).toThrow(/typed compile reported errors/);
  });

  it("forwards only warning-severity diagnostics", async () => {
    const { forwardTypedDiagnostics } = await import("./compiler");
    const warn = vi.fn();
    forwardTypedDiagnostics(
      "/test/App.vue",
      "",
      {
        canonicalId: "/test/App.vue",
        diagnostics: {
          hasErrors: false,
          diagnostics: [
            { severity: "warning", code: "W1", message: "soft", spanStart: 0, spanEnd: 0 },
            { severity: "info", code: "I1", message: "chatter", spanStart: 0, spanEnd: 0 },
          ],
        },
        products: [],
      },
      warn,
    );
    expect(warn).toHaveBeenCalledTimes(1);
    expect(warn.mock.calls[0][0].message).toContain("W1");
    expect(warn.mock.calls[0][0].message).toContain("soft");
    expect(JSON.stringify(warn.mock.calls)).not.toContain("chatter");
  });
});

describe("typed compile Main reader", () => {
  it("throws when the typed response published no runtime Main node", async () => {
    const { requireRuntimeMain } = await import("./compiler");
    expect(() =>
      requireRuntimeMain(
        {
          canonicalId: "/test/App.vue",
          diagnostics: { hasErrors: false, diagnostics: [] },
          products: [{ kind: "runtimeClient", nodes: [] }],
        },
        false,
        "/test/App.vue",
      ),
    ).toThrow(/published no runtime Main node/);
  });
});
