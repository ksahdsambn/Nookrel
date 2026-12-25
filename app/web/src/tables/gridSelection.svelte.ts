import type { GridFieldDef, GridRecordItem } from "./types";

export interface CellCoord {
  recordUid: string;
  fieldUid: string;
}

export interface CellRange {
  startRecordUid: string;
  endRecordUid: string;
  startFieldUid: string;
  endFieldUid: string;
}

export interface RangeBounds {
  minRow: number;
  maxRow: number;
  minCol: number;
  maxCol: number;
}

function lowerBound(sorted: readonly number[], target: number): number {
  let lo = 0;
  let hi = sorted.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if ((sorted[mid] ?? 0) < target) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }
  return lo;
}

function countInSortedRange(sorted: readonly number[], startInclusive: number, endExclusive: number): number {
  if (sorted.length === 0 || endExclusive <= startInclusive) return 0;
  return lowerBound(sorted, endExclusive) - lowerBound(sorted, startInclusive);
}

export function resolveCellRangeBounds(
  range: CellRange,
  visibleRecordIndexByUid: ReadonlyMap<string, number>,
  visibleFieldIndexByUid: ReadonlyMap<string, number>,
): RangeBounds | null {
  const r1 = visibleRecordIndexByUid.get(range.startRecordUid);
  const r2 = visibleRecordIndexByUid.get(range.endRecordUid);
  const c1 = visibleFieldIndexByUid.get(range.startFieldUid);
  const c2 = visibleFieldIndexByUid.get(range.endFieldUid);
  if (r1 === undefined || r2 === undefined || c1 === undefined || c2 === undefined) {
    return null;
  }
  return {
    minRow: Math.min(r1, r2),
    maxRow: Math.max(r1, r2),
    minCol: Math.min(c1, c2),
    maxCol: Math.max(c1, c2),
  };
}

/**
 * Exact O(S^2 log S + K_r log K_r + K_c log K_c) 2D rectangle-interval union cardinality.
 * Completely independent of total visible rows × columns (R × C).
 */
export function computeSelectedCellCount(params: {
  visibleRowCount: number;
  visibleColCount: number;
  selectionRanges: readonly CellRange[];
  selectedRowUids: ReadonlySet<string>;
  selectedFieldUids: ReadonlySet<string>;
  visibleRecordIndexByUid: ReadonlyMap<string, number>;
  visibleFieldIndexByUid: ReadonlyMap<string, number>;
}): number {
  const {
    visibleRowCount,
    visibleColCount,
    selectionRanges,
    selectedRowUids,
    selectedFieldUids,
    visibleRecordIndexByUid,
    visibleFieldIndexByUid,
  } = params;

  if (visibleRowCount <= 0 || visibleColCount <= 0) return 0;

  const fullRows: number[] = [];
  for (const uid of selectedRowUids) {
    const idx = visibleRecordIndexByUid.get(uid);
    if (idx !== undefined) fullRows.push(idx);
  }
  fullRows.sort((a, b) => a - b);

  const fullCols: number[] = [];
  for (const uid of selectedFieldUids) {
    const idx = visibleFieldIndexByUid.get(uid);
    if (idx !== undefined) fullCols.push(idx);
  }
  fullCols.sort((a, b) => a - b);

  const kR = fullRows.length;
  const kC = fullCols.length;
  let total = kR * visibleColCount + kC * visibleRowCount - kR * kC;

  if (selectionRanges.length === 0 || kR === visibleRowCount || kC === visibleColCount) {
    return total;
  }

  const rects: RangeBounds[] = [];
  const rowEndpointsSet = new Set<number>();
  for (const range of selectionRanges) {
    const b = resolveCellRangeBounds(range, visibleRecordIndexByUid, visibleFieldIndexByUid);
    if (!b) continue;
    rects.push(b);
    rowEndpointsSet.add(b.minRow);
    rowEndpointsSet.add(b.maxRow + 1);
  }

  if (rects.length === 0) return total;

  const ys = [...rowEndpointsSet].sort((a, b) => a - b);
  for (let i = 0; i < ys.length - 1; i += 1) {
    const yStart = ys[i]!;
    const yEnd = ys[i + 1]!;
    const uncoveredRows = yEnd - yStart - countInSortedRange(fullRows, yStart, yEnd);
    if (uncoveredRows <= 0) continue;

    const colIntervals: Array<[number, number]> = [];
    for (const rect of rects) {
      if (rect.minRow <= yStart && rect.maxRow + 1 >= yEnd) {
        colIntervals.push([rect.minCol, rect.maxCol + 1]);
      }
    }
    if (colIntervals.length === 0) continue;

    colIntervals.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    let curStart = colIntervals[0]![0];
    let curEnd = colIntervals[0]![1];
    for (let k = 1; k < colIntervals.length; k += 1) {
      const [nextStart, nextEnd] = colIntervals[k]!;
      if (nextStart <= curEnd) {
        if (nextEnd > curEnd) curEnd = nextEnd;
      } else {
        const uncoveredCols = curEnd - curStart - countInSortedRange(fullCols, curStart, curEnd);
        if (uncoveredCols > 0) {
          total += uncoveredRows * uncoveredCols;
        }
        curStart = nextStart;
        curEnd = nextEnd;
      }
    }
    const uncoveredCols = curEnd - curStart - countInSortedRange(fullCols, curStart, curEnd);
    if (uncoveredCols > 0) {
      total += uncoveredRows * uncoveredCols;
    }
  }

  return total;
}

