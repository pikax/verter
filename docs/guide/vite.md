# Vite Integration

::: warning Pre-Release
Verter is pre-release software. APIs may change between releases — see the [API Stability](/api-stability) document.
:::

Verter provides a Vite plugin that serves as a drop-in replacement for `@vitejs/plugin-vue`. It registers itself as `vite:vue` so that downstream plugins (such as `unplugin-vue-macros` and `unplugin-vue-i18n`) that discover the Vue plugin by name continue to work.

## Installation

::: code-group

```sh [pnpm]
pnpm add -D @verter/unplugin
```

```sh [npm]
npm install -D @verter/unplugin
```

```sh [yarn]
yarn add -D @verter/unplugin
```

:::

## Basic Configuration

```ts
// vite.config.ts
import { defineConfig } from "vite";
import VerterVite from "@verter/unplugin/vite";

export default defineConfig({
  plugins: [VerterVite()],
});
```

## Options

All options are optional. The plugin works with zero configuration for standard Vue projects.

### `include`

**Type:** `string | RegExp | (string | RegExp)[]`
**Default:** `[/\.vue$/]`

File patterns to include for Vue SFC compilation. Matches the `include` option from `@vitejs/plugin-vue`.

```ts
VerterVite({
  include: [/\.vue$/, /\.custom\.vue$/],
});
```

### `componentId`

**Type:** `(filename: string, source: string, isProd: boolean) => string`
**Default:** Hash-based ID generation

Custom component ID generator. The ID is used for scoped CSS (`data-v-xxxxxxxx`).

```ts
VerterVite({
  componentId: (filename, source, isProd) => {
    // Return a unique string ID for this component
    return myCustomHash(filename);
  },
});
```

### `preCompile`

**Type:** `boolean`
**Default:** `false`

Pre-compile all `.vue` files during Vite's `buildStart` phase. This scans the project root for `.vue` files (excluding `node_modules` and dot-directories), compiles each one, and populates an internal cache. When Vite's `transform()` hook later processes the same file, it gets an instant cache hit if the source has not been modified by other plugins.

```ts
VerterVite({
  preCompile: true,
});
```

This is particularly useful for large projects where you want to front-load compilation work. Files in `node_modules` are excluded from scanning and compile on-demand during `transform()`.

### `crossFileOptimize`

**Type:** `boolean`
**Default:** `false`

Enable cross-file prop constness optimization. Requires `preCompile: true`. Only effective in production builds.

After all files are pre-compiled, Verter analyzes the render tree to determine which props are always passed constant values by every parent component. Those props skip dynamic tracking in the compiled output, reducing runtime overhead.

```ts
VerterVite({
  preCompile: true,
  crossFileOptimize: true,
});
```

### `declarations`

**Default:** `false`

Writes one declaration file for every Vue component of the build: `src/Field.vue` gives `Field.d.vue.ts`, with its props, events, slots and generic parameters. Offered under Vite, Rollup and Rolldown; other bundlers refuse the option.

```ts
VerterVite({ declarations: true });
VerterVite({ declarations: { tsconfig: "tsconfig.build.json" } });
```

The files are laid out from the `rootDir` of `tsconfig.json`, or of the tsconfig you name: the one `tsc` writes your other declarations with. The build fails when that states no `rootDir`: its files would import others from the wrong place. Only a project without a `tsconfig.json` and without `.ts` files needs none; its files start at the deepest directory that holds the entries and the components.

That `rootDir` has to hold every component of the build, also one beside the project root. The build fails for a component outside it, as `tsc` does for a `.ts` file. See [Building with Verter](/building#a-component-package).

### `typeCheck`

**Default:** `false`

Checks the project with `verter-tsc` when a build starts, and fails the build at the first type error, templates included. It needs the `verter-tsc` package. A Vite dev server does not check.

```ts
VerterVite({ typeCheck: true });
VerterVite({ typeCheck: { tsconfig: "tsconfig.app.json" } });
```

The tsconfig is `tsconfig.json` in the build's root directory unless you name another one, and its `include` must cover the `.vue` files. See [Building with Verter](/building#checking-types-in-the-build).

### `template`

**Type:** `object`
**Default:** `undefined`

Accepted so that a configuration written for `@vitejs/plugin-vue` still loads. None of its options changes the output:

- `compilerOptions.isCustomElement`: custom elements are not supported. A tag the function accepts, and that is not an imported component, fails the build at that tag. Without the function such a tag compiles as a component that Vue looks up by name.
- `compilerOptions.delimiters`: anything but `{{ }}` is refused.

## Migration from @vitejs/plugin-vue

1. Install `@verter/unplugin`:

   ```sh
   pnpm add -D @verter/unplugin
   ```

2. Update your Vite config:

   ```ts
   // Before
   import vue from "@vitejs/plugin-vue";

   export default defineConfig({
     plugins: [vue()],
   });

   // After
   import VerterVite from "@verter/unplugin/vite";

   export default defineConfig({
     plugins: [VerterVite()],
   });
   ```

3. Optionally remove the old plugin:

   ```sh
   pnpm remove @vitejs/plugin-vue
   ```

`defineModel` and the reactive destructure of `defineProps()` need no option. Custom elements (`template.compilerOptions.isCustomElement`) and other delimiters are not supported; [Building with Verter](/building#what-is-not-supported) lists every known gap.

## HMR Behavior

A change to a `.vue` file reloads the page, whichever block changed. Verter does not update a mounted component in place, so the state of the page is lost. Other files update as Vite does it.

## Build Timing

Set the `VERTER_TIMING` environment variable to see per-file compilation timing in the terminal output:

```sh
VERTER_TIMING=1 pnpm build
```

This logs the time spent compiling each `.vue` file, which is useful for identifying slow components in large projects.
