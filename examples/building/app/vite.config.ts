import { defineConfig } from "vite";
import verter from "@verter/unplugin/vite";

export default defineConfig({
  plugins: [verter({ typeCheck: true })],
  build: { sourcemap: true },
});
