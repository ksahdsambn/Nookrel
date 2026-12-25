export const SUPPORTED_LOCALES = ["zh-CN", "en"] as const;
export type Locale = (typeof SUPPORTED_LOCALES)[number];
export const DEFAULT_LOCALE: Locale = "zh-CN";
export const GUEST_LOCALE_STORAGE_KEY = "nookrel.guest.locale";
export const MAX_FALLBACK_LOG_ENTRIES = 200;

export type MessageCatalog = Record<string, string>;
export type MessageParams = Record<string, string | number | Date>;

export interface FallbackRecord {
  locale: Locale;
  messageId: string;
  at: string;
}

// O(1) bounded 200-entry ring buffer for missing translation diagnostics.
const fallbackRing: Array<FallbackRecord | undefined> = new Array(MAX_FALLBACK_LOG_ENTRIES);
let fallbackWriteIndex = 0;
let fallbackCount = 0;

function recordFallback(locale: Locale, messageId: string): void {
  fallbackRing[fallbackWriteIndex] = {
    locale,
    messageId,
    at: new Date().toISOString(),
  };
  fallbackWriteIndex = (fallbackWriteIndex + 1) % MAX_FALLBACK_LOG_ENTRIES;
  if (fallbackCount < MAX_FALLBACK_LOG_ENTRIES) {
    fallbackCount += 1;
  }
}

export function clearFallbackLog(): void {
  fallbackRing.fill(undefined);
  fallbackWriteIndex = 0;
  fallbackCount = 0;
}

const loadedCatalogs = new Map<Locale, MessageCatalog>();
const loadedAuthCatalogs = new Map<Locale, MessageCatalog>();

// Lazy caches for Intl formatters & PluralRules (constructed once per locale/format).
const pluralRulesCache = new Map<Locale, Intl.PluralRules>();
const numberFormatCache = new Map<string, Intl.NumberFormat>();
const dateFormatCache = new Map<Locale, Intl.DateTimeFormat>();

function getPluralRules(locale: Locale): Intl.PluralRules {
  let rules = pluralRulesCache.get(locale);
  if (!rules) {
    rules = new Intl.PluralRules(locale);
    pluralRulesCache.set(locale, rules);
  }
  return rules;
}

function getNumberFormatter(
  locale: Locale,
  fmt: "integer" | "number" | "percent",
): Intl.NumberFormat {
  const key = `${locale}:${fmt}`;
  let formatter = numberFormatCache.get(key);
  if (!formatter) {
    if (fmt === "integer") {
      formatter = new Intl.NumberFormat(locale, { maximumFractionDigits: 0 });
    } else if (fmt === "percent") {
      formatter = new Intl.NumberFormat(locale, { style: "percent" });
    } else {
      formatter = new Intl.NumberFormat(locale);
    }
    numberFormatCache.set(key, formatter);
  }
  return formatter;
}

function getShortDateFormatter(locale: Locale): Intl.DateTimeFormat {
  let formatter = dateFormatCache.get(locale);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat(locale, { dateStyle: "short" });
    dateFormatCache.set(locale, formatter);
  }
  return formatter;
}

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

export function saveGuestLocale(
  storage: Pick<Storage, "setItem"> | null | undefined,
  locale: Locale,
): void {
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
    return getNumberFormatter(locale, "integer").format(value);
  }
  if (fmt === "number" && typeof value === "number") {
    return getNumberFormatter(locale, "number").format(value);
  }
  if (fmt === "percent" && typeof value === "number") {
    return getNumberFormatter(locale, "percent").format(value);
  }
  if (fmt === "date" && value instanceof Date) {
    return getShortDateFormatter(locale).format(value);
  }
  return String(value);
}

const PLURAL_TEMPLATE_HINT_RE = /\{[a-z][A-Za-z0-9]*,\s*plural,/;
const PLURAL_BLOCK_RE =
  /\{([a-z][A-Za-z0-9]*),\s*plural,\s*((?:[a-z]+\s*\{[^{}]*(?:\{[^{}]*\}[^{}]*)*\}\s*)+)\}/g;
const PARAM_TOKEN_RE = /\{([a-z][A-Za-z0-9]*)(?:,\s*([a-z]+)(?:,\s*[a-z]+)?)?\}/g;

function resolvePlural(template: string, locale: Locale, params: MessageParams): string {
  // Construct/consult Intl.PluralRules ONLY when the template actually contains `{..., plural,`.
  if (!template.includes("plural,") || !PLURAL_TEMPLATE_HINT_RE.test(template)) {
    return template;
  }
  const rules = getPluralRules(locale);
  return template.replace(PLURAL_BLOCK_RE, (_full, varName: string, body: string) => {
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
    recordFallback(locale, messageId);
    template = fallbackCatalog?.[messageId] ?? messageId;
  }
  if (!template.includes("{")) {
    return template;
  }
  const expanded = resolvePlural(template, locale, params);
  if (!expanded.includes("{")) {
    return expanded;
  }
  return expanded.replace(PARAM_TOKEN_RE, (_m, name: string, fmt?: string) => {
    const value = params[name];
    return value === undefined ? `{${name}}` : formatValue(locale, value, fmt);
  });
}

export function getFallbackLog(): readonly FallbackRecord[] {
  if (fallbackCount === 0) return [];
  const out: FallbackRecord[] = [];
  const start =
    fallbackCount < MAX_FALLBACK_LOG_ENTRIES
      ? 0
      : fallbackWriteIndex;
  for (let i = 0; i < fallbackCount; i += 1) {
    const entry = fallbackRing[(start + i) % MAX_FALLBACK_LOG_ENTRIES];
    if (entry) out.push(entry);
  }
  return out;
}
