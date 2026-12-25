/*!
 * Liquid Glass — refraction Svelte 5 action (Worker-offloaded, element-local).
 *
 * The refraction field is a port of the fragment shader in liquid-glass-js
 * (https://github.com/dashersw/liquid-glass-js) — Copyright (c) 2025 Armagan
 * Amcalar, MIT. Permission is hereby granted, free of charge, to any person
 * obtaining a copy of that software to deal in it without restriction,
 * provided this notice travels with it; it is provided "as is", without
 * warranty of any kind. Keep this header on any copy or port.
 *
 * Pair with `.liquid-glass` from ../styles/liquid-glass.css:
 *   <div class="liquid-glass" use:liquidGlass>…</div>
 */

import {
  BLUR_STD_PER_RADIUS,
  buildGlassCacheKey,
  computeDisplacementPixels,
  GLASS_PRESET,
  quantizeGlassGeometry,
  uint8ToBase64DataUrl,
  type LiquidGlassConfig,
  type QuantizedGlassGeometry,
} from "./liquidGlassMath";
import type {
  LiquidGlassWorkerRequest,
  LiquidGlassWorkerResponse,
} from "./liquidGlass.worker";

export type { LiquidGlassConfig, QuantizedGlassGeometry };
export { buildGlassCacheKey, computeDisplacementPixels, GLASS_PRESET, quantizeGlassGeometry };

interface FilterEntry {
  id: string;
  node: SVGFilterElement;
  refs: number;
}

type PendingSubscriber = (entry: FilterEntry | null) => void;

interface PendingBakeJob {
  jobId: number;
  geom: QuantizedGlassGeometry;
  cfg: LiquidGlassConfig;
  subscribers: Set<PendingSubscriber>;
}

const filters = new Map<string, FilterEntry>();
const pendingJobs = new Map<string, PendingBakeJob>();
const pendingByJobId = new Map<number, string>();

let defsSvg: SVGSVGElement | null = null;
let nextFilterId = 0;
let nextJobId = 1;
let sharedWorker: Worker | null = null;
let workerUnavailable = false;

// Single global window resize listener shared across all mounted `use:liquidGlass` nodes.
const resizeSubscribers = new Set<() => void>();
let globalResizeTimer: ReturnType<typeof setTimeout> | undefined;
let globalResizeListening = false;

function handleGlobalWindowResize(): void {
  clearTimeout(globalResizeTimer);
  globalResizeTimer = setTimeout(() => {
    for (const cb of resizeSubscribers) {
      cb();
    }
  }, 180);
}

export function subscribeSharedWindowResize(cb: () => void): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }
  resizeSubscribers.add(cb);
  if (!globalResizeListening) {
    window.addEventListener("resize", handleGlobalWindowResize, { passive: true });
    globalResizeListening = true;
  }
  return () => {
    resizeSubscribers.delete(cb);
    if (resizeSubscribers.size === 0 && globalResizeListening) {
      window.removeEventListener("resize", handleGlobalWindowResize);
      clearTimeout(globalResizeTimer);
      globalResizeTimer = undefined;
      globalResizeListening = false;
    }
  };
}

export function getSharedResizeSubscriberCount(): number {
  return resizeSubscribers.size;
}

/**
 * Sticky topbars and modal surfaces use high-blur frosted CSS washes
 * (`blur(22px..28px) saturate(165%)` + >=76% theme surface alpha) so scrolled
 * body text never bleeds through a sharp `stdDeviation = 0.7` SVG filter.
 */
export function shouldSkipSvgDisplacement(
  node: Pick<HTMLElement, "classList">,
  currentConfig?: Partial<LiquidGlassConfig>,
): boolean {
  if (currentConfig?.blurRadius !== undefined) {
    return false;
  }
  return (
    node.classList.contains("liquid-glass--modal") ||
    node.classList.contains("liquid-glass--topbar") ||
    node.classList.contains("nk-pill-header") ||
    node.classList.contains("nk-guest-header")
  );
}

/**
 * Backdrop-filters referencing SVG filters are Chromium-only. Feature queries
 * can't tell (Safari parses but paints nothing), so gate on engine.
 */
function isSupported(): boolean {
  if (
    typeof window === "undefined" ||
    typeof navigator === "undefined" ||
    typeof document === "undefined"
  ) {
    return false;
  }
  if (typeof ResizeObserver === "undefined") {
    return false;
  }
  try {
    if (window.matchMedia?.("(prefers-reduced-transparency: reduce)").matches) {
      return false;
    }
  } catch {
    // Ignore matchMedia errors in older or mocked environments.
  }
  const brands = (navigator as Navigator & { userAgentData?: { brands?: { brand: string }[] } })
    .userAgentData?.brands;
  if (brands && brands.length > 0) {
    return brands.some((b) => /Chromium|Google Chrome|Microsoft Edge/i.test(b.brand));
  }
  return /Chrome\//.test(navigator.userAgent);
}

