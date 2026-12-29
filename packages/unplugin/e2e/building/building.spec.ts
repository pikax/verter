import { spawn } from "node:child_process";
import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { decode } from "@jridgewell/sourcemap-codec";
import ts from "typescript";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

const fixtures = fileURLToPath(new URL("../../../../examples/building", import.meta.url));
const app = join(fixtures, "app");
const componentPackage = join(fixtures, "component-package");
const host = join(fixtures, "host");

const read = (...path: string[]) => readFileSync(join(...path), "utf8");

function run(cwd: string, command: string): Promise<{ status: number | null; output: string }> {
  return new Promise((done, fail) => {
    const child = spawn(command, { cwd, shell: true });
    let output = "";
    child.stdout.setEncoding("utf8").on("data", (text: string) => (output += text));
    child.stderr.setEncoding("utf8").on("data", (text: string) => (output += text));
    child.once("error", fail);
    child.once("close", (status) => done({ status, output }));
  });
}

async function succeeds(cwd: string, command: string): Promise<void> {
  const { status, output } = await run(cwd, command);
  if (status !== 0) throw new Error(`"${command}" of ${cwd} ended with ${status}:\n${output}`);
}

/** The place in the original source `needle` of the built module comes from. */
function origin(directory: string, file: string, needle: string) {
  const lines = read(directory, file).split("\n");
  const row = lines.findIndex((line) => line.includes(needle));
  expect(row, `${needle} in ${file}`).toBeGreaterThanOrEqual(0);
  const column = lines[row].indexOf(needle);
  const map = JSON.parse(read(directory, `${file}.map`));
  const segment = decode(map.mappings)[row].findLast(([generated]) => generated <= column);
  if (segment === undefined || segment.length === 1) throw new Error(`${needle} is not mapped`);
  const [, source, line, start] = segment;
  return {
    source: map.sources[source].replace(/^(?:\.\.\/)+/, ""),
    text: map.sourcesContent[source].split(/\r?\n/)[line].slice(start),
    original: map.sourcesContent[source].replaceAll("\r\n", "\n"),
  };
}

/** The compiler options of the plain host. */
function hostOptions(): ts.CompilerOptions {
  const { config } = ts.readConfigFile(join(host, "tsconfig.json"), ts.sys.readFile);
  return ts.parseJsonConfigFileContent(config, ts.sys, host).options;
}

beforeAll(async () => {
  await succeeds(componentPackage, "pnpm run build");
  await Promise.all([succeeds(app, "pnpm run build"), succeeds(host, "pnpm run build")]);
}, 180_000);

describe("the application", () => {
  const assets = join(app, "dist/assets");
  const asset = (extension: string) =>
    readdirSync(assets).find((name) => name.endsWith(extension)) ?? `no ${extension}`;

  it("ships compiled templates and its scoped styles", () => {
    const code = read(assets, asset(".js"));
    const css = read(assets, asset(".css"));
    const [, scope] = /\.board\[(data-v-[\w-]+)\]/.exec(css) ?? [];
    expect(scope).toBeDefined();
    expect(code).toContain(scope);
    expect(code).toContain("left to do");
    expect(code).not.toContain("<TaskItem");
  });

  it("maps a template expression of the bundle to its component", () => {
    const place = origin(assets, asset(".js"), ".title");
    expect(place.source).toBe("src/TaskItem.vue");
    expect(place.text).toMatch(/^(?:task)?\.?title \}\}/);
    expect(place.original).toBe(read(app, "src/TaskItem.vue").replaceAll("\r\n", "\n"));
  });
});

