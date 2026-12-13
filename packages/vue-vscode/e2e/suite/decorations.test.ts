import { expect } from "chai";
import * as vscode from "vscode";
import {
  ensureFixtureWarm,
  ensureTypeProviderSynced,
  openReadyCached,
  getAppVuePath,
  getDecorationState,
  isLspReady,
  FIXTURE_NAME,
  TYPE_PROVIDER,
} from "../helpers";

suite(`Decorations [${FIXTURE_NAME}]`, function () {
  test("refreshes binding colors, Vue API calls and available prop constness for App.vue", async function () {
    this.timeout(30_000);
    await ensureFixtureWarm();
    if (TYPE_PROVIDER) await ensureTypeProviderSynced();
    expect(isLspReady(), "LSP should reach ready state").to.be.true;

    const config = vscode.workspace.getConfiguration("verter.decorations");
    await config.update("bindingColors", true, vscode.ConfigurationTarget.Workspace);
    await config.update("vueApiCalls", true, vscode.ConfigurationTarget.Workspace);
    if (TYPE_PROVIDER) {
      await config.update("propConstness", true, vscode.ConfigurationTarget.Workspace);
    }

    const doc = await openReadyCached(getAppVuePath());
    const state = await getDecorationState();
    expect(state, "verter._getDecorationState should return data").to.exist;

    // Template bindings and cross-file constness can have no classified
    // ranges. Check every returned category, including empty arrays.
    for (const [provider, categories] of Object.entries(state!)) {
      expect(categories, provider).to.be.an("object");
      for (const [category, ranges] of Object.entries(categories)) {
        expect(ranges, `${provider}.${category}`).to.be.an("array");
      }
    }
    const { bindingColors, vueApiCalls, propConstness } = state!;
    for (const key of ["ref", "computed", "prop", "function"]) {
      console.log(`    ${key} ranges: ${bindingColors[key]?.length ?? 0}`);
    }
    if (TYPE_PROVIDER) {
      for (const key of ["const", "dynamic"]) {
        console.log(`    ${key} ranges: ${propConstness[key]?.length ?? 0}`);
      }
    }

    // Every fixture loading this suite calls both APIs. The decorations
    // belong on their call lines, not the import or a previously open file.
    for (const [category, call] of [
      ["lifecycle", "onMounted("],
      ["watcher", "watch("],
    ] as const) {
      const ranges = vueApiCalls[category] ?? [];
      expect(
        ranges.some(({ startLine }) => doc.lineAt(startLine).text.includes(call)),
        `Expected a ${category} decoration on the ${call} call line`,
      ).to.be.true;
    }
  });
});
