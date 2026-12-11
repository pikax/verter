import assert from "node:assert/strict";
import * as vscode from "vscode";
import {
  FIXTURE_NAME,
  ensureTypeProviderSynced,
  findPosition,
  getDefinitions,
  hoverText,
  measureHover,
  openReadyCached,
  openVueFile,
  pollBudget,
  waitForDiagnosticsSettled,
} from "../helpers";
import { pollUntilWithin } from "../lib/polling";

suite("Barrel exports", function () {
  let app: vscode.TextDocument;
  let barrel: vscode.TextDocument;
  let component: vscode.Uri;

  suiteSetup(async function () {
    assert.equal(FIXTURE_NAME, "barrel-exports");
    await ensureTypeProviderSynced();
    app = await openReadyCached("src/App.vue");
    barrel = await openVueFile("src/components/index.ts");
    component = vscode.Uri.joinPath(barrel.uri, "..", "Overlay.vue");
  });

  function position(doc: vscode.TextDocument, needle: string, offset: number) {
    const pos = findPosition(doc, needle, offset);
    assert.ok(pos, `missing "${needle}" in ${doc.fileName}`);
    return pos;
  }

  async function definitionUris(doc: vscode.TextDocument, needle: string, offset: number) {
    const pos = position(doc, needle, offset);
    const locations = await pollUntilWithin(
      `definition of ${needle} in ${doc.fileName}`,
      () => getDefinitions(doc.uri, pos),
      (results) => results.length > 0,
      pollBudget("barrelDefinitionSettle"),
    );
    return locations.map((location) => location.uri.toString());
  }

  test("barrel imports resolve and only the unlabeled Button reports a prop error", async function () {
    const diagnostics = await waitForDiagnosticsSettled(app.uri);
    const errors = diagnostics
      .map((d) => ({
        code: Number(typeof d.code === "object" ? d.code.value : d.code),
        line: d.range.start.line,
        message: d.message,
      }))
      .filter(({ code }) => [2307, 2322, 2769].includes(code));
    const incompleteButton = position(app, "<Button />", 1);
    // The empty tag is also the completion probe. Its required label must be diagnosed.
    assert.deepEqual(
      errors.map(({ code, line }) => ({ code, line })),
      [{ code: 2322, line: incompleteButton.line }],
      errors.map(({ message }) => message).join("\n"),
    );
    assert.match(errors[0].message, /Property 'label' is missing/);
  });

  test("hover on the barrel export exposes the component props", async function () {
    const { hovers } = await measureHover(barrel.uri, position(barrel, "as Overlay", 3));
    const content = hovers.map(hoverText).join("\n");
    assert.match(content, /\b(zIndex|lockScroll|duration)\b/);
    assert.doesNotMatch(content, /DefineComponent<\{\}, \{\}|:\s*any\b/);
  });

  test("the barrel module specifier opens the authored component definition", async function () {
    const targets = await definitionUris(barrel, "./Overlay.vue", 2);
    assert.equal(targets[0], component.toString());
  });

  test("the barrel export name resolves to the authored component", async function () {
    const targets = await definitionUris(barrel, "as Overlay", 3);
    assert.equal(targets[0], component.toString());
  });

  test("the imported component binding resolves to the authored component", async function () {
    const targets = await definitionUris(app, "{ Overlay, Button }", 2);
    assert.ok(
      targets.includes(component.toString()),
      `expected ${component.fsPath}, got ${targets}`,
    );
    for (const target of targets) {
      assert.doesNotMatch(vscode.Uri.parse(target).path, /\.vue\.(?:d\.ts|tsx?)$/);
    }
  });

  test("revealing the barrel export opens the authored component", async function () {
    const editor = await vscode.window.showTextDocument(barrel);
    const start = position(barrel, "as Overlay", 3);
    editor.selection = new vscode.Selection(start, start);
    const config = vscode.workspace.getConfiguration("editor");
    const setting = "gotoLocation.multipleDefinitions";
    const previous = config.inspect<string>(setting)?.workspaceValue;
    await config.update(setting, "goto", vscode.ConfigurationTarget.Workspace);
    try {
      await vscode.commands.executeCommand("editor.action.revealDefinition");
      await pollUntilWithin(
        "reveal barrel export in " + component.fsPath,
        async () => vscode.window.activeTextEditor?.document.uri.toString(),
        (uri) => uri === component.toString(),
        pollBudget("revealDefinition"),
        undefined,
        (uri) => String(uri),
      );
    } finally {
      await config.update(setting, previous, vscode.ConfigurationTarget.Workspace);
    }
  });
});
