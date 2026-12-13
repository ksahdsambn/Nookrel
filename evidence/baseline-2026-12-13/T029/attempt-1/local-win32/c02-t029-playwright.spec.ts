import { test, expect } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");

test("T029: offline draft blocks auto-submit, isolates accounts, recovers on reconnect, and respects sensitive policy", async ({
  page,
  context,
}) => {
  await page.goto("/__test/drafts");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();

  // Zero axe-core violations on isolated test page
  await page.addScriptTag({ content: axeSource });
  const a11y = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run(document);
  });
  expect(a11y.violations).toEqual([]);

  // 1. Go offline, type draft as usr-alice, attempt submit -> auto-submit MUST be blocked!
  await context.setOffline(true);
  await page.getByTestId("draft-textarea").fill("Alice offline draft body");
  await expect(page.getByTestId("network-banner")).toContainText("断网");

  await page.getByTestId("submit-btn").click();
  await expect(page.getByTestId("submit-count")).toContainText("0");

  // 2. Reconnect, switch to usr-bob -> Bob CANNOT read Alice's draft!
  await context.setOffline(false);
  await page.getByTestId("account-select").selectOption("usr-bob");
  await expect(page.getByTestId("draft-textarea")).toHaveValue("");

  // 3. Switch back to usr-alice -> Alice recovers exact draft!
  await page.getByTestId("account-select").selectOption("usr-alice");
  await expect(page.getByTestId("draft-textarea")).toHaveValue("Alice offline draft body");

  // 4. Enable sensitive policy -> purges localStorage and prevents saving new text locally!
  await page.getByTestId("sensitive-toggle").check();
  await page.getByTestId("draft-textarea").fill("Sensitive secret draft");
  const draftKeys = await page.evaluate(() =>
    Object.keys(window.localStorage).filter((k) => k.startsWith("nookrel:draft:")),
  );
  expect(draftKeys).toEqual([]);
});
