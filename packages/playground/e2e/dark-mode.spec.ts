import { test, expect } from "@playwright/test";

test.describe("Dark mode", () => {
  test("switches between light and dark mode", async ({ page }) => {
    await page.emulateMedia({ colorScheme: "light" });
    await page.goto("/");
    const html = page.locator("html");
    const enableDark = page.getByTitle("Dark mode", { exact: true });
    await expect(enableDark).toBeVisible();
    await expect(html).not.toContainClass("dark");
    await enableDark.click();
    await expect(html).toContainClass("dark");
    await page.getByTitle("Light mode", { exact: true }).click();
    await expect(html).not.toContainClass("dark");
  });

  test("respects a dark color scheme on load", async ({ page }) => {
    await page.emulateMedia({ colorScheme: "dark" });
    await page.goto("/");
    await expect(page.locator("html")).toContainClass("dark");
  });
});
