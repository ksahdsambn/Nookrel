import { afterEach, describe, expect, it, vi } from "vitest";
import {
  buildGlassCacheKey,
  computeDisplacementPixels,
  getSharedResizeSubscriberCount,
  GLASS_PRESET,
  quantizeGlassGeometry,
  shouldSkipSvgDisplacement,
  subscribeSharedWindowResize,
} from "./liquidGlass";

describe("Liquid Glass element-local refraction, quantization, shared resize & topbar legibility", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("quantizes element dimensions & corner radii without any viewport pageW/pageH dependency", () => {
    const g1 = quantizeGlassGeometry(398, 239, 16);
    const g2 = quantizeGlassGeometry(402, 241, 16);
    expect(g1).toEqual({ w: 400, h: 240, radius: 16 });
    expect(g2).toEqual({ w: 400, h: 240, radius: 16 });

    const key1 = buildGlassCacheKey(g1, GLASS_PRESET);
    const key2 = buildGlassCacheKey(g2, GLASS_PRESET);
    expect(key1).toBe(key2);

    // Small circular pill button preserves 2px precision
    const pill = quantizeGlassGeometry(36, 36, 999);
    expect(pill).toEqual({ w: 36, h: 36, radius: 18 });
  });

  it("computes isotropic element-local displacement RGBA pixels with neutral interior", () => {
    const out = computeDisplacementPixels(160, 120, 16, GLASS_PRESET);
    expect(out.bw).toBe(320);
    expect(out.bh).toBe(240);
    expect(out.scale).toBeGreaterThan(1);
    expect(out.rgba.length).toBe(320 * 240 * 4);

    // Center pixel has zero displacement -> neutral 128 R/G/B and opaque 255 A
    const centerIdx = (120 * 320 + 160) * 4;
    expect(out.rgba[centerIdx]).toBe(128);
    expect(out.rgba[centerIdx + 1]).toBe(128);
    expect(out.rgba[centerIdx + 2]).toBe(128);
    expect(out.rgba[centerIdx + 3]).toBe(255);
  });

  it("skips low-blur SVG displacement override on sticky headers and modals unless blurRadius is explicit", () => {
    const makeClassList = (...classes: string[]) => ({
      contains: (c: string) => classes.includes(c),
    });

    expect(
      shouldSkipSvgDisplacement({ classList: makeClassList("liquid-glass", "nk-pill-header") as DOMTokenList }),
    ).toBe(true);
    expect(
      shouldSkipSvgDisplacement({ classList: makeClassList("liquid-glass", "nk-guest-header") as DOMTokenList }),
    ).toBe(true);
    expect(
      shouldSkipSvgDisplacement({ classList: makeClassList("liquid-glass", "liquid-glass--topbar") as DOMTokenList }),
    ).toBe(true);
    expect(
      shouldSkipSvgDisplacement({ classList: makeClassList("liquid-glass", "liquid-glass--modal") as DOMTokenList }),
    ).toBe(true);
    expect(
      shouldSkipSvgDisplacement(
        { classList: makeClassList("liquid-glass", "nk-pill-header") as DOMTokenList },
        { blurRadius: 8 },
      ),
    ).toBe(false);
    expect(
      shouldSkipSvgDisplacement({ classList: makeClassList("liquid-glass", "nk-card") as DOMTokenList }),
    ).toBe(false);
  });

  it("shares a single global window resize listener across arbitrarily many subscribers", () => {
    vi.useFakeTimers();
    const addListener = vi.fn();
    const removeListener = vi.fn();
    let registeredHandler: (() => void) | null = null;

    vi.stubGlobal("window", {
      addEventListener(type: string, fn: () => void) {
        addListener(type);
        if (type === "resize") registeredHandler = fn;
      },
      removeEventListener(type: string, fn: () => void) {
        removeListener(type);
        if (type === "resize" && registeredHandler === fn) registeredHandler = null;
      },
    });

    const cb1 = vi.fn();
    const cb2 = vi.fn();
    const cb3 = vi.fn();
    const u1 = subscribeSharedWindowResize(cb1);
    const u2 = subscribeSharedWindowResize(cb2);
    const u3 = subscribeSharedWindowResize(cb3);

    expect(getSharedResizeSubscriberCount()).toBe(3);
    expect(addListener).toHaveBeenCalledTimes(1);

    registeredHandler!();
    vi.advanceTimersByTime(185);
    expect(cb1).toHaveBeenCalledTimes(1);
    expect(cb2).toHaveBeenCalledTimes(1);
    expect(cb3).toHaveBeenCalledTimes(1);

    u1();
    u2();
    expect(removeListener).toHaveBeenCalledTimes(0);
    u3();
    expect(getSharedResizeSubscriberCount()).toBe(0);
    expect(removeListener).toHaveBeenCalledTimes(1);
  });
});