/**
 * Collects selected cells ordered by (rowIdx, colIdx) by visiting only selected intervals
 * rather than scanning all visibleRecords × visibleFields.
 */
export function collectSelectedCellsOrdered(params: {
  visibleRecords: readonly GridRecordItem[];
  visibleFields: readonly GridFieldDef[];
  selectionRanges: readonly CellRange[];
  selectedRowUids: ReadonlySet<string>;
  selectedFieldUids: ReadonlySet<string>;
  visibleRecordIndexByUid: ReadonlyMap<string, number>;
  visibleFieldIndexByUid: ReadonlyMap<string, number>;
}): Array<{ recordUid: string; fieldUid: string; rowIdx: number; colIdx: number }> {
  const {
    visibleRecords,
    visibleFields,
    selectionRanges,
    selectedRowUids,
    selectedFieldUids,
    visibleRecordIndexByUid,
    visibleFieldIndexByUid,
  } = params;

  const R = visibleRecords.length;
  const C = visibleFields.length;
  if (R === 0 || C === 0) return [];

  const rects: RangeBounds[] = [];
  for (const range of selectionRanges) {
    const b = resolveCellRangeBounds(range, visibleRecordIndexByUid, visibleFieldIndexByUid);
    if (b) rects.push(b);
  }

  const fullColIndices: number[] = [];
  for (const fUid of selectedFieldUids) {
    const idx = visibleFieldIndexByUid.get(fUid);
    if (idx !== undefined) fullColIndices.push(idx);
  }
  fullColIndices.sort((a, b) => a - b);

  const candidateRowSet = new Set<number>();
  if (fullColIndices.length > 0) {
    for (let r = 0; r < R; r += 1) candidateRowSet.add(r);
  } else {
    for (const rUid of selectedRowUids) {
      const idx = visibleRecordIndexByUid.get(rUid);
      if (idx !== undefined) candidateRowSet.add(idx);
    }
    for (const b of rects) {
      for (let r = b.minRow; r <= b.maxRow; r += 1) {
        candidateRowSet.add(r);
      }
    }
  }

  const candidateRows = [...candidateRowSet].sort((a, b) => a - b);
  const out: Array<{ recordUid: string; fieldUid: string; rowIdx: number; colIdx: number }> = [];

  for (const rIdx of candidateRows) {
    const rec = visibleRecords[rIdx];
    if (!rec) continue;
    if (selectedRowUids.has(rec.record_uid)) {
      for (let cIdx = 0; cIdx < C; cIdx += 1) {
        const field = visibleFields[cIdx];
        if (field) {
          out.push({ recordUid: rec.record_uid, fieldUid: field.field_uid, rowIdx: rIdx, colIdx: cIdx });
        }
      }
      continue;
    }

    const colSet = new Set<number>(fullColIndices);
    for (const b of rects) {
      if (rIdx >= b.minRow && rIdx <= b.maxRow) {
        for (let c = b.minCol; c <= b.maxCol; c += 1) {
          colSet.add(c);
        }
      }
    }
    const sortedCols = [...colSet].sort((a, b) => a - b);
    for (const cIdx of sortedCols) {
      const field = visibleFields[cIdx];
      if (field) {
        out.push({ recordUid: rec.record_uid, fieldUid: field.field_uid, rowIdx: rIdx, colIdx: cIdx });
      }
    }
  }

  return out;
}

