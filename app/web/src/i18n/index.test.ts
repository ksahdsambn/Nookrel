import { afterEach, describe, expect, it, vi } from "vitest";
import {
  clearFallbackLog,
  DEFAULT_LOCALE,
  formatMessage,
  getFallbackLog,
  GUEST_LOCALE_STORAGE_KEY,
  loadAuthCatalog,
  MAX_FALLBACK_LOG_ENTRIES,
  normalizeLocale,
  resolveGuestLocale,
  saveGuestLocale,
} from "./index";
import zhCn from "./locales/zh-CN.json";
import en from "./locales/en.json";
import authZhCn from "./modules/auth-zh-CN.json";
import authEn from "./modules/auth-en.json";

function extractPlaceholders(template: string): string[] {
  const vars = new Set<string>();
  const pluralHeaderRe = /\{([a-z][A-Za-z0-9]*),\s*plural,/g;
  let m: RegExpExecArray | null;
  while ((m = pluralHeaderRe.exec(template)) !== null) {
    if (m[1]) vars.add(m[1]);
  }
  const stripped = template.replace(/\{([a-z][A-Za-z0-9]*),\s*plural,\s*/g, "");
  const tokenRe = /\{([a-z][A-Za-z0-9]*)(?:,\s*[a-z]+(?:,\s*[a-z]+)?)?\}/g;
  while ((m = tokenRe.exec(stripped)) !== null) {
    if (m[1]) vars.add(m[1]);
  }
  return [...vars].sort();
}

describe("i18n locale resolution, caching, ring-buffer bound & 100% catalog parity", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    clearFallbackLog();
  });

  it("defaults to zh-CN when guest storage is empty or unsupported", () => {
    const store = new Map<string, string>();
    const storage = {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => {
        store.set(k, v);
      },
    };
    expect(resolveGuestLocale(storage)).toBe(DEFAULT_LOCALE);
    expect(normalizeLocale("fr-FR")).toBeNull();
    saveGuestLocale(storage, "en");
    expect(store.get(GUEST_LOCALE_STORAGE_KEY)).toBe("en");
    expect(resolveGuestLocale(storage)).toBe("en");
  });

  it("formats parameters, numbers, dates and CLDR plurals while lazy-constructing Intl.PluralRules", () => {
    const pluralSpy = vi.spyOn(Intl, "PluralRules");
    clearFallbackLog();

    // Non-plural messages MUST NOT construct Intl.PluralRules
    expect(formatMessage("zh-CN", zhCn, "system.status.ready", { serviceName: "Nookrel" })).toBe(
      "服务已就绪（Nookrel）",
    );
    expect(formatMessage("en", en, "system.status.ready", { serviceName: "Nookrel" })).toBe(
      "Service ready (Nookrel)",
    );
    expect(pluralSpy).toHaveBeenCalledTimes(0);

    // Plural messages construct at most once per locale and reuse cached instance
    expect(formatMessage("zh-CN", zhCn, "common.items.count", { count: 1 })).toBe("共 1 项");
    expect(formatMessage("en", en, "common.items.count", { count: 1 })).toBe("1 item");
    expect(formatMessage("en", en, "common.items.count", { count: 4 })).toBe("4 items");
    expect(pluralSpy.mock.calls.length).toBeLessThanOrEqual(2);
    expect(getFallbackLog().length).toBe(0);

    // Formatted number/percent/date reuse cached formatters accurately
    const custom = {
      num: "{n, integer} / {p, percent} / {d, date}",
    };
    const out = formatMessage("en", custom, "num", {
      n: 12345.6,
      p: 0.25,
      d: new Date("2026-05-01T00:00:00Z"),
    });
    expect(out).toContain("12,346");
    expect(out).toContain("25%");
  });

  it("falls back to zh-CN and caps fallbackLog as a bounded 200-entry ring buffer", () => {
    clearFallbackLog();
    const brokenEn = { ...en } as Record<string, string>;
    delete brokenEn["auth.login.submit"];
    const rendered = formatMessage("en", brokenEn, "auth.login.submit", {}, zhCn);
    expect(rendered).toBe("登录");
    expect(getFallbackLog().length).toBe(1);

    // Push 260 missing keys -> ring buffer caps at MAX_FALLBACK_LOG_ENTRIES (200) and retains latest
    clearFallbackLog();
    for (let i = 0; i < 260; i += 1) {
      formatMessage("en", {}, `missing.key.${i}`);
    }
    const log = getFallbackLog();
    expect(log.length).toBe(MAX_FALLBACK_LOG_ENTRIES);
    expect(log[0]?.messageId).toBe("missing.key.60");
    expect(log[MAX_FALLBACK_LOG_ENTRIES - 1]?.messageId).toBe("missing.key.259");
  });

  it("enforces 100% key parity, placeholder {param} parity, and zero test-only keys across en.json and zh-CN.json", () => {
    const fullZh = zhCn as Record<string, string>;
    const fullEn = en as Record<string, string>;
    const zhKeys = Object.keys(fullZh).sort();
    const enKeys = Object.keys(fullEn).sort();

    const missingInEn = zhKeys.filter((k) => !(k in fullEn));
    const missingInZh = enKeys.filter((k) => !(k in fullZh));
    expect(missingInEn, `Keys in zh-CN.json missing from en.json: ${missingInEn.join(", ")}`).toEqual([]);
    expect(missingInZh, `Keys in en.json missing from zh-CN.json: ${missingInZh.join(", ")}`).toEqual([]);
    expect(enKeys).toEqual(zhKeys);

    // Verify required new keys exist and draft.test.* test keys are absent from production catalogs
    expect(fullEn["comment.title"]).toBeTruthy();
    expect(fullZh["comment.title"]).toBeTruthy();
    expect(fullEn["settings.smtp.title"]).toBeTruthy();
    expect(fullZh["settings.smtp.title"]).toBeTruthy();
    expect(fullEn["settings.nav.migration"]).toBe("Export, Import & Recycle Bin");
    expect(fullZh["settings.nav.migration"]).toBe("导入导出与回收站");
    expect(enKeys.filter((k) => k.startsWith("draft.test."))).toEqual([]);

    const placeholderMismatches: string[] = [];
    for (const key of enKeys) {
      const enVal = fullEn[key] ?? "";
      const zhVal = fullZh[key] ?? "";
      expect(enVal.trim().length, `Empty en translation for ${key}`).toBeGreaterThan(0);
      expect(zhVal.trim().length, `Empty zh-CN translation for ${key}`).toBeGreaterThan(0);

      const enParams = extractPlaceholders(enVal);
      const zhParams = extractPlaceholders(zhVal);
      if (enParams.join(",") !== zhParams.join(",")) {
        placeholderMismatches.push(
          `${key}: en=[${enParams.join(",")}] vs zh-CN=[${zhParams.join(",")}]`,
        );
      }
    }
    expect(placeholderMismatches).toEqual([]);
  });

  it("keeps split auth locale modules 1:1 identical with canonical zh-CN and en catalogs", async () => {
    const authZhKeys = Object.keys(authZhCn).sort();
    const authEnKeys = Object.keys(authEn).sort();
    expect(authZhKeys).toEqual(authEnKeys);
    expect(authZhKeys.length).toBeGreaterThanOrEqual(70);

    const fullZh = zhCn as Record<string, string>;
    const fullEn = en as Record<string, string>;
    const subZh = authZhCn as Record<string, string>;
    const subEn = authEn as Record<string, string>;

    for (const k of authZhKeys) {
      expect(subZh[k], `auth-zh-CN mismatch for ${k}`).toBe(fullZh[k]);
      expect(subEn[k], `auth-en mismatch for ${k}`).toBe(fullEn[k]);
    }

    clearFallbackLog();
    const loadedZh = await loadAuthCatalog("zh-CN");
    const loadedEn = await loadAuthCatalog("en");
    expect(formatMessage("zh-CN", loadedZh, "auth.login.title")).toBe(fullZh["auth.login.title"]);
    expect(formatMessage("en", loadedEn, "auth.login.title")).toBe(fullEn["auth.login.title"]);
    expect(getFallbackLog().length).toBe(0);
  });
});