function ensureDefs(): SVGSVGElement {
  if (!defsSvg || !defsSvg.isConnected) {
    const svgNs = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(svgNs, "svg");
    svg.setAttribute("width", "0");
    svg.setAttribute("height", "0");
    svg.style.position = "fixed";
    svg.style.pointerEvents = "none";
    svg.setAttribute("aria-hidden", "true");
    svg.appendChild(document.createElementNS(svgNs, "defs"));
    document.body.appendChild(svg);
    defsSvg = svg;
  }
  return defsSvg;
}

function mountSvgFilter(
  key: string,
  geom: QuantizedGlassGeometry,
  cfg: LiquidGlassConfig,
  mapUrl: string,
  scale: number,
): FilterEntry | null {
  if (typeof document === "undefined") return null;
  const existing = filters.get(key);
  if (existing && existing.node.isConnected) {
    return existing;
  }
  if (existing) {
    filters.delete(key);
  }

  const id = `liquid-glass-${nextFilterId++}`;
  const svgNs = "http://www.w3.org/2000/svg";
  const filter = document.createElementNS(svgNs, "filter");
  filter.setAttribute("id", id);

  const marginPx = scale / 2 + 3 * cfg.blurRadius * BLUR_STD_PER_RADIUS;
  const mx = (marginPx / geom.w) * 100;
  const my = (marginPx / geom.h) * 100;
  filter.setAttribute("x", `${-mx}%`);
  filter.setAttribute("y", `${-my}%`);
  filter.setAttribute("width", `${100 + 2 * mx}%`);
  filter.setAttribute("height", `${100 + 2 * my}%`);
  filter.setAttribute("color-interpolation-filters", "sRGB");
  filter.dataset["key"] = key;

  const feImage = document.createElementNS(svgNs, "feImage");
  feImage.setAttribute("href", mapUrl);
  feImage.setAttribute("x", "0%");
  feImage.setAttribute("y", "0%");
  feImage.setAttribute("width", "100%");
  feImage.setAttribute("height", "100%");
  feImage.setAttribute("preserveAspectRatio", "none");
  feImage.setAttribute("result", "map");

  const feDisplacement = document.createElementNS(svgNs, "feDisplacementMap");
  feDisplacement.setAttribute("in", "SourceGraphic");
  feDisplacement.setAttribute("in2", "map");
  feDisplacement.setAttribute("scale", String(scale));
  feDisplacement.setAttribute("xChannelSelector", "R");
  feDisplacement.setAttribute("yChannelSelector", "G");
  feDisplacement.setAttribute("result", "displaced");

  const feBlur = document.createElementNS(svgNs, "feGaussianBlur");
  feBlur.setAttribute("in", "displaced");
  feBlur.setAttribute("stdDeviation", String(cfg.blurRadius * BLUR_STD_PER_RADIUS));

  filter.append(feImage, feDisplacement, feBlur);
  const defs = ensureDefs().querySelector("defs");
  if (!defs) {
    return null;
  }
  defs.appendChild(filter);

  const entry: FilterEntry = { id, node: filter, refs: 0 };
  filters.set(key, entry);
  return entry;
}

function finalizePendingJob(key: string, mapUrl: string | null, scale: number): void {
  const job = pendingJobs.get(key);
  if (!job) return;
  pendingJobs.delete(key);
  pendingByJobId.delete(job.jobId);

  if (!mapUrl || job.subscribers.size === 0) {
    for (const sub of job.subscribers) sub(null);
    return;
  }

  const entry = mountSvgFilter(key, job.geom, job.cfg, mapUrl, scale);
  for (const sub of job.subscribers) {
    sub(entry);
  }
  // If every subscriber cancelled/rejected while dispatching, prune unused filter node.
  if (entry && entry.refs <= 0) {
    filters.delete(key);
    entry.node.remove();
  }
}

function getOrCreateWorker(): Worker | null {
  if (workerUnavailable || typeof Worker === "undefined" || typeof OffscreenCanvas === "undefined") {
    return null;
  }
  if (sharedWorker) {
    return sharedWorker;
  }
  try {
    const w = new Worker(new URL("./liquidGlass.worker.ts", import.meta.url), {
      type: "module",
    });
    w.onmessage = (ev: MessageEvent<LiquidGlassWorkerResponse>) => {
      const { jobId, key, mapUrl, scale } = ev.data;
      const mappedKey = pendingByJobId.get(jobId) ?? key;
      finalizePendingJob(mappedKey, mapUrl, scale);
    };
    w.onerror = () => {
      workerUnavailable = true;
      sharedWorker?.terminate();
      sharedWorker = null;
      // Fail open to CSS blur fallback for any in-flight jobs without blocking main thread.
      const keys = Array.from(pendingJobs.keys());
      for (const k of keys) {
        finalizePendingJob(k, null, 0);
      }
    };
    sharedWorker = w;
    return w;
  } catch {
    workerUnavailable = true;
    return null;
  }
}

