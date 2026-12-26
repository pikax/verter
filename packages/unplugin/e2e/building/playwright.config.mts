import { fileURLToPath } from "node:url";
import { defineConfig } from "@playwright/test";

const fixtures = fileURLToPath(new URL("../../../../examples/building", import.meta.url));

/** Serves the files the production build of a fixture wrote, and needs nothing else of it. */
const serve = (fixture: string, port: number) => ({
  command: `node node_modules/sirv-cli/bin.js "${fixtures}/${fixture}/dist" --host 127.0.0.1 --port ${port}`,
  cwd: fileURLToPath(new URL("../..", import.meta.url)),
  url: `http://127.0.0.1:${port}`,
});

export default defineConfig({
  testDir: ".",
  testMatch: "*.browser.ts",
  outputDir: "temp",
  timeout: 10_000,
  forbidOnly: true,
  reporter: "list",
  webServer: [serve("app", 4111), serve("host", 4112)],
  use: { headless: true },
});
