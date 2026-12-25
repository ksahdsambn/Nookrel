export type CsvEncoding = "utf-8-bom" | "utf-8" | "gb18030";

export interface CsvPreviewResult {
  detected_encoding: CsvEncoding;
  delimiter: string;
  total_rows: number;
  preview_rows: string[][];
}

/**
 * Decodes raw CSV bytes ONCE instead of running TextDecoder twice.
 * Preserves UTF-8 BOM detection and falls back cleanly to GB18030 on non-UTF-8 byte sequences.
 */
export function decodeCsvBytesOnce(bytes: Uint8Array): { encoding: CsvEncoding; text: string } {
  if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    return {
      encoding: "utf-8-bom",
      text: new TextDecoder("utf-8").decode(bytes.subarray(3)),
    };
  }
  try {
    return {
      encoding: "utf-8",
      text: new TextDecoder("utf-8", { fatal: true }).decode(bytes),
    };
  } catch {
    return {
      encoding: "gb18030",
      text: new TextDecoder("gb18030").decode(bytes),
    };
  }
}

export function detectCsvDelimiter(text: string, explicitDelimiter?: string): string {
  if (explicitDelimiter) return explicitDelimiter;
  let tabs = 0;
  let commas = 0;
  let semis = 0;
  let inQuotes = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]!;
    if (ch === '"') {
      if (inQuotes && text[i + 1] === '"') {
        i++;
      } else {
        inQuotes = !inQuotes;
      }
    } else if (!inQuotes) {
      if (ch === "\r" || ch === "\n") break;
      if (ch === "\t") tabs++;
      else if (ch === ",") commas++;
      else if (ch === ";") semis++;
    }
  }
  if (tabs > commas && tabs >= semis) return "\t";
  if (semis > commas) return ";";
  return ",";
}

/**
 * Lazily parses CSV rows up to `maxPreviewRows` without allocating strings or arrays
 * for remaining rows while still counting total rows accurately across quoted newlines.
 */
export function parseCsvPreviewLazy(
  text: string,
  delim: string,
  maxPreviewRows = 20,
): { total_rows: number; preview_rows: string[][] } {
  const previewRows: string[][] = [];
  let totalRows = 0;
  let row: string[] = [];
  let field = "";
  let inQuotes = false;
  let rowFieldCount = 0;
  let fieldNonEmpty = false;

  for (let i = 0; i < text.length; i++) {
    const ch = text[i]!;
    const collectPreview = totalRows < maxPreviewRows;
    if (inQuotes) {
      if (ch === '"') {
        if (text[i + 1] === '"') {
          if (collectPreview) field += '"';
          fieldNonEmpty = true;
          i++;
        } else {
          inQuotes = false;
        }
      } else {
        if (collectPreview) field += ch;
        fieldNonEmpty = true;
      }
    } else if (ch === '"') {
      inQuotes = true;
    } else if (ch === delim) {
      if (collectPreview) {
        row.push(field);
        field = "";
      }
      rowFieldCount++;
      fieldNonEmpty = false;
    } else if (ch === "\r" || ch === "\n") {
      if (ch === "\r" && text[i + 1] === "\n") i++;
      if (collectPreview) {
        row.push(field);
        field = "";
        previewRows.push(row);
        row = [];
      }
      totalRows++;
      rowFieldCount = 0;
      fieldNonEmpty = false;
    } else {
      if (collectPreview) field += ch;
      fieldNonEmpty = true;
    }
  }

  if (fieldNonEmpty || rowFieldCount > 0) {
    if (totalRows < maxPreviewRows) {
      row.push(field);
      previewRows.push(row);
    }
    totalRows++;
  }

  return { total_rows: totalRows, preview_rows: previewRows };
}

export function previewCsvBytes(
  bytes: Uint8Array,
  delimiter?: string,
  maxPreviewRows = 20,
): CsvPreviewResult {
  const { encoding, text } = decodeCsvBytesOnce(bytes);
  const resolvedDelimiter = detectCsvDelimiter(text, delimiter);
  const { total_rows, preview_rows } = parseCsvPreviewLazy(text, resolvedDelimiter, maxPreviewRows);
  return {
    detected_encoding: encoding,
    delimiter: resolvedDelimiter,
    total_rows,
    preview_rows,
  };
}
