import { defineConfig } from "vite";

export default defineConfig({
  // Vue reads these flags at build time. A Vue plugin would state them.
  define: {
    __VUE_OPTIONS_API__: true,
    __VUE_PROD_DEVTOOLS__: false,
    __VUE_PROD_HYDRATION_MISMATCH_DETAILS__: false,
  },
});
