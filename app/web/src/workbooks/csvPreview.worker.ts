/// <reference lib="webworker" />
/// Browser Web Worker for off-main-thread CSV decoding & preview (T094).
/// Supports UTF-8, UTF-8-BOM, GB18030, delimiters (comma/semicolon/tab), quotes,
/// embedded newlines, leading-zero detection, single-pass decode, and lazy preview capping.

import { previewCsvBytes } from "./csvPreviewCore";

self.onmessage = (ev: MessageEvent<{ id: number; type: string; buffer?: ArrayBuffer; delimiter?: string }>) => {
  const { id, type, buffer, delimiter } = ev.data;
  if (type === "cancel") {
    self.postMessage({ id, ok: true, cancelled: true });
    return;
  }
  if (type === "preview" && buffer) {
    try {
      const bytes = new Uint8Array(buffer);
      const result = previewCsvBytes(bytes, delimiter, 20);
      self.postMessage({
        id,
        ok: true,
        result,
      });
    } catch (err) {
      self.postMessage({ id, ok: false, error: err instanceof Error ? err.message : String(err) });
    }
  }
};