async function fallbackBakeAsync(
  geom: QuantizedGlassGeometry,
  cfg: LiquidGlassConfig,
): Promise<{ mapUrl: string | null; scale: number }> {
  const { bw, bh, scale, rgba } = computeDisplacementPixels(geom.w, geom.h, geom.radius, cfg);
  if (typeof OffscreenCanvas !== "undefined") {
    const oc = new OffscreenCanvas(bw, bh);
    const ctx = oc.getContext("2d");
    if (ctx) {
      const copy = new Uint8ClampedArray(rgba.length);
      copy.set(rgba);
      ctx.putImageData(new ImageData(copy, bw, bh), 0, 0);
      const blob = await oc.convertToBlob({ type: "image/png" });
      const buf = await blob.arrayBuffer();
      return { mapUrl: uint8ToBase64DataUrl(new Uint8Array(buf), "image/png"), scale };
    }
  }
  if (typeof document !== "undefined") {
    const canvas = document.createElement("canvas");
    canvas.width = bw;
    canvas.height = bh;
    const ctx = canvas.getContext("2d");
    if (ctx) {
      const copy = new Uint8ClampedArray(rgba.length);
      copy.set(rgba);
      ctx.putImageData(new ImageData(copy, bw, bh), 0, 0);
      const mapUrl = await new Promise<string | null>((resolve) => {
        if (typeof canvas.toBlob === "function") {
          canvas.toBlob((blob) => {
            if (!blob) {
              resolve(null);
              return;
            }
            void blob.arrayBuffer().then(
              (buf) => resolve(uint8ToBase64DataUrl(new Uint8Array(buf), "image/png")),
              () => resolve(null),
            );
          }, "image/png");
        } else {
          resolve(canvas.toDataURL("image/png"));
        }
      });
      return { mapUrl, scale };
    }
  }
  return { mapUrl: null, scale: 0 };
}

function requestFilterAsync(
  key: string,
  geom: QuantizedGlassGeometry,
  cfg: LiquidGlassConfig,
  onReady: PendingSubscriber,
): () => void {
  const cached = filters.get(key);
  if (cached && cached.node.isConnected) {
    onReady(cached);
    return () => {};
  }
  if (cached) {
    filters.delete(key);
  }

  let job = pendingJobs.get(key);
  if (job) {
    job.subscribers.add(onReady);
    return () => {
      job?.subscribers.delete(onReady);
    };
  }

  const jobId = nextJobId++;
  const subscribers = new Set<PendingSubscriber>([onReady]);
  job = { jobId, geom, cfg, subscribers };
  pendingJobs.set(key, job);
  pendingByJobId.set(jobId, key);

  const worker = getOrCreateWorker();
  if (worker) {
    const msg: LiquidGlassWorkerRequest = {
      jobId,
      key,
      w: geom.w,
      h: geom.h,
      radius: geom.radius,
      cfg,
    };
    worker.postMessage(msg);
  } else {
    queueMicrotask(() => {
      void fallbackBakeAsync(geom, cfg).then(
        ({ mapUrl, scale }) => finalizePendingJob(key, mapUrl, scale),
        () => finalizePendingJob(key, null, 0),
      );
    });
  }

  return () => {
    const activeJob = pendingJobs.get(key);
    if (activeJob) {
      activeJob.subscribers.delete(onReady);
    }
  };
}

/**
 * Svelte 5 action attaching a live SVG displacement refraction filter to a
 * `.liquid-glass` element with off-thread Worker baking.
 */
