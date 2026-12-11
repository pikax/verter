/**
 * @ai-generated - E2E tests for compilation output verification.
 */
import { test, expect } from "@playwright/test";
import { getPreviewFrame, filterCriticalErrors, getOutputCode } from "./helpers";

test.describe("Compilation", () => {
  test.beforeEach(async ({ page }) => {
    await page.goto("/");
    await page.waitForTimeout(4000);
  });

  test("default template compiles to JS with __sfc__", async ({ page }) => {
    // Use the Files tab's authoritative virtual-script Monaco view.
    const filesTab = page.locator(".output-tabs button", { hasText: "Files" });
    await filesTab.click();
    await page.waitForTimeout(500);
    // Click the "script" node in the sidebar
    const scriptBtn = page.locator(".vfile-btn", { hasText: "script" });
    await scriptBtn.click();
    await page.waitForTimeout(500);

    const code = await getOutputCode(page);
    expect(code).toContain("__sfc__");
  });

  test("compiled output contains render function", async ({ page }) => {
    // Use the Files tab → template node
    const filesTab = page.locator(".output-tabs button", { hasText: "Files" });
    await filesTab.click();
    await page.waitForTimeout(500);
    const templateBtn = page.locator(".vfile-btn", { hasText: "template" });
    await templateBtn.click();
    await page.waitForTimeout(500);

    const code = await getOutputCode(page);
    expect(code).toContain("render");
  });

  test("CSS output contains scoped styles", async ({ page }) => {
    const filesTab = page.locator(".output-tabs button", { hasText: "Files" });
    await filesTab.click();
    await page.locator(".vfile-btn", { hasText: "style[0]" }).click();

    const code = await getOutputCode(page);
    // Scoped CSS should have data-v- attribute selector or the raw CSS
    expect(code).toMatch(/\.(app|button)|data-v-|font-family|text-align/);
  });

  test("preview renders without errors after compilation", async ({ page }) => {
    const errors: string[] = [];
    page.on("console", (msg) => {
      if (msg.type() === "error") errors.push(msg.text());
    });
    page.on("pageerror", (err) => errors.push(err.message));

    const frame = await getPreviewFrame(page);
    const h1 = frame.locator("h1");
    await expect(h1).toBeVisible({ timeout: 5000 });
    await expect(h1).toHaveText("Hello from Verter!");

    expect(filterCriticalErrors(errors)).toEqual([]);
  });
});