/**
 * Reactive Svelte 5 selection state controller for VirtualTableGrid.
 */
export class GridSelectionController {
  anchorCell = $state<CellCoord | null>(null);
  focusCell = $state<CellCoord | null>(null);
  selectionRanges = $state<CellRange[]>([]);
  selectedRowUids = $state<Set<string>>(new Set());
  selectedFieldUids = $state<Set<string>>(new Set());
  draggingSelect = $state<boolean>(false);
  draggingFill = $state<boolean>(false);
  fillTargetCell = $state<CellCoord | null>(null);

  reset(): void {
    this.anchorCell = null;
    this.focusCell = null;
    this.selectionRanges = [];
    this.selectedRowUids = new Set();
    this.selectedFieldUids = new Set();
    this.draggingSelect = false;
    this.draggingFill = false;
    this.fillTargetCell = null;
  }

  selectSingleCell(recordUid: string, fieldUid: string): void {
    this.anchorCell = { recordUid, fieldUid };
    this.focusCell = { recordUid, fieldUid };
    this.selectionRanges = [
      {
        startRecordUid: recordUid,
        endRecordUid: recordUid,
        startFieldUid: fieldUid,
        endFieldUid: fieldUid,
      },
    ];
    this.selectedRowUids = new Set();
    this.selectedFieldUids = new Set();
  }

  extendToCell(recordUid: string, fieldUid: string, replaceLast = true): void {
    if (!this.anchorCell) {
      this.selectSingleCell(recordUid, fieldUid);
      return;
    }
    this.focusCell = { recordUid, fieldUid };
    const nextRange: CellRange = {
      startRecordUid: this.anchorCell.recordUid,
      endRecordUid: recordUid,
      startFieldUid: this.anchorCell.fieldUid,
      endFieldUid: fieldUid,
    };
    if (replaceLast && this.selectionRanges.length > 1) {
      this.selectionRanges = [...this.selectionRanges.slice(0, -1), nextRange];
    } else {
      this.selectionRanges = [nextRange];
    }
    this.selectedRowUids = new Set();
    this.selectedFieldUids = new Set();
  }

  toggleOrAppendCell(recordUid: string, fieldUid: string): void {
    this.anchorCell = { recordUid, fieldUid };
    this.focusCell = { recordUid, fieldUid };
    const exactIdx = this.selectionRanges.findIndex(
      (r) =>
        r.startRecordUid === recordUid &&
        r.endRecordUid === recordUid &&
        r.startFieldUid === fieldUid &&
        r.endFieldUid === fieldUid,
    );
    if (exactIdx >= 0 && this.selectionRanges.length > 1) {
      this.selectionRanges = this.selectionRanges.filter((_, idx) => idx !== exactIdx);
    } else {
      this.selectionRanges = [
        ...this.selectionRanges,
        {
          startRecordUid: recordUid,
          endRecordUid: recordUid,
          startFieldUid: fieldUid,
          endFieldUid: fieldUid,
        },
      ];
    }
  }
}
