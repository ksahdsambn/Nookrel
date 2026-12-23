/*!
 * Liquid Glass — refraction Svelte 5 action.
 *
 * The refraction field is a port of the fragment shader in liquid-glass-js
 * (https://github.com/dashersw/liquid-glass-js) — Copyright (c) 2025 Armagan
 * Amcalar, MIT. Permission is hereby granted, free of charge, to any person
 * obtaining a copy of that software to deal in it without restriction,
 * provided this notice travels with it; it is provided "as is", without
 * warranty of any kind. Keep this header on any copy or port.
 *
 * The port targets an SVG displacement filter fed by a live backdrop instead
 * of the library's html2canvas page snapshot.
 *
 * Pair with the `.liquid-glass` class from ../styles/liquid-glass.css:
 *   <div class="liquid-glass" use:liquidGlass>…</div>
 */

/**
 * Mirrors the shader uniforms of liquid-glass-js (dashersw/liquid-glass-js);
 * names match its control panel. Distances are exponential-falloff rates per
 * pixel from the shape edge; intensities are in page-texture fraction units.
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

/** Hand-tuned preset; the tint lives in CSS (--glass-tint-*). */
const GLASS_PRESET: LiquidGlassConfig = {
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

/**
 * Render the displacement map at 2x the element's CSS size. The rim refraction
 * lives in a 1-2px band; a 1x map lets the browser resample it into a wide
 * smear. Supersampling gives feImage enough source detail to keep the edge
 * lens crisp.
 */
const SUPERSAMPLE = 2;

/**
 * Cap the baked map's longest (supersampled) edge. Refraction is edge-local, so
 * a tall column doesn't need a full 2x map through its neutral middle; this
 * keeps the per-pixel bake and the data-URL size bounded for big surfaces.
 */
const MAX_MAP_EDGE = 1400;

/**
 * feGaussianBlur stdDeviation per unit of the config's blurRadius. The library
 * blurs in a 13-tap page-texture kernel that doesn't map 1:1 to an SVG
 * gaussian; this factor was fit so blurRadius 2 matches its frosting.
 */
const BLUR_STD_PER_RADIUS = 0.35;

interface FilterEntry {
  id: string;
  node: SVGFilterElement;
  refs: number;
}

const filters = new Map<string, FilterEntry>();
let defsSvg: SVGSVGElement | null = null;
let nextId = 0;

/**
 * Backdrop-filters referencing SVG filters are Chromium-only. Feature queries
 * can't tell (Safari parses but paints nothing), so gate on engine.
 */
function isSupported(): boolean {
  if (typeof window === "undefined" || typeof navigator === "undefined" || typeof document === "undefined") {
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

/** Same-size cards (the common case in a list) share one filter. */
function acquireFilter(
  key: string,
  w: number,
  h: number,
  radius: number,
  pageW: number,
  pageH: number,
  cfg: LiquidGlassConfig,
): FilterEntry | null {
  let entry = filters.get(key);
  // Reuse only if the cached node is still in the live document — if the shared
  // defs <svg> was ever detached, its `url(#id)` no longer resolves.
  if (entry && entry.node.isConnected) {
    entry.refs++;
    return entry;
  }
  if (entry) {
    filters.delete(key);
  }
  const baked = buildDisplacementMap(w, h, radius, pageW, pageH, cfg);
  if (!baked) {
    return null;
  }
  const { mapUrl, scale } = baked;
  const id = `liquid-glass-${nextId++}`;

  const svgNs = "http://www.w3.org/2000/svg";
  const filter = document.createElementNS(svgNs, "filter");
  filter.setAttribute("id", id);
  // Edge pixels sample the backdrop up to `maxAbs` (= scale/2) away, plus the
  // blur spread; the region must extend past the box by at least that or the
  // refraction clips to transparent at the corners.
  const marginPx = scale / 2 + 3 * cfg.blurRadius * BLUR_STD_PER_RADIUS;
  const mx = (marginPx / w) * 100;
  const my = (marginPx / h) * 100;
  filter.setAttribute("x", `${-mx}%`);
  filter.setAttribute("y", `${-my}%`);
  filter.setAttribute("width", `${100 + 2 * mx}%`);
  filter.setAttribute("height", `${100 + 2 * my}%`);
  filter.setAttribute("color-interpolation-filters", "sRGB");
  filter.dataset["key"] = key;

  const feImage = document.createElementNS(svgNs, "feImage");
  feImage.setAttribute("href", mapUrl);
  feImage.setAttribute("x", "0");
  feImage.setAttribute("y", "0");
  feImage.setAttribute("width", String(w));
  feImage.setAttribute("height", String(h));
  feImage.setAttribute("preserveAspectRatio", "none");
  feImage.setAttribute("result", "map");

  const feDisplacement = document.createElementNS(svgNs, "feDisplacementMap");
  feDisplacement.setAttribute("in", "SourceGraphic");
  feDisplacement.setAttribute("in2", "map");
  feDisplacement.setAttribute("scale", String(scale));
  feDisplacement.setAttribute("xChannelSelector", "R");
  feDisplacement.setAttribute("yChannelSelector", "G");
  feDisplacement.setAttribute("result", "displaced");

  // Frosting on the refracted sample (see BLUR_STD_PER_RADIUS).
  const feBlur = document.createElementNS(svgNs, "feGaussianBlur");
  feBlur.setAttribute("in", "displaced");
  feBlur.setAttribute("stdDeviation", String(cfg.blurRadius * BLUR_STD_PER_RADIUS));

  filter.append(feImage, feDisplacement, feBlur);
  const defs = ensureDefs().querySelector("defs");
  if (!defs) {
    return null;
  }
  defs.appendChild(filter);

  entry = { id, node: filter, refs: 1 };
  filters.set(key, entry);
  return entry;
}

/**
 * Svelte 5 action attaching a live SVG displacement refraction filter to a
 * `.liquid-glass` element.
 */
export function liquidGlass(
  node: HTMLElement,
  config?: Partial<LiquidGlassConfig>,
): { update(next?: Partial<LiquidGlassConfig>): void; destroy(): void } {
  let currentConfig: Partial<LiquidGlassConfig> | undefined = config;
  let resizeObserver: ResizeObserver | null = null;
  let resizeDebounce: ReturnType<typeof setTimeout> | undefined;
  let rebuildHandle = 0;
  let currentKey: string | null = null;
  let destroyed = false;

  const supported = isSupported();
  if (!supported) {
    return {
      update() {},
      destroy() {},
    };
  }

  function releaseCurrentFilter(): void {
    if (!currentKey) {
      return;
    }
    const key = currentKey;
    currentKey = null;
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
    // Modals use heavy CSS frosting (`blur(28px) saturate(165%)`) for crisp
    // body legibility without background text bleeding through a sharp SVG
    // filter (default `stdDeviation = 0.7`). Skip inline SVG override unless
    // the caller explicitly opts in by providing `blurRadius`.
    if (
      node.classList.contains("liquid-glass--modal") &&
      currentConfig?.blurRadius === undefined
    ) {
      releaseCurrentFilter();
      node.style.backdropFilter = "";
      return;
    }
    const w = Math.round(node.offsetWidth);
    const h = Math.round(node.offsetHeight);
    if (w < 2 || h < 2) {
      return;
    }
    const computedRadius = getComputedStyle(node).borderTopLeftRadius;
    const radius = Math.min(resolveRadius(computedRadius, w, h), Math.min(w, h) / 2);
    const pageW = window.innerWidth;
    const pageH = window.innerHeight;
    const cfg: LiquidGlassConfig = { ...GLASS_PRESET, ...(currentConfig ?? {}) };

    const key = [w, h, radius, pageW, pageH, JSON.stringify(cfg)].join("|");
    if (key === currentKey) {
      return;
    }
    releaseCurrentFilter();
    const entry = acquireFilter(key, w, h, radius, pageW, pageH, cfg);
    if (!entry) {
      return;
    }
    currentKey = key;
    node.style.backdropFilter = `url(#${entry.id})`;
  }

  function scheduleRebuild(): void {
    if (destroyed) {
      return;
    }
    cancelAnimationFrame(rebuildHandle);
    rebuildHandle = requestAnimationFrame(rebuild);
  }

  const onWindowResize = (): void => {
    clearTimeout(resizeDebounce);
    resizeDebounce = setTimeout(scheduleRebuild, 180);
  };

  resizeObserver = new ResizeObserver(scheduleRebuild);
  resizeObserver.observe(node);
  window.addEventListener("resize", onWindowResize, { passive: true });
  scheduleRebuild();

  return {
    update(next?: Partial<LiquidGlassConfig>): void {
      currentConfig = next;
      scheduleRebuild();
    },
    destroy(): void {
      destroyed = true;
      resizeObserver?.disconnect();
      window.removeEventListener("resize", onWindowResize);
      clearTimeout(resizeDebounce);
      cancelAnimationFrame(rebuildHandle);
      releaseCurrentFilter();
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

/**
 * Bake the shader's refraction field into a displacement map: R/G encode the
 * x/y sample offset around neutral 128, scaled so the extremes span the
 * feDisplacementMap `scale`.
 */
function buildDisplacementMap(
  w: number,
  h: number,
  radius: number,
  pageW: number,
  pageH: number,
  cfg: LiquidGlassConfig,
): { mapUrl: string; scale: number } | null {
  const ss = Math.max(0.25, Math.min(SUPERSAMPLE, MAX_MAP_EDGE / Math.max(w, h)));
  const bw = Math.max(1, Math.round(w * ss));
  const bh = Math.max(1, Math.round(h * ss));
  const r = radius * ss;
  const minDim = Math.min(w, h);
  const dx = new Float32Array(bw * bh);
  const dy = new Float32Array(bw * bh);
  let maxAbs = 0;

  for (let py = 0; py < bh; py++) {
    for (let px = 0; px < bw; px++) {
      const cx = (px + 0.5) / bw;
      const cy = (py + 0.5) / bh;

      // Signed distance to the rounded-rect edge (supersampled px → CSS px).
      const tx = Math.abs(px + 0.5 - bw / 2) - (bw / 2 - r);
      const ty = Math.abs(py + 0.5 - bh / 2) - (bh / 2 - r);
      const outside = Math.hypot(Math.max(tx, 0), Math.max(ty, 0));
      const inside = Math.min(Math.max(tx, ty), 0);
      const distPx = Math.max(-(outside + inside - r), 0) / ss;

      const edgeFall = Math.exp(-distPx * cfg.edgeDistance);
      const rimFall = Math.exp(-distPx * cfg.rimDistance);
      const baseFall = 1 - Math.exp(-distPx * cfg.baseDistance);
      const baseComponent = cfg.warp ? baseFall * cfg.baseIntensity : 0;
      const total = baseComponent + edgeFall * cfg.edgeIntensity + rimFall * cfg.rimIntensity;

      // The shader's rounded-rect normal is taken in texcoord space.
      let nx = cx - 0.5;
      let ny = cy - 0.5;
      const len = Math.hypot(nx, ny);
      if (len > 0) {
        nx /= len;
        ny /= len;
      }

      const cornerNorm = Math.max(Math.min(cx, 1 - cx), Math.min(cy, 1 - cy)) * minDim;
      const corner = Math.exp(-cornerNorm * 0.3) * cfg.cornerBoost;

      const ripple = Math.sin((distPx / minDim) * 25) * cfg.rippleEffect * rimFall;

      // normal * (refraction + corner boost) + perpendicular * ripple,
      // converted from page-texture fractions to pixels.
      const fx = (nx * (total + corner) - ny * ripple) * pageW;
      const fy = (ny * (total + corner) + nx * ripple) * pageH;

      const i = py * bw + px;
      dx[i] = fx;
      dy[i] = fy;
      maxAbs = Math.max(maxAbs, Math.abs(fx), Math.abs(fy));
    }
  }

  const scale = Math.max(maxAbs * 2, 1e-4);
  // Pre-subtract decode bias for neutral byte 128 so zero displacement stays put.
  const bias = scale * (128 / 255 - 0.5);
  const canvas = document.createElement("canvas");
  canvas.width = bw;
  canvas.height = bh;
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    return null;
  }
  const image = ctx.createImageData(bw, bh);
  const data = image.data;
  for (let i = 0; i < bw * bh; i++) {
    const dxi = dx[i] ?? 0;
    const dyi = dy[i] ?? 0;
    data[i * 4] = clampByte(255 * (0.5 + (dxi - bias) / scale));
    data[i * 4 + 1] = clampByte(255 * (0.5 + (dyi - bias) / scale));
    data[i * 4 + 2] = 128;
    data[i * 4 + 3] = 255;
  }
  ctx.putImageData(image, 0, 0);
  return { mapUrl: canvas.toDataURL("image/png"), scale };
}

/** Resolve a computed border-radius (px or %) to CSS pixels. */
function resolveRadius(computed: string, w: number, h: number): number {
  const value = parseFloat(computed) || 0;
  return computed.trim().endsWith("%") ? (value / 100) * Math.min(w, h) : value;
}

function clampByte(v: number): number {
  return Math.max(0, Math.min(255, Math.round(v)));
}
