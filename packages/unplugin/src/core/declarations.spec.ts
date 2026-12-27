import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import type { VerterHost } from "@verter/native";
import {
  commonDirectory,
  componentDeclaration,
  declarationName,
  declarationRoot,
} from "./declarations";

function hostAnswering(value: unknown, error: unknown = null): VerterHost {
  return { getPublicApi: () => ({ value, error }) } as unknown as VerterHost;
}

describe("declaration files", () => {
  it("take the name TypeScript looks up for an import of the component", () => {
    expect(declarationName("form/Field.vue")).toBe("form/Field.d.vue.ts");
  });

  it("are laid out from the deepest directory that holds every source", () => {
    expect(commonDirectory(["/p/src/index.ts", "/p/src/form/Field.vue"])).toBe("/p/src");
    expect(commonDirectory(["/p/src/a/A.vue", "/p/src/ab/B.vue"])).toBe("/p/src");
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
    expect(componentDeclaration(hostAnswering({ code }), "/p/A.vue")).toBe("export default X;\n");
  });

  it("stop the build for a component the host cannot declare", () => {
    const host = hostAnswering(null, { detailCode: "noDeclaration" });
    expect(() => componentDeclaration(host, "/p/A.vue")).toThrow(/\/p\/A\.vue.*noDeclaration/);
  });
});
