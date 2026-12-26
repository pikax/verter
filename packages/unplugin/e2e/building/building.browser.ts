import { expect, test, type Page } from "@playwright/test";

/** Opens a page and returns the errors it reports from then on. */
async function open(page: Page, url: string): Promise<string[]> {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(String(error)));
  page.on("console", (message) => {
    if (message.type() === "error" || message.type() === "warning") errors.push(message.text());
  });
  await page.goto(url);
  return errors;
}

test("the built application renders, applies its scoped styles and updates", async ({ page }) => {
  const errors = await open(page, "http://127.0.0.1:4111");

  await expect(page.locator(".board h1")).toHaveText("Tasks");
  const task = page.locator('[data-task="2"]');
  await expect(task).toHaveText("Extract the styles");
  await expect(task).toHaveCSS("color", "rgb(120, 0, 0)");
  await expect(page.locator(".summary")).toHaveText("1 left to do");

  await task.click();
  await expect(task).toHaveCSS("color", "rgb(0, 120, 0)");
  await expect(page.locator(".summary")).toHaveText("0 left to do");
  expect(errors).toEqual([]);
});

test("the built package renders in a host without a component compiler", async ({ page }) => {
  const errors = await open(page, "http://127.0.0.1:4112");

  const field = page.locator(".number-field");
  await expect(field.locator(".label")).toHaveText("Width: 2");
  await expect(field).toHaveCSS("color", "rgb(10, 20, 30)");

  await field.getByRole("button", { name: "Increase" }).click();
  await expect(field.locator(".label")).toHaveText("Width: 3");
  await page.locator(".choice-list li", { hasText: "large" }).click();
  await expect(page.locator(".choice-list li.selected")).toHaveText("large");
  await expect(page.locator("output")).toHaveText("3 large");
  expect(errors).toEqual([]);
});
