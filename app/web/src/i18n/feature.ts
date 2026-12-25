import { formatMessage, type Locale, type MessageCatalog, type MessageParams } from "./index";

export type FeatureModuleName = "docs" | "tables" | "workbooks" | "tasks";

const featureCache = new Map<string, MessageCatalog>();

export async function loadFeatureCatalog(
  feature: FeatureModuleName,
  locale: Locale,
): Promise<MessageCatalog> {
  const key = `${feature}:${locale}`;
  const cached = featureCache.get(key);
  if (cached) return cached;

  let mod: { default: MessageCatalog };
  if (feature === "docs") {
    mod =
      locale === "en"
        ? await import("./modules/docs-en.json")
        : await import("./modules/docs-zh-CN.json");
  } else if (feature === "workbooks") {
    mod =
      locale === "en"
        ? await import("./modules/workbooks-en.json")
        : await import("./modules/workbooks-zh-CN.json");
  } else if (feature === "tasks") {
    mod =
      locale === "en"
        ? await import("./modules/tasks-en.json")
        : await import("./modules/tasks-zh-CN.json");
  } else {
    mod =
      locale === "en"
        ? await import("./modules/tables-en.json")
        : await import("./modules/tables-zh-CN.json");
  }
  featureCache.set(key, mod.default);
  return mod.default;
}

export function formatFeatureMessage(
  locale: Locale,
  featureCatalog: MessageCatalog,
  fallbackT: (id: string, params?: MessageParams) => string,
  messageId: string,
  params?: MessageParams,
): string {
  if (messageId in featureCatalog) {
    return formatMessage(locale, featureCatalog, messageId, params);
  }
  return fallbackT(messageId, params);
}
