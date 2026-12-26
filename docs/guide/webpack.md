# webpack Integration

::: warning Pre-Release
Verter is pre-release software. APIs may change between releases — see the [API Stability](/api-stability) document.
:::

Verter provides a webpack plugin through `@verter/unplugin`. It replaces `vue-loader` for compiling Vue Single File Components.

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

## Configuration

```js
// webpack.config.js
const VerterWebpack = require("@verter/unplugin/webpack").default;

module.exports = {
  plugins: [VerterWebpack()],
};
```

Or with ES module syntax:

```ts
// webpack.config.ts
import VerterWebpack from "@verter/unplugin/webpack";

export default {
  plugins: [VerterWebpack()],
};
```

## Style Loaders

Verter handles Vue SFC compilation, but you still need standard webpack loaders for CSS processing. Make sure you have the appropriate style loaders configured:

```js
// webpack.config.js
const VerterWebpack = require("@verter/unplugin/webpack").default;

module.exports = {
  plugins: [VerterWebpack()],
  module: {
    rules: [
      {
        test: /\.css$/,
        use: ["style-loader", "css-loader"],
      },
      // Add loaders for preprocessors as needed:
      {
        test: /\.scss$/,
        use: ["style-loader", "css-loader", "sass-loader"],
      },
      {
        test: /\.less$/,
        use: ["style-loader", "css-loader", "less-loader"],
      },
    ],
  },
};
```

`<style lang="less">` and `<style lang="stylus">` are compiled by your own rule for the language (`/\.less$/`, `/\.stylus$/`). A scoped block needs `css-loader` in that rule, in front of the loader of the language: Verter scopes the CSS between the two. CSS modules, and `v-bind()` in a scoped block, are supported in CSS, SCSS and Sass only.

## HMR Behavior

Verter does not update a mounted component in place. webpack-dev-server accepts the changed module, and the component on the page keeps its old output until you reload. Set `devServer.hot` to `false` to have the dev server reload the page for you.

## Options

All options from the [Vite integration guide](./vite#options) are available:

- [`include`](./vite#include) -- File patterns to include
- [`componentId`](./vite#componentid) -- Custom component ID generator
- [`preCompile`](./vite#precompile) -- Pre-compile `.vue` files at build start
- [`crossFileOptimize`](./vite#crossfileoptimize) -- Cross-file prop constness optimization
- [`typeCheck`](./vite#typecheck) -- Check types when a build starts
- [`template`](./vite#template) -- Accepted for compatibility

`declarations` is not offered under webpack.

```js
const VerterWebpack = require("@verter/unplugin/webpack").default;

module.exports = {
  plugins: [
    VerterWebpack({
      preCompile: true,
    }),
  ],
};
```
