# Building with Verter

Verter can be the only Vue compiler of a build. This page builds two things with
it: an application, and a package of components that is compiled ahead of time so
that whoever installs it needs neither Verter nor another Vue compiler.

Both examples are in the repository, under
[`examples/building`](https://github.com/pikax/verter/tree/main/examples/building):

| Directory           | What it is                                                                 |
| ------------------- | -------------------------------------------------------------------------- |
| `app`               | An application of three components, built with Vite                        |
| `component-package` | Two components, one generic, built to JavaScript, a style and declarations |
| `host`              | An application that uses the package, with plain TypeScript and Vite       |

## Prerequisites

- Node.js 22 or later.
- Windows (x64), macOS (x64, arm64) or Linux (x64, arm64; glibc or musl). The
  compiler is a prebuilt binary that comes with the npm package. No Rust
  toolchain is needed.
- `@verter/unplugin` and Vue 3. The examples use Vite 8 and Vue 3.6.
- For type checking, `verter-tsc` and `typescript@7.1.0-beta`, which it runs.

The options `declarations` and `typeCheck` come with the first release after
`v0.0.1-beta.7`. Use the same version of `@verter/unplugin` and `verter-tsc`.

`@vitejs/plugin-vue` and `@vue/compiler-sfc` are not needed. Remove the former:
two plugins cannot both compile `.vue` files.

## An application

```sh
pnpm add vue
pnpm add -D vite @verter/unplugin verter-tsc typescript@7.1.0-beta
```

```ts
// vite.config.ts
import { defineConfig } from "vite";
import verter from "@verter/unplugin/vite";

export default defineConfig({
  plugins: [verter({ typeCheck: true })],
  build: { sourcemap: true },
});
```

`vite build` writes the production build. `vite` starts the development server,
where a change to a `.vue` file reloads the page: Verter does not update a
mounted component in place, so the state of the page is lost.

## A component package

```ts
// vite.config.ts
import { defineConfig } from "vite";
import verter from "@verter/unplugin/vite";

export default defineConfig({
  plugins: [verter({ declarations: { tsconfig: "tsconfig.build.json" }, typeCheck: true })],
  build: {
    sourcemap: true,
    lib: { entry: "src/index.ts", formats: ["es"], fileName: "index", cssFileName: "style" },
    rolldownOptions: { external: ["vue"] },
  },
});
```

The templates become render functions, the styles go to one CSS file, and Vue
stays an import. `declarations` writes one file for every component:

```text
dist/index.js            the components, importing "vue"
dist/index.js.map
dist/style.css           the styles
dist/ChoiceList.d.vue.ts
dist/NumberField.d.vue.ts
dist/index.d.ts          written by tsc
dist/types.d.ts          written by tsc
```

Verter declares the components; TypeScript declares your `.ts` files. Run it
after Vite, with a tsconfig that finds the components' declarations in `dist`:

```json
{
  "extends": "./tsconfig.json",
  "compilerOptions": {
    "noEmit": false,
    "declaration": true,
    "emitDeclarationOnly": true,
    "rootDir": "src",
    "outDir": "dist",
    "rootDirs": ["src", "dist"],
    "allowArbitraryExtensions": true
  },
  "include": ["src/**/*.ts"]
}
```

```json
{
  "files": ["dist"],
  "types": "./dist/index.d.ts",
  "exports": {
    ".": { "types": "./dist/index.d.ts", "import": "./dist/index.js" },
    "./style.css": "./dist/style.css"
  },
  "sideEffects": ["**/*.css"],
  "scripts": { "build": "vite build && tsc -p tsconfig.build.json" },
  "peerDependencies": { "vue": "^3.5.0 || ^3.6.0-rc.0" }
}
```

A declaration imports `./types` when its component does, so both tools have to
write the same layout: here `src/` becomes `dist/` for either. `tsc` starts at
its `rootDir`, and Verter takes that from the tsconfig you name, the one `tsc`
runs with. `declarations: true` reads `tsconfig.json`. A tsconfig that states no
`rootDir` stops the build, because the two layouts could differ. A component that
is only named in a type, by a component or by a `.ts` file, is in no bundle and
gets its declaration all the same. A `.d.ts` file that you wrote by hand and that
these import is copied to its place in that layout, because `tsc` does not copy
it. One outside `rootDir` stays where it is and has to be among the `files` of your
package; the build stops if the declarations would not find it there.

A declaration keeps the imports of its component as they are written, and the
host has neither your `paths` nor your bundler's aliases. A type that a component
publishes therefore has to come from a relative path, from a package under
`dependencies` or `peerDependencies`, or from the `imports` of your
`package.json`. It can also name your own package. A package, yours or another,
can be named only by a path that its `exports` list or, without `exports`, that
leads to one of its files.
In a package that is `private`, `devDependencies` count too. Any other import in
a declaration stops the build. `tsc` does not check this for the `.ts` files it
declares.

### Using the package

The host installs the package and Vue. It imports the style itself:

```ts
import { NumberField } from "@verter-examples/building-component-package";
import "@verter-examples/building-component-package/style.css";
import { h } from "vue";

h(NumberField, { label: "Width", value: 2 });
h(NumberField, { label: "Width", value: "2" }); // error: string is not a number
```

A bundler without a Vue plugin has to state Vue's feature flags itself, or Vue
warns in the browser. `host/vite.config.ts` shows them. In an application built
with Verter's Vite plugin they are set, unless the project states its own.

Plain `tsc` checks the props, events, slots and generic parameters.
`host/src/contract.ts` holds the uses that must not compile.

## Checking types in the build

With `typeCheck: true`, `vite build` runs `verter-tsc` on the project first and
fails on a type error, in a script or in a template:

```text
[verter] src/TaskItem.vue:15:8: TS2551: Property 'titel' does not exist on type 'Task'. Did you mean 'title'?
```

The position is that of the template expression, or of the script code, in the
`.vue` file. The tsconfig is `tsconfig.json` in the project root;
`typeCheck: { tsconfig: "tsconfig.app.json" }` names another. A tsconfig whose
`include` covers no component is an error too, so a check that saw nothing does
not pass. The development server does not check types; the editor and
`verter-tsc` do.

## Source maps

With `build.sourcemap`, positions in the built JavaScript map to the `.vue` file:

- Script code and interpolations (`{{ }}`) map to their own position.
- The expression of an attribute, an event or a `key` maps to the start tag of
  its element.

Vite writes no source maps for CSS in a build, so positions in the CSS file do
not map back. In development `css.devSourcemap` turns them on.

## What is not supported

A construct Verter cannot compile fails the build with its name, file, line and
column. These are the known ones:

| Construct                                                      | What happens                                                                                       |
| -------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| A preprocessor that is not installed (Pug, Sass, Less, ...)    | Error at the block. Install the preprocessor                                                       |
| A `lang` no preprocessor is known for                          | Error at the block                                                                                 |
| `src` naming a file that cannot be read                        | Error at the block                                                                                 |
| Custom elements (`isCustomElement`)                            | Error at the tag. Without the option, the tag compiles as a component that Vue looks up by name    |
| `delimiters` other than `{{ }}`                                | Error when the plugin starts                                                                       |
| A custom block with `lang` and no `customBlocks` handler       | Error at the block                                                                                 |
| A custom block without `lang` that no plugin handles           | The bundler's own error. It names the file and `type=<block>`, not the position in the `.vue` file |
| A macro called twice                                           | Error at the second call                                                                           |
| `declarations` under webpack, Rspack, esbuild or Farm          | Error when the plugin starts                                                                       |
| Less or Stylus with `scoped`, outside Vite, webpack and Rspack | Error at the block                                                                                 |
| Less or Stylus as a CSS module, outside Vite                   | Error at the block                                                                                 |
| `v-bind()` in scoped Less or Stylus, outside Vite              | Error naming the component                                                                         |
| Declaration files for Svelte components                        | None are written                                                                                   |
| Declaration files for components outside `rootDir`             | Error naming the component                                                                         |
| Declaration files that import through an alias                 | Error naming the file and the import                                                               |
| Updating a mounted component in development                    | Not offered; the page reloads                                                                      |

Every other `template` option of `@vitejs/plugin-vue` is accepted and has no
effect.