describe("the component package", () => {
  const dist = join(componentPackage, "dist");

  it("holds render functions that import only Vue, its styles and a declaration per component", () => {
    const code = read(dist, "index.js");
    const imported = [...code.matchAll(/\bfrom\s*["']([^"']+)["']/g)].map(([, name]) => name);
    expect(new Set(imported)).toEqual(new Set(["vue"]));
    expect(code).toMatch(/\bcreateElementBlock\b/);
    expect(code).not.toMatch(/\btemplate:/);
    expect(read(dist, "style.css")).toMatch(/\.number-field\[data-v-[\w-]+\]/);
    expect(readdirSync(dist).filter((name) => name.endsWith(".ts"))).toEqual(
      expect.arrayContaining([
        "ChoiceList.d.vue.ts",
        "NumberField.d.vue.ts",
        "index.d.ts",
        "types.d.ts",
      ]),
    );
  });

  it("maps a line of a script to its component", () => {
    const place = origin(dist, "index.js", "previous:");
    expect(place.source).toBe("src/NumberField.vue");
    expect(place.text.trimStart()).toMatch(/^emit\("change", \{ previous: value/);
  });

  it("maps the expression of an attribute to the element that has it", () => {
    const place = origin(dist, "index.js", "selected?.id");
    expect(place.source).toBe("src/ChoiceList.vue");
    expect(place.text).toBe("<li");
  });
});

describe("the host", () => {
  it("has no Vue compiler and no part of Verter among its dependencies", () => {
    const { dependencies, devDependencies } = JSON.parse(read(host, "package.json"));
    expect(Object.keys({ ...dependencies, ...devDependencies }).sort()).toEqual([
      "@verter-examples/building-component-package",
      "typescript",
      "vite",
      "vue",
    ]);
  });

  it("type-checks with plain TypeScript", async () => {
    await succeeds(host, "pnpm run typecheck");
  }, 60_000);

  it("reports every wrong use of a component, at the use", () => {
    const options = hostOptions();
    const contract = join(host, "src/contract.ts");
    // The contract file expects its errors; without the directives they show.
    const source = read(contract).replaceAll("// @ts-expect-error", "// wrong:");
    const wrong = source
      .split("\n")
      .flatMap((line, row) => (line.includes("// wrong:") ? [row] : []));
    expect(wrong).toHaveLength(5);

    const compilerHost = ts.createCompilerHost(options);
    const readSource = compilerHost.getSourceFile;
    compilerHost.getSourceFile = (name, target) =>
      resolve(name) === contract
        ? ts.createSourceFile(name, source, target)
        : readSource(name, target);
    const program = ts.createProgram([contract], options, compilerHost);
    const file = program.getSourceFiles().find(({ fileName }) => resolve(fileName) === contract);
    const reported = program.getSemanticDiagnostics(file).map(({ start = 0 }) => {
      return file?.getLineAndCharacterOfPosition(start).line;
    });
    expect(reported).toEqual(wrong.map((row) => row + 1));
  }, 60_000);
});

describe("a component package whose entry is below the root of its sources", () => {
  const directory = realpathSync.native(mkdtempSync(join(tmpdir(), "verter-nested-")));
  afterAll(() => rmSync(directory, { recursive: true, force: true }));

  const nested = join(directory, "component-package");
  beforeAll(() => {
    for (const name of ["package.json", "tsconfig.json", "tsconfig.build.json"]) {
      cpSync(join(componentPackage, name), join(nested, name));
    }
    cpSync(join(componentPackage, "src"), join(nested, "src/ui"), { recursive: true });
    symlinkSync(join(componentPackage, "node_modules"), join(nested, "node_modules"), "junction");
  });

  /** Without the type check of the fixture: the declarations do not depend on it. */
  function declare(declarations: string, entry = "src/ui/index.ts"): void {
    const written = read(componentPackage, "vite.config.ts")
      .replace("src/index.ts", entry)
      .replace(/declarations: .*, typeCheck: true/, `declarations: ${declarations}`);
    expect(written).toContain(`verter({ declarations: ${declarations} })`);
    writeFileSync(join(nested, "vite.config.ts"), written);
  }

  /** The declaration files a use of `entry` reads from the package, and what is wrong with them. */
  function declaredFrom(entry: string): { files: string[]; problems: string[] } {
    const dist = join(nested, "dist");
    const program = ts.createProgram([join(dist, entry)], { ...hostOptions(), types: [] });
    const declarations = program
      .getSourceFiles()
      .filter(({ fileName }) => resolve(fileName).startsWith(dist));
    return {
      files: declarations.map(({ fileName }) => relative(dist, fileName)).sort(),
      problems: declarations
        .flatMap((file) => program.getSemanticDiagnostics(file))
        .map(({ messageText }) => ts.flattenDiagnosticMessageText(messageText, "\n")),
    };
  }

  it("is not built where the tsconfig leaves open what tsc writes", async () => {
    declare("true");
    const { status, output } = await run(nested, "node node_modules/vite/bin/vite.js build");
    expect(status, output).not.toBe(0);
    expect(output).toMatch(/"declarations" needs "rootDir" in .*tsconfig\.json/);
  }, 60_000);

  /**
   * Adds components that the package names only in types, which no bundle holds,
   * and declarations written by hand, which `tsc` does not copy. One is outside
   * the sources, and one is used inside a function only.
   */
  function nameInTypes(): void {
    const sources = {
      "index.ts": `${read(componentPackage, "src/index.ts")}export type { PanelHandle } from "./handles";\n`,
      "handles.ts": `import type { Inner } from "./inner";
export const first = <T>(items: T[]) => items[0];
export const count = (): number => {
  const inner: Inner = { count: 1 };
  return inner.count;
};
export type PanelHandle = InstanceType<typeof import("./Panel.vue").default>;
`,
      "Panel.vue": `<script setup lang="ts">
import type Badge from "./Badge.vue";
import type { Limits } from "./limits";
defineProps<{ badge?: InstanceType<typeof Badge>; limits?: Limits }>();
</script>
<template><p>panel</p></template>
`,
      "inner.d.ts": `export type { Tool } from "@/tool";
export interface Inner { count: number }
`,
      "limits.d.ts": `import type { Side } from "../../types/side";
import type { Unit } from "./unit";
export interface Limits { most: number; side: Side; unit: Unit }
`,
      "../../types/side.d.ts": 'export type Side = "left" | "right";\n',
      "unit.d.ts": 'export type Unit = "px" | "em";\n',
      "Badge.vue": `<script setup lang="ts">
defineProps<{ count: number }>();
</script>
<template><b>{{ count }}</b></template>
`,
    };
    mkdirSync(join(nested, "types"), { recursive: true });
    for (const [name, source] of Object.entries(sources)) {
      writeFileSync(join(nested, "src/ui", name), source);
    }
  }

  it("puts each declaration where the ones of TypeScript import it from", async () => {
    nameInTypes();
    declare('{ tsconfig: "tsconfig.build.json" }');
    // pnpm would install the copy first, and its workspace is out of reach there.
    await succeeds(nested, "node --run build");

    const components = ["Badge", "ChoiceList", "NumberField", "Panel"];
    const names = [
      ...components.map((name) => `${name}.d.vue.ts`),
      ...["handles.d.ts", "index.d.ts", "limits.d.ts", "types.d.ts", "unit.d.ts"],
    ];
    expect(declaredFrom("ui/index.d.ts")).toEqual({
      files: names.map((name) => join("ui", name)),
      problems: [],
    });
  }, 60_000);

  /** Builds an entry whose only component is beside the project. */
  async function buildShared(tsconfig: string) {
    cpSync(join(componentPackage, "src/NumberField.vue"), join(directory, "shared/Field.vue"));
    cpSync(join(componentPackage, "src/types.ts"), join(directory, "shared/types.ts"));
    writeFileSync(
      join(nested, "src/shared.ts"),
      'export { default as Field } from "../../shared/Field.vue";\n',
    );
    rmSync(join(nested, "dist"), { recursive: true, force: true });
    declare(`{ tsconfig: "${tsconfig}" }`, "src/shared.ts");
    return run(nested, "node node_modules/vite/bin/vite.js build");
  }

  it("declares a component beside the project where the rootDir holds it", async () => {
    const compilerOptions = { rootDir: "..", rootDirs: ["..", "dist"] };
    writeFileSync(
      join(nested, "tsconfig.shared.json"),
      JSON.stringify({
        extends: "./tsconfig.build.json",
        compilerOptions,
        include: ["src/shared.ts"],
      }),
    );
    const { status, output } = await buildShared("tsconfig.shared.json");
    expect(status, output).toBe(0);
    await succeeds(nested, "node node_modules/typescript/bin/tsc -p tsconfig.shared.json");

    const { files, problems } = declaredFrom("component-package/src/shared.d.ts");
    expect(files).toContain(join("shared", "Field.d.vue.ts"));
    expect(problems).toEqual([]);
  }, 60_000);

  it("is not built with a component outside the rootDir", async () => {
    const { status, output } = await buildShared("tsconfig.build.json");
    expect(status, output).not.toBe(0);
    expect(output).toMatch(/shared\/Field\.vue.*outside "rootDir"/);
  }, 60_000);

  it("is not built with an import that a user of the package cannot resolve", async () => {
    const { compilerOptions, include } = JSON.parse(read(componentPackage, "tsconfig.json"));
    writeFileSync(
      join(nested, "tsconfig.json"),
      JSON.stringify({
        compilerOptions: { ...compilerOptions, paths: { "@/*": ["./src/*"] } },
        include,
      }),
    );
    writeFileSync(
      join(nested, "src/ui/Aliased.vue"),
      `<script setup lang="ts">
import type { NumberFieldChange } from "@/ui/types";
defineProps<{ change: NumberFieldChange }>();
</script>
<template><p>{{ change.next }}</p></template>
`,
    );
    writeFileSync(
      join(nested, "src/aliased.ts"),
      'export { default as Aliased } from "./ui/Aliased.vue";\n',
    );
    declare('{ tsconfig: "tsconfig.build.json" }', "src/aliased.ts");

    const { status, output } = await run(nested, "node node_modules/vite/bin/vite.js build");
    expect(status, output).not.toBe(0);
    expect(output).toMatch(/Aliased\.vue: cannot write a declaration file: .*"@\/ui\/types"/);
  }, 60_000);

  it.each([
    {
      what: "imports what a user of the package cannot resolve",
      file: "types/written.d.ts",
      source: 'export type { NumberFieldChange as Written } from "@/ui/types";\n',
      rootDir: "src",
      error: /written\.d\.ts: cannot write a declaration file: .*"@\/ui\/types"/,
    },
    {
      what: "the written declarations would not find",
      file: "src/written.d.ts",
      source: "export interface Written { next: number }\n",
      rootDir: "src/ui",
      error: /src\/written\.d\.ts.*outside "rootDir"/,
    },
  ])(
    "is not built with a declaration by hand that $what",
    async (byHand) => {
      const specifier = relative("src/ui", byHand.file).replaceAll("\\", "/").replace(".d.ts", "");
      mkdirSync(join(nested, "types"), { recursive: true });
      writeFileSync(join(nested, byHand.file), byHand.source);
      writeFileSync(
        join(nested, "tsconfig.written.json"),
        JSON.stringify({
          extends: "./tsconfig.build.json",
          compilerOptions: { rootDir: byHand.rootDir },
        }),
      );
      writeFileSync(
        join(nested, "src/ui/ByHand.vue"),
        `<script setup lang="ts">
import type { Written } from "${specifier}";
defineProps<{ written?: Written }>();
</script>
<template><p>by hand</p></template>
`,
      );
      writeFileSync(
        join(nested, "src/ui/written.ts"),
        'export { default as ByHand } from "./ByHand.vue";\n',
      );
      declare('{ tsconfig: "tsconfig.written.json" }', "src/ui/written.ts");

      const { status, output } = await run(nested, "node node_modules/vite/bin/vite.js build");
      expect(status, output).not.toBe(0);
      expect(output).toMatch(byHand.error);
    },
    60_000,
  );
});

describe("type checking in the build", () => {
  const directory = realpathSync.native(mkdtempSync(join(tmpdir(), "verter-building-")));
  afterAll(() => rmSync(directory, { recursive: true, force: true }));

  it("fails on a wrong template expression at its place in the component", async () => {
    for (const name of ["index.html", "package.json", "src", "tsconfig.json", "vite.config.ts"]) {
      cpSync(join(app, name), join(directory, name), { recursive: true });
    }
    symlinkSync(join(app, "node_modules"), join(directory, "node_modules"), "junction");
    const component = join(directory, "src/TaskItem.vue");
    const source = read(component).replace("{{ task.title }}", "{{ task.titel }}");
    writeFileSync(component, source);
    const before = source.slice(0, source.indexOf("task.titel")).split("\n");

    const { status, output } = await run(directory, "node node_modules/vite/bin/vite.js build");
    expect(status).not.toBe(0);
    expect(output).toContain(
      `TaskItem.vue:${before.length}:${(before.at(-1) ?? "").length + 1}: TS2551`,
    );
    expect(readdirSync(directory)).not.toContain("dist");
  }, 60_000);
});
