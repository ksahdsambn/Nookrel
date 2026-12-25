/*!
 * Pure element-local refraction math & dimension quantization for Liquid Glass.
 * Shared between main thread (`liquidGlass.ts`) and Web Worker (`liquidGlass.worker.ts`)
 * with zero DOM globals so Worker bundles stay minimal and main-thread blocking drops to ~0ms.
 *
 * Adapted from liquid-glass-js (https://github.com/dashersw/liquid-glass-js) —
 * Copyright (c) 2025 Armagan Amcalar, MIT.
 */

export interface LiquidGlassConfig {
  edgeIntensity: number;
  rimIntensity: number;
  baseIntensity: number;
  edgeDistance: number;
  rimDistance: number;
  baseDistance: number;
  cornerBoost: number;
  rippleEffect: number;
  blurRadius: number;
  /** Center distortion ("Enable Center Warp"); off keeps the middle legible. */
  warp: boolean;
}

export const GLASS_PRESET: LiquidGlassConfig = {
  edgeIntensity: 0.015,
  rimIntensity: 0.028,
  baseIntensity: 0.05,
  edgeDistance: 0.5,
  rimDistance: 1.7,
  baseDistance: 0.2,
  cornerBoost: 0.06,
  rippleEffect: 0.26,
  blurRadius: 2,
  warp: false,
};

export const SUPERSAMPLE = 2;
export const MAX_MAP_EDGE = 1024;
export const BLUR_STD_PER_RADIUS = 0.35;

export interface QuantizedGlassGeometry {
  w: number;
  h: number;
  radius: number;
}

function quantizeDimension(px: number): number {
  const clamped = Math.max(2, Math.round(px));
  if (clamped < 96) {
    return Math.max(2, Math.round(clamped / 2) * 2);
  }
  return Math.max(96, Math.round(clamped / 8) * 8);
}

/**
 * Quantize element dimensions & corner radius in element-local CSS pixels
 * (completely independent of viewport `window.innerWidth` / `innerHeight`).
 */
export function quantizeGlassGeometry(
  rawW: number,
  rawH: number,
  rawRadius: number,
): QuantizedGlassGeometry {
  const w = quantizeDimension(rawW);
  const h = quantizeDimension(rawH);
  const maxR = Math.min(w, h) / 2;
  const quantizedR = Math.max(0, Math.round(rawRadius / 2) * 2);
  const radius = Math.min(quantizedR, maxR);
  return { w, h, radius };
}

export function buildGlassCacheKey(
  geom: QuantizedGlassGeometry,
  cfg: LiquidGlassConfig,
): string {
  return [
    geom.w,
    geom.h,
    geom.radius,
    cfg.edgeIntensity,
    cfg.rimIntensity,
    cfg.baseIntensity,
    cfg.edgeDistance,
    cfg.rimDistance,
    cfg.baseDistance,
    cfg.cornerBoost,
    cfg.rippleEffect,
    cfg.blurRadius,
    cfg.warp ? 1 : 0,
  ].join("|");
}

export interface ComputedDisplacementPixels {
  bw: number;
  bh: number;
  scale: number;
  rgba: Uint8ClampedArray;
}

function clampByte(v: number): number {
  return Math.max(0, Math.min(255, Math.round(v)));
}

/**
 * Compute displacement map RGBA bytes using isotropic element-local pixel units
 * (`localBasisPx`), independent of `window.innerWidth` / `window.innerHeight`.
 */
