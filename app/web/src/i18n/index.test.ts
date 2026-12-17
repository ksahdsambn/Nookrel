import { describe, expect, it } from "vitest";
import {
  DEFAULT_LOCALE,
  formatMessage,
  getFallbackLog,
  GUEST_LOCALE_STORAGE_KEY,
  loadAuthCatalog,
  normalizeLocale,
  resolveGuestLocale,
  saveGuestLocale,
} from "./index";
import zhCn from "./locales/zh-CN.json";
import en from "./locales/en.json";
import authZhCn from "./modules/auth-zh-CN.json";
import authEn from "./modules/auth-en.json";

describe("i18n locale resolution & formatting (PRD 2.3)", () => {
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

  it("formats parameters and CLDR plurals accurately for zh-CN and en with zero fallback", () => {
    const before = getFallbackLog().length;
    expect(formatMessage("zh-CN", zhCn, "system.status.ready", { serviceName: "Nookrel" })).toBe(
      "服务已就绪（Nookrel）",
    );
    expect(formatMessage("en", en, "system.status.ready", { serviceName: "Nookrel" })).toBe(
      "Service ready (Nookrel)",
    );
    expect(formatMessage("zh-CN", zhCn, "common.items.count", { count: 1 })).toBe("共 1 项");
    expect(formatMessage("en", en, "common.items.count", { count: 1 })).toBe("1 item");
    expect(formatMessage("en", en, "common.items.count", { count: 4 })).toBe("4 items");
    expect(getFallbackLog().length).toBe(before);
  });

  it("falls back to zh-CN and logs when a key is missing at runtime, then recovers cleanly", () => {
    const before = getFallbackLog().length;
    const brokenEn = { ...en } as Record<string, string>;
    delete brokenEn["auth.login.submit"];
    const rendered = formatMessage("en", brokenEn, "auth.login.submit", {}, zhCn);
    expect(rendered).toBe("登录");
    expect(getFallbackLog().length).toBe(before + 1);

    // Fixed catalog produces zero additional fallback records
    const afterMissing = getFallbackLog().length;
    expect(formatMessage("en", en, "auth.login.submit", {}, zhCn)).toBe("Sign in");
    expect(getFallbackLog().length).toBe(afterMissing);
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

    const before = getFallbackLog().length;
    const loadedZh = await loadAuthCatalog("zh-CN");
    const loadedEn = await loadAuthCatalog("en");
    expect(formatMessage("zh-CN", loadedZh, "auth.login.title")).toBe(fullZh["auth.login.title"]);
    expect(formatMessage("en", loadedEn, "auth.login.title")).toBe(fullEn["auth.login.title"]);
    expect(getFallbackLog().length).toBe(before);
  });
});
