import { expect, test } from "./support/v030";
import fs from "node:fs";
import path from "node:path";

const axeSource = fs.readFileSync(path.resolve("node_modules/axe-core/axe.min.js"), "utf8");
const BASE = process.env.NOOKREL_E2E_BASE_URL ?? "http://127.0.0.1:18080";
const INIT_TOKEN = process.env.NOOKREL_E2E_INIT_TOKEN || "e2e-owner-init-token-2026";

async function runAxe(page: import("@playwright/test").Page) {
  await page.addScriptTag({ content: axeSource });
  const results = await page.evaluate(async () => {
    // @ts-expect-error axe injected globally
    return await window.axe.run();
  });
  expect(results.violations, JSON.stringify(results.violations)).toEqual([]);
}

async function addField(
  page: import("@playwright/test").Page,
  name: string,
  fieldType: string,
  opts?: { scale?: string; rounding?: string; defaultCurrency?: string },
): Promise<string> {
  const list = page.getByTestId("field-list").locator("li");
  const prevCount = await list.count();
  await page.getByTestId("new-field-name-input").fill(name);
  await page.getByTestId("new-field-type-select").selectOption(fieldType);
  if (opts?.scale !== undefined) {
    await page.getByTestId("field-cfg-scale").fill(opts.scale);
  }
  if (opts?.rounding !== undefined) {
    await page.getByTestId("field-cfg-rounding").selectOption(opts.rounding);
  }
  if (opts?.defaultCurrency !== undefined) {
    await page.getByTestId("field-cfg-currency").selectOption(opts.defaultCurrency);
  }
  await page.getByTestId("add-field-btn").click();
  await expect(list).toHaveCount(prevCount + 1);
  const tid = await list.nth(prevCount).getAttribute("data-testid");
  return tid!.replace("field-row-", "");
}