export function computeDisplacementPixels(
  w: number,
  h: number,
  radius: number,
  cfg: LiquidGlassConfig,
): ComputedDisplacementPixels {
  const ss = Math.max(0.25, Math.min(SUPERSAMPLE, MAX_MAP_EDGE / Math.max(w, h)));
  const bw = Math.max(1, Math.round(w * ss));
  const bh = Math.max(1, Math.round(h * ss));
  const r = radius * ss;
  const minDim = Math.max(1, Math.min(w, h));
  // Isotropic element-local pixel basis (bounded so tiny pills stay crisp and
  // wide surfaces never over-shear on 4K displays).
  const localBasisPx = Math.max(200, Math.min(720, Math.max(w, h)));

  const totalPixels = bw * bh;
  const dx = new Float32Array(totalPixels);
  const dy = new Float32Array(totalPixels);
  let maxAbs = 0;

  const halfBw = bw / 2;
  const halfBh = bh / 2;
  const innerHalfW = halfBw - r;
  const innerHalfH = halfBh - r;

  for (let py = 0; py < bh; py++) {
    const cy = (py + 0.5) / bh;
    const ty = Math.abs(py + 0.5 - halfBh) - innerHalfH;
    const minCy = Math.min(cy, 1 - cy);

    for (let px = 0; px < bw; px++) {
      const cx = (px + 0.5) / bw;
      const tx = Math.abs(px + 0.5 - halfBw) - innerHalfW;
      const outside = Math.hypot(Math.max(tx, 0), Math.max(ty, 0));
      const inside = Math.min(Math.max(tx, ty), 0);
      const distPx = Math.max(-(outside + inside - r), 0) / ss;

      // Fast skip deep interior when center warp is disabled: displacement is ~0.
      if (!cfg.warp && distPx > 32) {
        continue;
      }

      const edgeFall = Math.exp(-distPx * cfg.edgeDistance);
      const rimFall = Math.exp(-distPx * cfg.rimDistance);
      const baseComponent = cfg.warp
        ? (1 - Math.exp(-distPx * cfg.baseDistance)) * cfg.baseIntensity
        : 0;
      const total = baseComponent + edgeFall * cfg.edgeIntensity + rimFall * cfg.rimIntensity;

      let nx = cx - 0.5;
      let ny = cy - 0.5;
      const len = Math.hypot(nx, ny);
      if (len > 0) {
        nx /= len;
        ny /= len;
      }

      const cornerNorm = Math.max(Math.min(cx, 1 - cx), minCy) * minDim;
      const corner = Math.exp(-cornerNorm * 0.3) * cfg.cornerBoost;
      const ripple = Math.sin((distPx / minDim) * 25) * cfg.rippleEffect * rimFall;

      const fx = (nx * (total + corner) - ny * ripple) * localBasisPx;
      const fy = (ny * (total + corner) + nx * ripple) * localBasisPx;

      const i = py * bw + px;
      dx[i] = fx;
      dy[i] = fy;
      const absX = Math.abs(fx);
      const absY = Math.abs(fy);
      if (absX > maxAbs) maxAbs = absX;
      if (absY > maxAbs) maxAbs = absY;
    }
  }

  const scale = Math.max(maxAbs * 2, 1e-4);
  const bias = scale * (128 / 255 - 0.5);
  const neutralByte = 128;
  const rgba = new Uint8ClampedArray(totalPixels * 4);

  for (let i = 0; i < totalPixels; i++) {
    const dxi = dx[i] ?? 0;
    const dyi = dy[i] ?? 0;
    const base = i * 4;
    if (dxi === 0 && dyi === 0) {
      rgba[base] = neutralByte;
      rgba[base + 1] = neutralByte;
    } else {
      rgba[base] = clampByte(255 * (0.5 + (dxi + bias) / scale));
      rgba[base + 1] = clampByte(255 * (0.5 + (dyi + bias) / scale));
    }
    rgba[base + 2] = 128;
    rgba[base + 3] = 255;
  }

  return { bw, bh, scale, rgba };
}

export function uint8ToBase64DataUrl(bytes: Uint8Array, mime = "image/png"): string {
  const chunkSize = 0x8000;
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += chunkSize) {
    const slice = bytes.subarray(offset, Math.min(offset + chunkSize, bytes.length));
    binary += String.fromCharCode(...slice);
  }
  return `data:${mime};base64,${btoa(binary)}`;
}
