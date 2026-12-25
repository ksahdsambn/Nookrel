import { describe, expect, it } from "vitest";
import {
  formatFeatureMessage,
  loadFeatureCatalog,
  type FeatureModuleName,
} from "./feature";

const FEATURE_MODULES: readonly FeatureModuleName[] = [
  "docs",
  "tables",
  "workbooks",
  "tasks",
];

function extractPlaceholders(template: string): string[] {
  const vars = new Set<string>();
  const re = /\{([a-z][a-zA-Z0-9_]*)(?:,\s*[a-zA-Z]+)?/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(template)) !== null) {
    if (match[1]) {
      vars.add(match[1]);
    }
  }
  return [...vars].sort();
}

describe("Feature module i18n catalogs parity (docs, tables, workbooks, tasks)", () => {
  for (const modName of FEATURE_MODULES) {
    it(`maintains 100% key and placeholder parity for "${modName}" between zh-CN and en`, async () => {
      const [zhCatalog, enCatalog] = await Promise.all([
        loadFeatureCatalog(modName, "zh-CN"),
        loadFeatureCatalog(modName, "en"),
      ]);

      const zhKeys = Object.keys(zhCatalog).sort();
      const enKeys = Object.keys(enCatalog).sort();

      expect(zhKeys.length).toBeGreaterThan(0);
      const missingInEn = zhKeys.filter((k) => !(k in enCatalog));
      const missingInZh = enKeys.filter((k) => !(k in zhCatalog));
      expect(missingInEn, `${modName}: keys missing in en`).toEqual([]);
      expect(missingInZh, `${modName}: keys missing in zh-CN`).toEqual([]);

      for (const key of zhKeys) {
        const zhVal = zhCatalog[key] ?? "";
        const enVal = enCatalog[key] ?? "";
        expect(zhVal.trim().length, `${modName} zh-CN empty value for ${key}`).toBeGreaterThan(0);
        expect(enVal.trim().length, `${modName} en empty value for ${key}`).toBeGreaterThan(0);
        expect(
          extractPlaceholders(enVal),
          `${modName} placeholder mismatch for key "${key}"`,
        ).toEqual(extractPlaceholders(zhVal));
      }
    });
  }

  it("formats registered tasks/docs/workbooks/tables messages and delegates unknown keys to fallback", async () => {
    const tasksEn = await loadFeatureCatalog("tasks", "en");
    const tasksZh = await loadFeatureCatalog("tasks", "zh-CN");
    const fallback = (id: string) => `fallback:${id}`;

    expect(
      formatFeatureMessage("en", tasksEn, fallback, "tasks.ui.add_task_to_group", {
        name: "Sprint 1",
      }),
    ).toBe("Add task to Sprint 1");
    expect(
      formatFeatureMessage("zh-CN", tasksZh, fallback, "tasks.ui.add_task_to_group", {
        name: "迭代一",
      }),
    ).toBe("在 迭代一 中添加任务");
    expect(formatFeatureMessage("en", tasksEn, fallback, "core.only.key")).toBe(
      "fallback:core.only.key",
    );
  });
});
