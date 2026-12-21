import { describe, expect, it } from "vitest";
import { formatMessage } from "../i18n/index";
import en from "../i18n/locales/en.json";
import zhCn from "../i18n/locales/zh-CN.json";
import {
  DOC_SELECTION_OPS,
  docSelectionOpLabel,
  formatDocAiError,
  normalizeDataCheckResponse,
  normalizeFreshnessResponse,
} from "./docAiHelpers";

const tZh = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("zh-CN", zhCn, id, params);
const tEn = (id: string, params?: Record<string, string | number | Date>) =>
  formatMessage("en", en, id, params);

describe("docAiHelpers (T123)", () => {
  it("localizes all 4 selection edit ops and errors bilingually in zh-CN and en", () => {
    expect(DOC_SELECTION_OPS).toEqual(["rewrite", "polish", "proofread", "summarize"]);
    for (const op of DOC_SELECTION_OPS) {
      const zh = docSelectionOpLabel(tZh, op);
      const enText = docSelectionOpLabel(tEn, op);
      expect(zh).not.toBe(op);
      expect(enText).not.toBe(op);
      expect(zh).not.toEqual(enText);
    }

    for (const code of ["EMPTY_SELECTION", "VERSION_CONFLICT", "NO_REPORT_BINDING"]) {
      expect(formatDocAiError(tZh, { code, message: "raw" })).not.toBe("raw");
      expect(formatDocAiError(tEn, { code, message: "raw" })).not.toBe("raw");
    }
  });

  it("normalizes wrapped and unwrapped source-freshness payloads cleanly", () => {
    const wrapped = normalizeFreshnessResponse({
      freshness: {
        has_binding: true,
        source_updated: true,
        criteria_text: "月费合计口径",
        stale_sources: [
          {
            resource_kind: "table_record",
            resource_uid: "rec-1",
            bound_version: 1,
            current_version: 2,
          },
        ],
        unconfirmed_inferences: ["预计下月续费率保持不变（待确认）"],
      },
    });
    expect(wrapped.has_binding).toBe(true);
    expect(wrapped.source_updated).toBe(true);
    expect(wrapped.stale_sources).toHaveLength(1);
    expect(wrapped.unconfirmed_inferences).toHaveLength(1);

    const flat = normalizeFreshnessResponse({
      has_binding: false,
      source_updated: false,
      stale_sources: [],
      unconfirmed_inferences: [],
    });
    expect(flat.has_binding).toBe(false);
    expect(flat.source_updated).toBe(false);
  });

  it("normalizes data-check payloads consistently", () => {
    const res = normalizeDataCheckResponse(
      {
        check: {
          doc_uid: "doc-1",
          is_consistent: false,
          source_updated: true,
          discrepancies: [{ detail: "Total mismatch 70 vs 75" }],
          stale_sources: [],
          unconfirmed_inferences: ["Inference A"],
        },
      },
      "doc-fallback",
    );
    expect(res.doc_uid).toBe("doc-1");
    expect(res.is_consistent).toBe(false);
    expect(res.discrepancies).toHaveLength(1);
    expect(res.unconfirmed_inferences).toEqual(["Inference A"]);
  });
});
