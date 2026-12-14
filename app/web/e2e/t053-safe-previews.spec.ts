import { test, expect } from "@playwright/test";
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

function makeRotatedJpeg(): Buffer {
  const tiff = Buffer.alloc(26);
  tiff.write("II", 0, "ascii");
  tiff.writeUInt16LE(42, 2);
  tiff.writeUInt32LE(8, 4);
  tiff.writeUInt16LE(1, 8);
  tiff.writeUInt16LE(0x0112, 10);
  tiff.writeUInt16LE(3, 12);
  tiff.writeUInt32LE(1, 14);
  tiff.writeUInt16LE(6, 18); // 90 deg
  const exif = Buffer.concat([Buffer.from("Exif\0\0", "binary"), tiff]);
  const segLen = Buffer.alloc(2);
  segLen.writeUInt16BE(exif.length + 2, 0);
  return Buffer.concat([
    Buffer.from([0xff, 0xd8, 0xff, 0xe1]),
    segLen,
    exif,
    Buffer.from([0xff, 0xd9]),
  ]);
}

test.describe("T053 Safe file previews, EXIF rotation, PDF scanned pages & source anchors", () => {
  test("previews Chinese Markdown, rotated JPEG, multi-page PDF with scanned page (no fabricated text), 0 axe violations", async ({
    browser,
  }) => {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();
    const origin = new URL(BASE).origin;

    const st0 = await (await page.request.get(`${BASE}/api/v1/auth/status`)).json();
    if (!st0.initialized) {
      await page.request.post(`${BASE}/api/v1/auth/setup`, {
        data: {
          init_token: INIT_TOKEN,
          team_name: "T053 Team",
          admin_username: "admin53",
          admin_password: "AdminPassword123!",
        },
        headers: { origin },
      });
    }
    const lr = await page.request.post(`${BASE}/api/v1/auth/login`, {
      data: { identifier: "admin53", password: "AdminPassword123!" },
      headers: { origin },
    });
    const csrf = (await lr.json()).csrf_token as string;

    const suf = Date.now().toString().slice(-5);
    const puid = (
      await (
        await page.request.post(`${BASE}/api/v1/projects`, {
          data: { name: `PreviewProj-${suf}` },
          headers: { "x-csrf-token": csrf, origin },
        })
      ).json()
    ).project.project_uid as string;

    await page.goto(`${BASE}/projects/${puid}/files`);
    await expect(page.getByTestId("file-center-view")).toBeVisible();

    // 1. Upload Chinese Markdown, rotated JPEG, and 2-page PDF (page 2 scanned no-text)
    const pdfBuf = Buffer.from(
      "%PDF-1.4\n1 0 obj << /Type /Page >> stream\nBT (中文首页正文) Tj ET\nendstream endobj\n2 0 obj << /Type /Page >> stream\n/Im1 Do\nendstream endobj\n%%EOF",
      "utf8",
    );
    await page.getByTestId("file-upload-input").setInputFiles([
      {
        name: "zh.md",
        mimeType: "text/markdown",
        buffer: Buffer.from("# 中文文档预览\n第二行正文", "utf8"),
      },
      {
        name: "rot.jpg",
        mimeType: "image/jpeg",
        buffer: makeRotatedJpeg(),
      },
      {
        name: "scan.pdf",
        mimeType: "application/pdf",
        buffer: pdfBuf,
      },
    ]);
    await expect(page.getByTestId("files-list")).toContainText("scan.pdf");

    const filesResp = await (await page.request.get(`${BASE}/api/v1/projects/${puid}/files`)).json();
    const byName = (n: string) =>
      (filesResp.files as Array<{ name: string; file_uid: string }>).find((f) => f.name === n)!
        .file_uid;

    // Preview Chinese Markdown
    await page.getByTestId(`select-file-${byName("zh.md")}`).click();
    await expect(page.getByTestId("preview-text")).toContainText("中文文档预览");
    await expect(page.getByTestId("preview-source-anchor")).toHaveText("line:1");

    // Preview EXIF-rotated JPEG
    await page.getByTestId(`select-file-${byName("rot.jpg")}`).click();
    await expect(page.getByTestId("preview-rotation")).toHaveText("90°");

    // Preview 2-page PDF -> page 1 has text, page 2 is scanned no-text (zero fabricated text!)
    await page.getByTestId(`select-file-${byName("scan.pdf")}`).click();
    await expect(page.getByTestId("preview-page-indicator")).toHaveText("1 / 2");
    await expect(page.getByTestId("preview-text")).toContainText("中文首页正文");
    await expect(page.getByTestId("preview-source-anchor")).toHaveText("page:1");

    await page.getByTestId("preview-next-page").click();
    await expect(page.getByTestId("preview-page-indicator")).toHaveText("2 / 2");
    await expect(page.getByTestId("preview-scanned-notice")).toBeVisible();
    await expect(page.getByTestId("preview-source-anchor")).toHaveText("page:2");

    // Axe-core zh-CN & en checks
    await runAxe(page);
    await page.getByTestId("tool-avatar").click();
    await page.getByRole("button", { name: "English" }).click();
    await expect(page.getByTestId("file-preview-panel")).toContainText("Preview");
    await runAxe(page);

    await ctx.close();
  });
});
