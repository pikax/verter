import { test, expect } from "@playwright/test";

test.describe("Header controls", () => {
  test.beforeEach(async ({ page }) => {
    await page.goto("/");
  });

  test("displays Verter Playground title", async ({ page }) => {
    await expect(
      page.locator("header").getByText("Verter Playground", { exact: true }),
    ).toBeVisible();
  });

  test("switches the compiler to production mode", async ({ page }) => {
    const toggle = page.getByTitle("Toggle Production mode");
    await expect(toggle).toHaveText("DEV");
    await toggle.click();
    await expect(toggle).toHaveText("PROD");
  });

  test("enables server-side rendering", async ({ page }) => {
    const toggle = page.getByTitle("Toggle SSR mode");
    await expect(toggle).toHaveText("SSR OFF");
    await toggle.click();
    await expect(toggle).toHaveText("SSR ON");
  });

  test("switches from automatic to manual saving", async ({ page }) => {
    await page.getByRole("button", { name: "Auto ON", exact: true }).click();
    await expect(page.getByRole("button", { name: "Auto OFF", exact: true })).toHaveAttribute(
      "title",
      "Manual save (Ctrl+S)",
    );
  });

  test("shows the most recent Verter compile time", async ({ page }) => {
    await expect(page.locator("header .timing-item")).toHaveText(/^\s*V:\s*\d+(?:\.\d+)?ms\s*$/);
  });
});
