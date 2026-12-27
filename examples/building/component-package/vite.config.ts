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