test.describe("T061 Structured data table basic text & numeric/currency fields", () => {
  test("validates email, preserves leading zeros, computes exact decimal/currency sums without float drift, warns on mixed currencies, 0 axe violations", async ({
    browser,
  }) => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const page = await ctx.newPage();
    const origin = new URL(BASE).origin;

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "Nookrel T061 Team",
          admin_username: "admin61",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }

    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin61", password: "AdminPassword123!" },
      headers: { origin },
    });
    expect(lr.status()).toBe(200);
    const csrf = (await lr.json()).csrf_token as string;

    const projResp = await page.request.post(`${BASE}/api/v1/projects`, {
      headers: { "x-csrf-token": csrf, origin },
      data: { name: "T061 财务与基础字段项目", description: "T061 E2E" },
    });
    expect(projResp.status()).toBe(201);
    const puid = (await projResp.json()).project.project_uid as string;

    await page.goto(`${BASE}/projects/${puid}/tables`);
    await expect(page.getByTestId("tables-workspace")).toBeVisible();

    // Create structured table (starts with 1 primary text field)
    await page.getByTestId("new-table-name-input").fill("财务台账");
    await page.getByTestId("create-table-btn").click();
    await expect(page.getByTestId("active-table-name")).toHaveText("财务台账");

    const firstRowTid = await page
      .getByTestId("field-list")
      .locator("li")
      .nth(0)
      .getAttribute("data-testid");
    const fText = firstRowTid!.replace("field-row-", "");

    // Add T061 field types: email, phone, integer, decimal, currency, percent
    const fEmail = await addField(page, "联系邮箱", "email");
    const fPhone = await addField(page, "联系电话", "phone");
    const fInt = await addField(page, "调整值", "integer");
    const fDec = await addField(page, "单价", "decimal", {
      scale: "2",
      rounding: "half_up",
    });
    const fCurrency = await addField(page, "金额", "currency", {
      scale: "2",
      rounding: "half_up",
      defaultCurrency: "CNY",
    });
    const fPercent = await addField(page, "税率", "percent", {
      scale: "2",
      rounding: "half_up",
    });

    // Switch to classic view to exercise full multi-field record editor form & basic-records-table
    await page.getByTestId("records-view-classic-btn").click();

    // Reject invalid email with visible tables-error alert
    await page.getByTestId("new-record-btn").click();
    await expect(page.getByTestId("record-editor-form")).toBeVisible();
    await page.getByTestId(`record-input-${fText}`).fill("00123456789012345678");
    await page.getByTestId(`record-input-${fEmail}`).fill("not-an-email");
    await page.getByTestId("save-record-btn").click();
    await expect(page.getByTestId("tables-error")).toBeVisible();

    // Fix email and save Record 1 (CNY 0.10, leading-zero long ID, phone, -42, 1.235 -> 1.24, 12.5%)
    await page.getByTestId(`record-input-${fEmail}`).fill("finance@Example.COM");
    await page.getByTestId(`record-input-${fPhone}`).fill("010-0088-6600");
    await page.getByTestId(`record-input-${fInt}`).fill("-42");
    await page.getByTestId(`record-input-${fDec}`).fill("1.235");
    await page.getByTestId(`record-input-${fCurrency}-amount`).fill("0.10");
    await page.getByTestId(`record-input-${fCurrency}-currency`).selectOption("CNY");
    await page.getByTestId(`record-input-${fPercent}`).fill("12.5");
    await page.getByTestId("save-record-btn").click();

    await expect(page.getByTestId("tables-error")).toHaveCount(0);
    await expect(page.getByTestId("basic-records-table")).toContainText("00123456789012345678");
    await expect(page.getByTestId("basic-records-table")).toContainText("010-0088-6600");
    await expect(page.getByTestId("basic-records-table")).toContainText("finance@example.com");
    await expect(page.getByTestId("basic-records-table")).toContainText("-42");
    await expect(page.getByTestId("basic-records-table")).toContainText("1.24");
    await expect(page.getByTestId("basic-records-table")).toContainText("CNY 0.10");
    await expect(page.getByTestId("basic-records-table")).toContainText("12.50%");

    // Save Record 2 (CNY 0.20) -> exact CNY sum 0.30 (zero float drift)
    await page.getByTestId("new-record-btn").click();
    await page.getByTestId(`record-input-${fText}`).fill("000999");
    await page.getByTestId(`record-input-${fCurrency}-amount`).fill("0.20");
    await page.getByTestId(`record-input-${fCurrency}-currency`).selectOption("CNY");
    await page.getByTestId("save-record-btn").click();

    await expect(page.getByTestId(`currency-summary-${fCurrency}`)).toContainText("CNY: 0.30");
    await expect(page.getByTestId(`currency-mixed-warning-${fCurrency}`)).toHaveCount(0);

    // Save Record 3 (USD 30.00) -> mixed currencies warning visible, grouped totals accurate
    await page.getByTestId("new-record-btn").click();
    await page.getByTestId(`record-input-${fText}`).fill("000888");
    await page.getByTestId(`record-input-${fCurrency}-amount`).fill("30.00");
    await page.getByTestId(`record-input-${fCurrency}-currency`).selectOption("USD");
    await page.getByTestId("save-record-btn").click();

    await expect(page.getByTestId("currency-summary-bar")).toBeVisible();
    await expect(page.getByTestId(`currency-summary-${fCurrency}`)).toContainText("CNY: 0.30");
    await expect(page.getByTestId(`currency-summary-${fCurrency}`)).toContainText("USD: 30.00");
    await expect(page.getByTestId(`currency-mixed-warning-${fCurrency}`)).toBeVisible();

    // Reload page and confirm persistence of leading zeros and exact currency summary
    await page.reload();
    await expect(page.getByTestId("basic-records-table")).toContainText("00123456789012345678");
    await expect(page.getByTestId("basic-records-table")).toContainText("010-0088-6600");
    await expect(page.getByTestId(`currency-summary-${fCurrency}`)).toContainText("CNY: 0.30");
    await expect(page.getByTestId(`currency-summary-${fCurrency}`)).toContainText("USD: 30.00");
    await expect(page.getByTestId(`currency-mixed-warning-${fCurrency}`)).toBeVisible();

    // Accessibility check (axe-core 0 violations)
    await runAxe(page);

    await ctx.close();
  });
});
