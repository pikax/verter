/**
 * A component whose own names are spelled like the functions of Vue that its
 * generated code calls still starts and renders.
 */
import { afterAll, describe, expect, it } from "vitest";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { build, type PluginOption } from "vite";
import { VerterVue } from "../index";

const require = createRequire(import.meta.url);

const COMPONENT = `<script setup lang="ts">
const { title: _toRef, ..._createPropsRestProxy } = defineProps(['title', 'hint'])
const _useModel = defineModel({ default: 'model' })
const _useSlots = defineSlots()
const _withAsyncContext = await Promise.resolve('later')
</script>
<template>
  <p>{{ _toRef }} {{ _createPropsRestProxy.hint }} {{ _useModel }} {{ typeof _useSlots }} {{ _withAsyncContext }}</p>
</template>
`;

describe("names spelled like the helpers of the generated code", () => {
  const root = mkdtempSync(join(tmpdir(), "verter-helper-names-"));
  afterAll(() => rmSync(root, { recursive: true, force: true }));

  it("keep their meaning in a component that starts and renders", async () => {
    const entry = join(root, "Names.vue");
    writeFileSync(entry, COMPONENT);
    const result = await build({
      root,
      configFile: false,
      logLevel: "silent",
      plugins: [VerterVue.vite() as PluginOption],
      build: {
        write: false,
        minify: false,
        ssr: entry,
        rollupOptions: { external: [/^vue/], output: { format: "cjs", exports: "named" } },
      },
    });
    const [output] = [result].flat() as Array<{ output: Array<{ code: string }> }>;
    const module = { exports: {} as { default: object } };
    new Function("module", "exports", "require", output.output[0].code)(
      module,
      module.exports,
      require,
    );

    const { createSSRApp } = require("vue") as typeof import("vue");
    const { renderToString } =
      require("vue/server-renderer") as typeof import("vue/server-renderer");
    const app = createSSRApp(module.exports.default, { title: "title", hint: "hint" });
    expect(await renderToString(app)).toContain("title hint model object later");
  });
});
