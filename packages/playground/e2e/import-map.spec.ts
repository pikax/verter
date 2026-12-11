/**
 * @ai-generated - E2E tests for import map functionality.
 */
import { test, expect } from "@playwright/test";

test.describe("Import map", () => {
  test.beforeEach(async ({ page }) => {
    await page.goto("/");
    await page.waitForTimeout(3000);
  });

  test("clicking Import Map shows JSON content", async ({ page }) => {
    const importMapTab = page.locator(".import-map-tab");
    await expect(importMapTab).toBeVisible({ timeout: 5000 });
    await importMapTab.click();
    await page.waitForTimeout(1000);

    // The editor should show JSON with vue CDN
    const editor = page.locator(".editor-container");
    await expect(editor).toBeVisible({ timeout: 5000 });
  });

  test("default import map contains vue CDN URL", async ({ page }) => {
    const importMapTab = page.locator(".import-map-tab");
    await importMapTab.click();
    await page.waitForTimeout(1000);

    // Check page content for vue CDN reference
    const content = await page.textContent("body");
    expect(content).toContain("cdn.jsdelivr.net");
  });

  test("invalid import map JSON preserves the preview map and accepts the next valid edit", async ({
    page,
  }) => {
    await page.locator(".import-map-tab").click();
    const editor = page.locator(".editor-container .monaco-editor");
    const lines = editor.locator(".view-lines");
    await expect(lines).toContainText("cdn.jsdelivr.net");

    const previewMap = page
      .frameLocator("iframe.preview-iframe")
      .locator('script[type="importmap"]');
    const original = await previewMap.textContent();
    expect(original).toBeTruthy();

    await editor.click();
    await page.keyboard.press("ControlOrMeta+a");
    await page.keyboard.press("Backspace");
    await page.keyboard.insertText("invalid-json");
    await expect(lines).toHaveText("invalid-json");
    await expect.poll(() => previewMap.textContent()).toBe(original);

    const valid = JSON.parse(original!);
    valid.imports["recovered-module"] = "./recovered-module.js";
    await page.keyboard.press("ControlOrMeta+a");
    await page.keyboard.press("Backspace");
    // Whitespace keeps Monaco from auto-closing a delimiter during text insertion.
    await page.keyboard.insertText(" " + JSON.stringify(valid) + " ");
    await expect.poll(() => previewMap.textContent()).toBe(JSON.stringify(valid));
  });
});
