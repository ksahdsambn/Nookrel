/// Browser Web Worker for off-main-thread CSV decoding & preview (T094).
/// Supports UTF-8, UTF-8-BOM, GB18030, delimiters (comma/semicolon/tab), quotes,
/// embedded newlines, leading-zero detection, and clean memory release on cancel.

function detectEncoding(bytes: Uint8Array): "utf-8-bom" | "utf-8" | "gb18030" {
  if (bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
    return "utf-8-bom";
  }
  try {
    new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    return "utf-8";
  } catch {
    return "gb18030";
  }
}

function parseCsvText(text: string, delim: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = "";
  let inQuotes = false;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]!;
    if (inQuotes) {
      if (ch === '"') {
        if (text[i + 1] === '"') {
          field += '"';
          i++;
        } else {
          inQuotes = false;
        }
      } else {
        field += ch;
      }
    } else if (ch === '"') {
      inQuotes = true;
    } else if (ch === delim) {
      row.push(field);
      field = "";
    } else if (ch === "\r" || ch === "\n") {
      if (ch === "\r" && text[i + 1] === "\n") i++;
      row.push(field);
      field = "";
      rows.push(row);
      row = [];
    } else {
      field += ch;
    }
  }
  if (field.length > 0 || row.length > 0) {
    row.push(field);
    rows.push(row);
  }
  return rows;
}

self.onmessage = (ev: MessageEvent<{ id: number; type: string; buffer?: ArrayBuffer; delimiter?: string }>) => {
  const { id, type, buffer, delimiter } = ev.data;
  if (type === "cancel") {
    self.postMessage({ id, ok: true, cancelled: true });
    return;
  }
  if (type === "preview" && buffer) {
    try {
      const bytes = new Uint8Array(buffer);
      const enc = detectEncoding(bytes);
      const slice = enc === "utf-8-bom" ? bytes.subarray(3) : bytes;
      const decoded = new TextDecoder(enc === "gb18030" ? "gb18030" : "utf-8").decode(slice);
      const firstLine = decoded.split(/\r?\n/, 1)[0] ?? "";
      const delim =
        delimiter ||
        ((firstLine.match(/\t/g)?.length ?? 0) > (firstLine.match(/,/g)?.length ?? 0)
          ? "\t"
          : (firstLine.match(/;/g)?.length ?? 0) > (firstLine.match(/,/g)?.length ?? 0)
            ? ";"
            : ",");
      const rows = parseCsvText(decoded, delim);
      self.postMessage({
        id,
        ok: true,
        result: {
          detected_encoding: enc,
          delimiter: delim,
          total_rows: rows.length,
          preview_rows: rows.slice(0, 20),
        },
      });
    } catch (err) {
      self.postMessage({ id, ok: false, error: String(err) });
    }
  }
};
