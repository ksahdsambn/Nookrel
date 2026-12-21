/**
 * Pure formatting and sentinel detection helpers for T076/T078 Lookup, Rollup & Formula
 * derived cell values across VirtualTableGrid, RecordDetailDrawer, FormulaEditorModal,
 * and TablesWorkspace.
 */

import type { ComputedCellMeta, DerivedErrorValue, Translator } from "./types";

export function isRedactedCell(val: unknown): boolean {
  if (!val || typeof val !== "object" || Array.isArray(val)) return false;
  return (val as Record<string, unknown>)["__redacted"] === true;
}

export function getDerivedError(val: unknown): DerivedErrorValue | null {
  if (!val || typeof val !== "object" || Array.isArray(val)) return null;
  const obj = val as Record<string, unknown>;
  if (obj["__error"] !== true) return null;
  const rawCode = obj["code"];
  const code =
    typeof rawCode === "string" && rawCode.trim() !== "" ? rawCode.trim() : "unknown";
  const rawMessage = obj["message"] ?? obj["detail"];
  const message =
    typeof rawMessage === "string" && rawMessage.trim() !== ""
      ? rawMessage.trim()
      : undefined;
  return message !== undefined
    ? { __error: true, code, message }
    : { __error: true, code };
}

export function formatDerivedErrorLabel(ft: Translator, err: DerivedErrorValue): string {
  const scopedKey = `tables.derived.error.${err.code}`;
  const scoped = ft(scopedKey);
  if (scoped !== scopedKey) return scoped;
  const lowerCode = err.code.toLowerCase();
  if (lowerCode !== err.code) {
    const lowerKey = `tables.derived.error.${lowerCode}`;
    const lowerScoped = ft(lowerKey);
    if (lowerScoped !== lowerKey) return lowerScoped;
  }
  const direct = ft(err.code);
  if (direct !== err.code) return direct;
  return ft("tables.derived.error.generic", { code: err.code });
}

export function formatDerivedItem(item: unknown, ft: Translator): string {
  if (item === null || item === undefined) return "";
  if (isRedactedCell(item)) return ft("tables.sensitive.redacted");
  const err = getDerivedError(item);
  if (err) return formatDerivedErrorLabel(ft, err);
  if (typeof item === "boolean") {
    return item ? ft("tables.bool.yes") : ft("tables.bool.no");
  }
  if (typeof item === "number") {
    return Number.isFinite(item) ? String(item) : "";
  }
  if (typeof item === "string") return item;
  if (Array.isArray(item)) {
    return item
      .map((sub) => formatDerivedItem(sub, ft))
      .filter((s) => s.length > 0)
      .join(", ");
  }
  if (typeof item === "object") {
    const obj = item as Record<string, unknown>;
    const amt = obj["amount"];
    const cur = obj["currency"];
    if (
      ((typeof amt === "string" && amt.trim() !== "") ||
        (typeof amt === "number" && Number.isFinite(amt))) &&
      typeof cur === "string" &&
      cur.trim() !== ""
    ) {
      return `${cur.trim()} ${typeof amt === "string" ? amt.trim() : String(amt)}`;
    }
    if (obj["stale"] === true) {
      return ft("tables.relation.stale_badge");
    }
    for (const key of [
      "display_label",
      "label",
      "name",
      "target_record_uid",
      "ref_uid",
      "uid",
    ]) {
      const candidate = obj[key];
      if (typeof candidate === "string" && candidate.trim() !== "") {
        return candidate.trim();
      }
    }
    return JSON.stringify(item);
  }
  return String(item);
}

export function formatDerivedValue(val: unknown, ft: Translator): string {
  if (val === null || val === undefined) return "";
  if (isRedactedCell(val)) return ft("tables.sensitive.redacted");
  const err = getDerivedError(val);
  if (err) return formatDerivedErrorLabel(ft, err);
  if (Array.isArray(val)) {
    return val
      .map((item) => formatDerivedItem(item, ft))
      .filter((s) => s.length > 0)
      .join(", ");
  }
  return formatDerivedItem(val, ft);
}

export function formatDerivedCellValue(val: unknown, ft: Translator): string {
  return formatDerivedValue(val, ft);
}

export function getComputedStatus(
  val: unknown,
  meta?: ComputedCellMeta | null,
): ComputedCellMeta["status"] | undefined {
  if (meta?.status === "redacted" || isRedactedCell(val)) {
    return "redacted";
  }
  if (meta?.status) {
    return meta.status;
  }
  if (getDerivedError(val) !== null) {
    return "error";
  }
  return undefined;
}

export function getComputedError(
  val: unknown,
  meta?: ComputedCellMeta | null,
): DerivedErrorValue | null {
  if (meta?.status === "redacted" || isRedactedCell(val)) {
    return null;
  }
  const direct = getDerivedError(val);
  if (direct) return direct;
  if (meta?.status === "error") {
    const code =
      typeof meta.error_code === "string" && meta.error_code.trim() !== ""
        ? meta.error_code.trim()
        : "formula.runtime_error";
    const message =
      typeof meta.error_message === "string" && meta.error_message.trim() !== ""
        ? meta.error_message.trim()
        : undefined;
    return message !== undefined
      ? { __error: true, code, message }
      : { __error: true, code };
  }
  return null;
}

export function hasLastValidValue(meta?: ComputedCellMeta | null): boolean {
  if (!meta) return false;
  if (meta.status === "redacted") return false;
  if (meta.last_valid_value === undefined || meta.last_valid_value === null) return false;
  if (isRedactedCell(meta.last_valid_value)) return false;
  return true;
}

export function formatComputedTimestamp(
  ms: number | null | undefined,
  locale = "zh-CN",
): string {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms <= 0) return "";
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "";
  try {
    return new Intl.DateTimeFormat(locale, {
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: false,
    }).format(date);
  } catch {
    return date.toISOString();
  }
}
