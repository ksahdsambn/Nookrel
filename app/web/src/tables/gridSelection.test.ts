import { describe, expect, it } from "vitest";
import {
  collectSelectedCellsOrdered,
  computeSelectedCellCount,
  type CellRange,
} from "./gridSelection.svelte";
import type { GridFieldDef, GridRecordItem } from "./types";

function makeGridFixtures(rowCount: number, colCount: number) {
  const visibleRecords: GridRecordItem[] = [];
  const visibleRecordIndexByUid = new Map<string, number>();
  for (let r = 0; r < rowCount; r += 1) {
    const uid = `rec_${r}`;
    visibleRecords.push({
      record_uid: uid,
      table_uid: "tbl_1",
      version: 1,
      position: r,
      values: {},
    });
    visibleRecordIndexByUid.set(uid, r);
  }

  const visibleFields: GridFieldDef[] = [];
  const visibleFieldIndexByUid = new Map<string, number>();
  for (let c = 0; c < colCount; c += 1) {
    const uid = `fld_${c}`;
    visibleFields.push({
      field_uid: uid,
      name: `Col ${c}`,
      field_type: "text",
      description: "",
      position: c,
      is_primary: c === 0,
      is_required: false,
      is_unique: false,
      is_indexed: false,
    });
    visibleFieldIndexByUid.set(uid, c);
  }

  return {
    visibleRecords,
    visibleFields,
    visibleRecordIndexByUid,
    visibleFieldIndexByUid,
  };
}

describe("gridSelection O(S^2) rectangle-interval union math", () => {
  it("matches brute-force union count across overlapping ranges, full rows, and full columns", () => {
    const { visibleRecords, visibleFields, visibleRecordIndexByUid, visibleFieldIndexByUid } =
      makeGridFixtures(40, 15);

    const selectionRanges: CellRange[] = [
      // [2..8] x [1..5] = 7 * 5 = 35
      { startRecordUid: "rec_2", endRecordUid: "rec_8", startFieldUid: "fld_1", endFieldUid: "fld_5" },
      // Overlapping [5..12] x [3..9] (reversed start/end to verify normalization)
      { startRecordUid: "rec_12", endRecordUid: "rec_5", startFieldUid: "fld_9", endFieldUid: "fld_3" },
      // Single cell inside overlap + disjoint single cell
      { startRecordUid: "rec_6", endRecordUid: "rec_6", startFieldUid: "fld_4", endFieldUid: "fld_4" },
      { startRecordUid: "rec_30", endRecordUid: "rec_32", startFieldUid: "fld_11", endFieldUid: "fld_13" },
    ];
    const selectedRowUids = new Set(["rec_4", "rec_20"]);
    const selectedFieldUids = new Set(["fld_2", "fld_12"]);

    const fastCount = computeSelectedCellCount({
      visibleRowCount: visibleRecords.length,
      visibleColCount: visibleFields.length,
      selectionRanges,
      selectedRowUids,
      selectedFieldUids,
      visibleRecordIndexByUid,
      visibleFieldIndexByUid,
    });

    const ordered = collectSelectedCellsOrdered({
      visibleRecords,
      visibleFields,
      selectionRanges,
      selectedRowUids,
      selectedFieldUids,
      visibleRecordIndexByUid,
      visibleFieldIndexByUid,
    });

    // Brute force reference check
    let bruteCount = 0;
    for (let r = 0; r < visibleRecords.length; r += 1) {
      const rUid = `rec_${r}`;
      for (let c = 0; c < visibleFields.length; c += 1) {
        const fUid = `fld_${c}`;
        let hit = selectedRowUids.has(rUid) || selectedFieldUids.has(fUid);
        if (!hit) {
          for (const rng of selectionRanges) {
            const r1 = visibleRecordIndexByUid.get(rng.startRecordUid)!;
            const r2 = visibleRecordIndexByUid.get(rng.endRecordUid)!;
            const c1 = visibleFieldIndexByUid.get(rng.startFieldUid)!;
            const c2 = visibleFieldIndexByUid.get(rng.endFieldUid)!;
            if (
              r >= Math.min(r1, r2) &&
              r <= Math.max(r1, r2) &&
              c >= Math.min(c1, c2) &&
              c <= Math.max(c1, c2)
            ) {
              hit = true;
              break;
            }
          }
        }
        if (hit) bruteCount += 1;
      }
    }

    expect(fastCount).toBe(bruteCount);
    expect(ordered).toHaveLength(bruteCount);
  });

  it("computes selectedCellCount instantaneously on 100,000 x 100 virtual grid without scanning cells", () => {
    const visibleRecordIndexByUid = new Map<string, number>([
      ["rec_10", 10],
      ["rec_50000", 50_000],
      ["rec_25000", 25_000],
      ["rec_75000", 75_000],
    ]);
    const visibleFieldIndexByUid = new Map<string, number>([
      ["fld_2", 2],
      ["fld_50", 50],
      ["fld_20", 20],
      ["fld_80", 80],
    ]);

    const t0 = performance.now();
    const count = computeSelectedCellCount({
      visibleRowCount: 100_000,
      visibleColCount: 100,
      selectionRanges: [
        {
          startRecordUid: "rec_10",
          endRecordUid: "rec_50000",
          startFieldUid: "fld_2",
          endFieldUid: "fld_50",
        },
        {
          startRecordUid: "rec_25000",
          endRecordUid: "rec_75000",
          startFieldUid: "fld_20",
          endFieldUid: "fld_80",
        },
      ],
      selectedRowUids: new Set(),
      selectedFieldUids: new Set(),
      visibleRecordIndexByUid,
      visibleFieldIndexByUid,
    });
    const elapsedMs = performance.now() - t0;

    // Area1 = (50000 - 10 + 1) * (50 - 2 + 1) = 49991 * 49 = 2,449,559
    // Area2 = (75000 - 25000 + 1) * (80 - 20 + 1) = 50001 * 61 = 3,050,061
    // Overlap = (50000 - 25000 + 1) * (50 - 20 + 1) = 25001 * 31 = 775,031
    expect(count).toBe(2_449_559 + 3_050_061 - 775_031);
    expect(elapsedMs).toBeLessThan(25);
  });
});
