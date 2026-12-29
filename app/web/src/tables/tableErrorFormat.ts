import type { ApiError } from "../api/client";
import type { Translator } from "./types";

export interface NamedFieldLike {
  field_uid: string;
  name: string;
}

const NAMED_FIELD_ERROR_KEYS: Record<string, string> = {
  "table.field.required": "tables.field.required_named",
  "table.form.field_required": "tables.field.required_named",
  "table.field.unique_violation": "tables.field.unique_named",
  "table.field.unique_violation_existing": "tables.field.unique_named",
  "table.field.option_not_found": "tables.field.option_not_found_named",
  "table.field.option_invalid": "tables.field.option_not_found_named",
  "table.field.system_readonly": "tables.field.readonly_named",
  "table.field.reference_unauthorized": "tables.field.ref_unauthorized_named",
  "table.field.edit_forbidden": "tables.field.edit_forbidden_named",
  "table.field.multi_select_invalid": "tables.field.invalid_value_named",
  "table.field.integer_invalid": "tables.field.invalid_value_named",
  "table.field.number_invalid": "tables.field.invalid_value_named",
  "table.field.number_overflow": "tables.field.invalid_value_named",
  "table.field.checkbox_invalid": "tables.field.invalid_value_named",
  "table.field.date_invalid": "tables.field.invalid_value_named",
  "table.field.datetime_invalid": "tables.field.invalid_value_named",
  "table.field.duration_invalid": "tables.field.invalid_value_named",
  "table.field.email_invalid": "tables.field.invalid_value_named",
  "table.field.phone_invalid": "tables.field.invalid_value_named",
  "table.field.url_invalid": "tables.field.invalid_value_named",
  "table.field.text_invalid": "tables.field.invalid_value_named",
  "table.field.reference_invalid": "tables.field.invalid_value_named",
  "table.currency.invalid": "tables.field.invalid_value_named",
  "table.currency.amount_required": "tables.field.invalid_value_named",
};

function extractRawDetail(apiErr: ApiError): string {
  const details = apiErr.details as Record<string, unknown> | undefined;
  if (details && typeof details.detail === "string" && details.detail.trim() !== "") {
    return details.detail.trim();
  }
  if (typeof apiErr.message === "string" && apiErr.message.trim() !== "") {
    return apiErr.message.trim();
  }
  if (details && typeof details.message === "string" && details.message.trim() !== "") {
    return details.message.trim();
  }
  return "";
}

function resolveFieldLabel(
  fieldUidOrToken: string,
  fields: ReadonlyArray<NamedFieldLike>,
): string {
  const trimmed = fieldUidOrToken.trim();
  if (!trimmed) return "";
  const match = fields.find((f) => f.field_uid === trimmed);
  return match?.name?.trim() || trimmed;
}

export function formatTableApiError(
  err: unknown,
  ft: Translator,
  fields: ReadonlyArray<NamedFieldLike> = [],
): string {
  if (!err || typeof err !== "object" || !("message_id" in err)) {
    return ft("system.error.internal");
  }
  const apiErr = err as ApiError;
  const rawDetail = extractRawDetail(apiErr);

  // 1. Check structured "<error_code>:<field_uid>" patterns first so field UIDs resolve to column names
  if (rawDetail) {
    const colonIdx = rawDetail.indexOf(":");
    if (colonIdx > 0) {
      const prefix = rawDetail.slice(0, colonIdx).trim();
      const suffix = rawDetail.slice(colonIdx + 1).trim();
      const firstToken = suffix.split(":")[0]?.trim() ?? "";
      const namedKey = NAMED_FIELD_ERROR_KEYS[prefix];
      if (namedKey && firstToken) {
        const fieldLabel = resolveFieldLabel(firstToken, fields);
        const formatted = ft(namedKey, { field: fieldLabel });
        if (formatted !== namedKey) {
          return formatted;
        }
      }
      const prefixTranslated = ft(prefix);
      if (prefixTranslated !== prefix) {
        return prefixTranslated;
      }
    } else {
      const exactDetailTranslated = ft(rawDetail);
      if (exactDetailTranslated !== rawDetail) {
        return exactDetailTranslated;
      }
    }
  }

  // 2. Fall back to message_id when it is a specific localized message
  const msgId = typeof apiErr.message_id === "string" ? apiErr.message_id : "";
  if (msgId && msgId !== "system.error.internal") {
    const translated = ft(msgId);
    if (translated !== msgId) {
      return translated;
    }
  }

  // 3. For validation/conflict errors with a non-key human detail, wrap via tables.validation.failed
  if (
    (apiErr.code === "VALIDATION_ERROR" || apiErr.code === "CONFLICT") &&
    rawDetail &&
    !rawDetail.startsWith("table.")
  ) {
    return ft("tables.validation.failed", { detail: rawDetail });
  }

  if (msgId) {
    const fallback = ft(msgId);
    if (fallback !== msgId) return fallback;
  }
  return ft("system.error.internal");
}