export function liquidGlass(
  node: HTMLElement,
  config?: Partial<LiquidGlassConfig>,
): { update(next?: Partial<LiquidGlassConfig>): void; destroy(): void } {
  let currentConfig: Partial<LiquidGlassConfig> | undefined = config;
  let resizeObserver: ResizeObserver | null = null;
  let unsubSharedResize: (() => void) | null = null;
  let cancelPendingBake: (() => void) | null = null;
  let rebuildHandle = 0;
  let attachedKey: string | null = null;
  let targetKey: string | null = null;
  let destroyed = false;

  if (!isSupported()) {
    return {
      update() {},
      destroy() {},
    };
  }

  function releasePending(): void {
    if (cancelPendingBake) {
      cancelPendingBake();
      cancelPendingBake = null;
    }
  }

  function releaseAttachedFilter(): void {
    if (!attachedKey) {
      return;
    }
    const key = attachedKey;
    attachedKey = null;
    const entry = filters.get(key);
    if (entry && --entry.refs <= 0) {
      filters.delete(key);
      entry.node.remove();
    }
  }

  function rebuild(): void {
    if (destroyed || !node.isConnected) {
      return;
    }
    if (shouldSkipSvgDisplacement(node, currentConfig)) {
      targetKey = null;
      releasePending();
      releaseAttachedFilter();
      node.style.backdropFilter = "";
      return;
    }
    const rawW = Math.round(node.offsetWidth);
    const rawH = Math.round(node.offsetHeight);
    if (rawW < 2 || rawH < 2) {
      return;
    }
    const computedRadius = getComputedStyle(node).borderTopLeftRadius;
    const rawRadius = Math.min(resolveRadius(computedRadius, rawW, rawH), Math.min(rawW, rawH) / 2);
    const geom = quantizeGlassGeometry(rawW, rawH, rawRadius);
    const cfg: LiquidGlassConfig = { ...GLASS_PRESET, ...(currentConfig ?? {}) };
    const key = buildGlassCacheKey(geom, cfg);

    if (key === targetKey && (key === attachedKey || cancelPendingBake !== null)) {
      return;
    }

    targetKey = key;
    releasePending();

    cancelPendingBake = requestFilterAsync(key, geom, cfg, (entry) => {
      cancelPendingBake = null;
      if (destroyed || !node.isConnected || targetKey !== key) {
        return;
      }
      if (!entry) {
        return;
      }
      if (attachedKey && attachedKey !== key) {
        releaseAttachedFilter();
      }
      if (attachedKey !== key) {
        entry.refs += 1;
        attachedKey = key;
      }
      node.style.backdropFilter = `url(#${entry.id})`;
    });
  }

  function scheduleRebuild(): void {
    if (destroyed) {
      return;
    }
    cancelAnimationFrame(rebuildHandle);
    rebuildHandle = requestAnimationFrame(rebuild);
  }

  resizeObserver = new ResizeObserver(scheduleRebuild);
  resizeObserver.observe(node);
  unsubSharedResize = subscribeSharedWindowResize(scheduleRebuild);
  scheduleRebuild();

  return {
    update(next?: Partial<LiquidGlassConfig>): void {
      currentConfig = next;
      scheduleRebuild();
    },
    destroy(): void {
      destroyed = true;
      targetKey = null;
      resizeObserver?.disconnect();
      unsubSharedResize?.();
      unsubSharedResize = null;
      cancelAnimationFrame(rebuildHandle);
      releasePending();
      releaseAttachedFilter();
      node.style.backdropFilter = "";
    },
  };
}

/**
 * Tracks pointer coordinates inside an element and writes `--mx` / `--my` px
 * custom properties for `.nk-spotlight` radial specular hover sheen.
 * No-op on touch pointers or when reduced motion is preferred.
 */
export function spotlight(node: HTMLElement): { destroy(): void } {
  if (typeof window === "undefined") {
    return { destroy() {} };
  }
  const prefersReduced = (() => {
    try {
      return window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
    } catch {
      return false;
    }
  })();

  if (prefersReduced) {
    return { destroy() {} };
  }

  let raf = 0;
  let lastX = 0;
  let lastY = 0;

  const commit = (): void => {
    raf = 0;
    const rect = node.getBoundingClientRect();
    node.style.setProperty("--mx", `${Math.round(lastX - rect.left)}px`);
    node.style.setProperty("--my", `${Math.round(lastY - rect.top)}px`);
  };

  const onPointerMove = (event: PointerEvent): void => {
    if (event.pointerType === "touch") {
      return;
    }
    lastX = event.clientX;
    lastY = event.clientY;
    if (!raf) {
      raf = requestAnimationFrame(commit);
    }
  };

  const onPointerLeave = (): void => {
    if (raf) {
      cancelAnimationFrame(raf);
      raf = 0;
    }
    node.style.removeProperty("--mx");
    node.style.removeProperty("--my");
  };

  node.addEventListener("pointermove", onPointerMove, { passive: true });
  node.addEventListener("pointerleave", onPointerLeave, { passive: true });

  return {
    destroy(): void {
      if (raf) {
        cancelAnimationFrame(raf);
      }
      node.removeEventListener("pointermove", onPointerMove);
      node.removeEventListener("pointerleave", onPointerLeave);
    },
  };
}

export const pointerSpotlight = spotlight;

/** Resolve a computed border-radius (px or %) to CSS pixels. */
function resolveRadius(computed: string, w: number, h: number): number {
  const value = parseFloat(computed) || 0;
  return computed.trim().endsWith("%") ? (value / 100) * Math.min(w, h) : value;
}
