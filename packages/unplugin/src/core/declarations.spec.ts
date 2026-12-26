import { describe, expect, it } from "vitest";
import type { VerterHost } from "@verter/native";
import { commonDirectory, componentDeclaration, declarationName } from "./declarations";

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

  it("do not publish the map, which names paths of this machine", () => {
    const code = "export default X;\n//# sourceMappingURL=data:application/json;base64,e30=";
    expect(componentDeclaration(hostAnswering({ code }), "/p/A.vue")).toBe("export default X;\n");
  });

  it("stop the build for a component the host cannot declare", () => {
    const host = hostAnswering(null, { detailCode: "noDeclaration" });
    expect(() => componentDeclaration(host, "/p/A.vue")).toThrow(/\/p\/A\.vue.*noDeclaration/);
  });
});
