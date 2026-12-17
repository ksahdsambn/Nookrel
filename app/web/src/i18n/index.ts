export const SUPPORTED_LOCALES = ["zh-CN", "en"] as const;
export type Locale = (typeof SUPPORTED_LOCALES)[number];
export const DEFAULT_LOCALE: Locale = "zh-CN";
export const GUEST_LOCALE_STORAGE_KEY = "nookrel.guest.locale";

export type MessageCatalog = Record<string, string>;
export type MessageParams = Record<string, string | number | Date>;

export interface FallbackRecord {
  locale: Locale;
  messageId: string;
  at: string;
}

const fallbackLog: FallbackRecord[] = [];
const loadedCatalogs = new Map<Locale, MessageCatalog>();
const loadedAuthCatalogs = new Map<Locale, MessageCatalog>();

export function normalizeLocale(raw: string | null | undefined): Locale | null {
  if (!raw) return null;
  const trimmed = raw.trim().toLowerCase();
  if (trimmed === "zh-cn" || trimmed === "zh") return "zh-CN";
  if (trimmed === "en" || trimmed.startsWith("en-")) return "en";
  return null;
}

export function resolveGuestLocale(storage: Pick<Storage, "getItem"> | null | undefined): Locale {
  try {
    const saved = storage?.getItem(GUEST_LOCALE_STORAGE_KEY);
    return normalizeLocale(saved) ?? DEFAULT_LOCALE;
  } catch {
    return DEFAULT_LOCALE;
  }
}

export function saveGuestLocale(storage: Pick<Storage, "setItem"> | null | undefined, locale: Locale): void {
  try {
    storage?.setItem(GUEST_LOCALE_STORAGE_KEY, locale);
  } catch {
    // Ignore storage quota or privacy-mode errors.
  }
}

export async function loadAuthCatalog(locale: Locale): Promise<MessageCatalog> {
  const full = loadedCatalogs.get(locale);
  if (full) return full;
  const existing = loadedAuthCatalogs.get(locale);
  if (existing) return existing;

  let mod: { default: MessageCatalog };
  if (locale === "en") {
    mod = await import("./modules/auth-en.json");
  } else {
    mod = await import("./modules/auth-zh-CN.json");
  }
  loadedAuthCatalogs.set(locale, mod.default);
  return mod.default;
}

export async function loadCatalog(locale: Locale): Promise<MessageCatalog> {
  const existing = loadedCatalogs.get(locale);
  if (existing) return existing;

  let mod: { default: MessageCatalog };
  if (locale === "en") {
    mod = await import("./locales/en.json");
  } else {
    mod = await import("./locales/zh-CN.json");
  }
  loadedCatalogs.set(locale, mod.default);
  return mod.default;
}

function formatValue(locale: Locale, value: string | number | Date, fmt?: string): string {
  if (fmt === "integer" && typeof value === "number") {
    return new Intl.NumberFormat(locale, { maximumFractionDigits: 0 }).format(value);
  }
  if (fmt === "number" && typeof value === "number") {
    return new Intl.NumberFormat(locale).format(value);
  }
  if (fmt === "percent" && typeof value === "number") {
    return new Intl.NumberFormat(locale, { style: "percent" }).format(value);
  }
  if (fmt === "date" && value instanceof Date) {
    return new Intl.DateTimeFormat(locale, { dateStyle: "short" }).format(value);
  }
  return String(value);
}

function resolvePlural(template: string, locale: Locale, params: MessageParams): string {
  const pluralRe = /\{([a-z][A-Za-z0-9]*),\s*plural,\s*((?:[a-z]+\s*\{[^{}]*(?:\{[^{}]*\}[^{}]*)*\}\s*)+)\}/g;
  const rules = new Intl.PluralRules(locale);
  return template.replace(pluralRe, (_full, varName: string, body: string) => {
    const raw = params[varName];
    const count = typeof raw === "number" ? raw : Number(raw ?? 0);
    const category = rules.select(count);
    const forms = new Map<string, string>();
    const formRe = /([a-z]+)\s*\{((?:[^{}]|\{[^{}]*\})*)\}/g;
    let m: RegExpExecArray | null;
    while ((m = formRe.exec(body)) !== null) {
      const key = m[1];
      const val = m[2];
      if (key !== undefined && val !== undefined) forms.set(key, val);
    }
    return forms.get(category) ?? forms.get("other") ?? "";
  });
}

export function formatMessage(
  locale: Locale,
  catalog: MessageCatalog,
  messageId: string,
  params: MessageParams = {},
  fallbackCatalog?: MessageCatalog,
): string {
  let template = catalog[messageId];
  if (template === undefined) {
    fallbackLog.push({ locale, messageId, at: new Date().toISOString() });
    template = fallbackCatalog?.[messageId] ?? messageId;
  }
  const expanded = resolvePlural(template, locale, params);
  return expanded.replace(/\{([a-z][A-Za-z0-9]*)(?:,\s*([a-z]+)(?:,\s*[a-z]+)?)?\}/g, (_m, name: string, fmt?: string) => {
    const value = params[name];
    return value === undefined ? `{${name}}` : formatValue(locale, value, fmt);
  });
}

export function getFallbackLog(): readonly FallbackRecord[] {
  return fallbackLog;
}
