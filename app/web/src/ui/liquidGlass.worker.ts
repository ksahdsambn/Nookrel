/// <reference lib="webworker" />
import {
  computeDisplacementPixels,
  uint8ToBase64DataUrl,
  type LiquidGlassConfig,
} from "./liquidGlassMath";

export interface LiquidGlassWorkerRequest {
  jobId: number;
  key: string;
  w: number;
  h: number;
  radius: number;
  cfg: LiquidGlassConfig;
}

export interface LiquidGlassWorkerResponse {
  jobId: number;
  key: string;
  mapUrl: string | null;
  scale: number;
}

declare const FileReaderSync:
  | (new () => { readAsDataURL(blob: Blob): string })
  | undefined;

async function encodeRgbaToPngDataUrl(
  bw: number,
  bh: number,
  rgba: Uint8ClampedArray,
): Promise<string | null> {
  if (typeof OffscreenCanvas === "undefined") {
    return null;
  }
  const canvas = new OffscreenCanvas(bw, bh);
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    return null;
  }
  const clamped = new Uint8ClampedArray(rgba.length);
  clamped.set(rgba);
  const imgData = new ImageData(clamped, bw, bh);
  ctx.putImageData(imgData, 0, 0);
  const blob = await canvas.convertToBlob({ type: "image/png" });
  if (typeof FileReaderSync !== "undefined") {
    return new FileReaderSync().readAsDataURL(blob);
  }
  const buf = await blob.arrayBuffer();
  return uint8ToBase64DataUrl(new Uint8Array(buf), "image/png");
}

self.onmessage = (ev: MessageEvent<LiquidGlassWorkerRequest>) => {
  const { jobId, key, w, h, radius, cfg } = ev.data;
  void (async () => {
    try {
      const { bw, bh, scale, rgba } = computeDisplacementPixels(w, h, radius, cfg);
      const mapUrl = await encodeRgbaToPngDataUrl(bw, bh, rgba);
      const reply: LiquidGlassWorkerResponse = { jobId, key, mapUrl, scale };
      self.postMessage(reply);
    } catch {
      const reply: LiquidGlassWorkerResponse = { jobId, key, mapUrl: null, scale: 0 };
      self.postMessage(reply);
    }
  })();
};
