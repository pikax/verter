import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { VerterHost } from "@verter/native";
import {
  bringsDeclaration,
  commonDirectory,
  componentDeclaration,
  declarationName,
  declarationRoot,
  isReachedInPlace,
  publishedImports,
} from "./declarations";

function hostAnswering(value: unknown, error: unknown = null): VerterHost {
  return { getPublicApi: () => ({ value, error }) } as unknown as VerterHost;
}

const everything = () => true;

describe("declaration files", () => {
  it("take the name TypeScript looks up for an import of the component", () => {
    expect(declarationName("form/Field.vue")).toBe("form/Field.d.vue.ts");
  });

  it("are laid out from the deepest directory that holds every source", () => {
    expect(commonDirectory(["/p/src/index.ts", "/p/src/form/Field.vue"])).toBe("/p/src");
    expect(commonDirectory(["/p/src/a/A.vue", "/p/src/ab/B.vue"])).toBe("/p/src");
  });

  it("lead to a file outside of them where both layouts are as deep", () => {
    const api = "/p/types/api.d.ts";
    expect(isReachedInPlace("/p/src", "/p/dist", api)).toBe(true);
    expect(isReachedInPlace("/p/src", "/p/dist/esm", api)).toBe(false);
    expect(isReachedInPlace("/p/src/ui", "/p/dist", api)).toBe(false);
  });

  it("are brought for the package's own files and those a relative path leads to", () => {
    const root = mkdtempSync(join(tmpdir(), "verter-declaration-owner-"));
    try {
      for (const name of ["ui", "tokens"]) {
        mkdirSync(join(root, name, "src"), { recursive: true });
        writeFileSync(join(root, name, "package.json"), "{}");
      }
      const ui = join(root, "ui");
      const tokens = join(root, "tokens/src/colors.ts");
      expect(bringsDeclaration(ui, "@/Badge.vue", join(root, "ui/src/Badge.vue"))).toBe(true);
      expect(bringsDeclaration(ui, "../../tokens/src/colors", tokens)).toBe(true);
      expect(bringsDeclaration(ui, "@acme/tokens", tokens)).toBe(false);
      const linked = join(root, "linked");
      symlinkSync(ui, linked, "junction");
      expect(bringsDeclaration(linked, "@/Badge.vue", join(ui, "src/Badge.vue"))).toBe(true);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  describe("follow the tsconfig", () => {
    const root = mkdtempSync(join(tmpdir(), "verter-declaration-root-"));
    afterAll(() => rmSync(root, { recursive: true, force: true }));
    mkdirSync(join(root, "src"));
    writeFileSync(join(root, "src/index.ts"), "export {};\n");
    const project = (name: string, compilerOptions: object, base?: string) =>
      writeFileSync(
        join(root, name),
        JSON.stringify({ extends: base, compilerOptions, include: ["src/**/*.ts"] }),
      );
    project("tsconfig.json", { strict: true });
    project("base.json", { rootDir: "src" });
    project("tsconfig.build.json", { outDir: "dist" }, "./base.json");

    it("that states the root, itself or through another", async () => {
      const stated = await declarationRoot(root, { tsconfig: "tsconfig.build.json" }, []);
      expect(stated).toBe(join(root, "src"));
    });

    it("which has to state one, named or not", async () => {
      for (const options of [{}, { tsconfig: "tsconfig.json" }]) {
        await expect(declarationRoot(root, options, ["/p/src/ui/Field.vue"])).rejects.toThrow(
          /needs "rootDir" in .*tsconfig\.json/,
        );
      }
    });

    it("unless there is none and TypeScript declares nothing", async () => {
      const without = join(root, "src");
      const sources = ["/p/src/index.js", "/p/src/form/Field.vue"];
      expect(await declarationRoot(without, {}, sources)).toBe("/p/src");
      await expect(declarationRoot(without, {}, ["/p/src/index.ts"])).rejects.toThrow(
        /needs "rootDir" in .*tsconfig\.json/,
      );
    });
  });

  it("do not publish the map, which names paths of this machine", () => {
    const code = "export default X;\n//# sourceMappingURL=data:application/json;base64,e30=";
    expect(componentDeclaration(hostAnswering({ code }), "/p/A.vue", everything)).toBe(
      "export default X;\n",
    );
  });

  it("stop the build for a component the host cannot declare", () => {
    const host = hostAnswering(null, { detailCode: "noDeclaration" });
    expect(() => componentDeclaration(host, "/p/A.vue", everything)).toThrow(
      /\/p\/A\.vue.*noDeclaration/,
    );
  });

  describe("import only what a user of the package can resolve", () => {
    const root = mkdtempSync(join(tmpdir(), "verter-published-imports-"));
    afterAll(() => rmSync(root, { recursive: true, force: true }));
    const directory = join(root, "src");
    mkdirSync(directory);
    const manifest = (fields: object) => {
      writeFileSync(join(root, "package.json"), JSON.stringify({ name: "@me/ui", ...fields }));
      return publishedImports(directory);
    };

    it("by the package.json it is installed with", () => {
      const isPublished = manifest({
        imports: { "#types": "./dist/types.js", "#parts/*.js": "./dist/parts/*.js" },
        dependencies: { "@scope/rows": "1", "@types/lodash": "4", "@types/babel__core": "7" },
        peerDependencies: { vue: "3" },
        optionalDependencies: { maybe: "1" },
        devDependencies: { tool: "1" },
      });
      const specifiers = (text: string) => text.trim().split(/\s+/);
      const resolved = specifiers(`. .. ./types ../a/b.vue node:fs path/posix #types #parts/a/b.js
        @scope/rows @scope/rows/deep lodash/map @babel/core vue vue/jsx-runtime maybe @me/ui`);
      const unresolved =
        specifiers(`@/types ~/types ~types src/types /src/types C:/src/types .hidden
        #other #parts/.js #parts/a.ts @me/ui/types @scope/other @scope virtual:rows https://a.b/c.js
        tool constructor`);
      expect(resolved.filter((specifier) => !isPublished(specifier))).toEqual([]);
      expect(unresolved.filter(isPublished)).toEqual([]);
    });

    it("and the package itself only by what it exports", () => {
      const own = ["@me/ui", "@me/ui/types", "@me/ui/parts/row", "@me/ui/parts/inner/row"];
      const published = (exports?: unknown) => own.filter(manifest({ exports }));
      expect(published()).toEqual(["@me/ui"]);
      expect(published("./dist/index.js")).toEqual(["@me/ui"]);
      expect(published(["./dist/index.js"])).toEqual(["@me/ui"]);
      expect(published({ types: "./dist/index.d.ts" })).toEqual(["@me/ui"]);
      expect(published({ ".": "./dist/index.js" })).toEqual(["@me/ui"]);
      expect(published({ "./types": "./dist/types.js" })).toEqual(["@me/ui/types"]);
      const parts = { "./parts/*": "./dist/parts/*.js", "./parts/inner/*": null };
      expect(published(parts)).toEqual(["@me/ui/parts/row"]);
      expect(published({ ...parts, "./parts/row": null })).toEqual([]);
    });

    it("and an installed package only by what that one offers", () => {
      const install = (name: string, fields: object, ...files: string[]) => {
        const at = join(root, "node_modules", name);
        mkdirSync(join(at, "deep"), { recursive: true });
        writeFileSync(join(at, "package.json"), JSON.stringify(fields));
        for (const file of files) writeFileSync(join(at, file), "export {};\n");
      };
      install("tokens", { exports: { ".": "./index.js", "./deep/*": "./deep/*.js" } });
      install("entry", { exports: "./index.js" });
      install("folder", { exports: { "./deep/": "./deep/", "./deep/own/*": null } });
      install("files", {}, "map.js", "deep/row.d.ts", "deep/index.d.ts");
      install("typed", { exports: "./index.js" });
      install("@types/typed", {}, "map.d.ts");
      install("versions", { typesVersions: { "*": { "*": ["./deep/*"] } } });
      const names = "tokens entry folder files typed @types/typed versions absent".split(" ");
      const dependencies = Object.fromEntries(names.map((name) => [name, "1"]));
      const isPublished = manifest({ dependencies });
      const offered = `tokens tokens/deep/row entry folder/deep/row.js files files/map files/map.js
        files/deep files/deep/row files/deep/row.js typed typed/map versions/row absent/row`.split(
        /\s+/,
      );
      const unoffered = `tokens/internal entry/row folder folder/own folder/deep/own/row files/ma
        files/deep/ro files/none/row typed/row`.split(/\s+/);
      expect(offered.filter((specifier) => !isPublished(specifier))).toEqual([]);
      expect(unoffered.filter(isPublished)).toEqual([]);
    });

    it("with the development dependencies of a package that is used in place", () => {
      const isPublished = manifest({ private: true, devDependencies: { tool: "1" } });
      expect(["tool/types", "other", "@/types"].filter(isPublished)).toEqual(["tool/types"]);
    });

    it("and stop the build at any other, unless the declaration leaves it out", () => {
      const host = new VerterHost();
      const file = join(directory, "Rows.vue");
      const source = `<script setup lang="ts">
import type { Row } from "@/types";
import { size } from "@/size";
import type { Other } from "@/other";
defineProps<{ row: Row }>();
</script>
<template><p>{{ row }} {{ size }}</p></template>
`;
      host.upsert({ inputId: file, source });
      const isPublished = manifest({ peerDependencies: { vue: "3" } });
      expect(() => componentDeclaration(host, file, isPublished)).toThrow(
        /^\[verter\] .*Rows\.vue: cannot write a declaration file: it would import "@\/types"[^\n]*$/,
      );
      expect(componentDeclaration(host, file, everything)).toContain("from '@/types'");
    });
  });
});
