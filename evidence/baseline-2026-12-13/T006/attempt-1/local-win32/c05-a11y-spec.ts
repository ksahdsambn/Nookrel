import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");

test("renders zh-CN by default and switches to en with zero axe-core violations", async ({ page }) => {
  const consoleErrors: string[] = [];
  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => consoleErrors.push(err.message));

  await page.goto("/");
  await expect(page.locator("html")).toHaveAttribute("lang", "zh-CN");
  await expect(page.getByText("服务已就绪（Nookrel）")).toBeVisible();

  await page.addScriptTag({ content: axeSource });
  const zhResult = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run(document);
  });
  expect(zhResult.violations).toEqual([]);

  // Switch to English
  await page.getByRole("button", { name: "English" }).click();
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.getByText("Service ready (Nookrel)")).toBeVisible();

  const enResult = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run(document);
  });
  expect(enResult.violations).toEqual([]);
  expect(consoleErrors).toEqual([]);
});
