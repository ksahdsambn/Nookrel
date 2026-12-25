<script lang="ts">
  import { onDestroy, tick, type Snippet } from "svelte";
  import type { Translator } from "../contracts/types";
  import Icon from "./Icon.svelte";
  import { liquidGlass } from "./liquidGlass";

  let {
    open = $bindable(false),
    title,
    subtitle = "",
    width = "28rem",
    testid = undefined,
    closeLabel = undefined,
    t = undefined,
    headerActions = undefined,
    children,
    onClose = undefined,
  }: {
    open?: boolean;
    title: string;
    subtitle?: string;
    width?: string;
    testid?: string;
    closeLabel?: string;
    t?: Translator;
    headerActions?: Snippet;
    children: Snippet;
    onClose?: () => void;
  } = $props();

  const uid = $props.id();
  const headingId = `nk-drawer-title-${uid}`;

  let panelEl = $state<HTMLDivElement | null>(null);
  let bodyEl = $state<HTMLDivElement | null>(null);
  let closeBtnEl = $state<HTMLButtonElement | null>(null);
  let previousFocusedEl: HTMLElement | null = null;
  let wasOpen = false;

  function isEnglishDocument(): boolean {
    if (typeof document === "undefined") return false;
    return (document.documentElement.lang || "").toLowerCase().startsWith("en");
  }

  const resolvedCloseLabel = $derived.by(() => {
    const explicit = closeLabel?.trim();
    if (explicit) return explicit;
    if (t) {
      const translated = t("ui.drawer.close");
      if (translated && translated !== "ui.drawer.close") return translated;
    }
    return isEnglishDocument() ? "Close" : "关闭";
  });

  const FOCUSABLE_SELECTOR =
    'a[href], button:not(:disabled), input:not(:disabled):not([type="hidden"]), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

  function getFocusableWithin(container: HTMLElement | null): HTMLElement[] {
    if (!container) return [];
    const nodes = Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR));
    return nodes.filter(
      (el) => !el.hasAttribute("hidden") && el.getAttribute("aria-hidden") !== "true",
    );
  }

  function isTopmostModal(): boolean {
    if (typeof document === "undefined" || !panelEl) return true;
    const modals = document.querySelectorAll('[role="dialog"][aria-modal="true"]');
    const topModal = modals[modals.length - 1];
    return !topModal || topModal === panelEl;
  }

  function restorePreviousFocus(): void {
    const target = previousFocusedEl;
    previousFocusedEl = null;
    if (target && target.isConnected) {
      queueMicrotask(() => {
        if (target.isConnected) {
          target.focus({ preventScroll: true });
        }
      });
    }
  }

  function close(): void {
    if (!open) return;
    open = false;
    onClose?.();
  }

  function onWindowKeyDown(ev: KeyboardEvent): void {
    if (!open || !isTopmostModal()) return;
    if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      close();
      return;
    }
    if (ev.key === "Tab" && panelEl) {
      const focusables = getFocusableWithin(panelEl);
      if (focusables.length === 0) {
        ev.preventDefault();
        panelEl.focus({ preventScroll: true });
        return;
      }
      const first = focusables[0]!;
      const last = focusables[focusables.length - 1]!;
      const active = document.activeElement as HTMLElement | null;
      if (ev.shiftKey) {
        if (!active || active === first || !panelEl.contains(active)) {
          ev.preventDefault();
          last.focus();
        }
      } else if (!active || active === last || !panelEl.contains(active)) {
        ev.preventDefault();
        first.focus();
      }
    }
  }

  $effect(() => {
    if (typeof window === "undefined") return;
    if (open) {
      if (!wasOpen) {
        wasOpen = true;
        previousFocusedEl =
          document.activeElement instanceof HTMLElement ? document.activeElement : null;
        void tick().then(() => {
          if (!open || !panelEl) return;
          if (panelEl.contains(document.activeElement)) return;
          const bodyTargets = getFocusableWithin(bodyEl);
          const initial = bodyTargets[0] ?? closeBtnEl ?? panelEl;
          initial.focus({ preventScroll: true });
        });
      }
      window.addEventListener("keydown", onWindowKeyDown, true);
    } else if (wasOpen) {
      wasOpen = false;
      restorePreviousFocus();
    }
    return () => {
      window.removeEventListener("keydown", onWindowKeyDown, true);
    };
  });

  onDestroy(() => {
    if (typeof window !== "undefined") {
      window.removeEventListener("keydown", onWindowKeyDown, true);
    }
    if (wasOpen) {
      wasOpen = false;
      restorePreviousFocus();
    }
  });
</script>

{#if open}
  <div
    class="liquid-glass-scrim nk-drawer-scrim"
    role="presentation"
    onclick={(ev) => {
      if (ev.target === ev.currentTarget) close();
    }}
  >
    <div
      bind:this={panelEl}
      class="liquid-glass liquid-glass--modal nk-drawer-panel"
      style={`--nk-drawer-width: ${width};`}
      use:liquidGlass
      role="dialog"
      aria-modal="true"
      aria-labelledby={headingId}
      tabindex="-1"
      data-testid={testid}
    >
      <header class="nk-drawer-head">
        <div class="nk-drawer-titles">
          <h2 id={headingId} class="nk-drawer-title">{title}</h2>
          {#if subtitle}
            <p class="nk-drawer-subtitle">{subtitle}</p>
          {/if}
        </div>
        <div class="nk-drawer-head-actions">
          {#if headerActions}
            {@render headerActions()}
          {/if}
          <button
            bind:this={closeBtnEl}
            type="button"
            class="nk-icon-btn nk-icon-btn--sm"
            aria-label={resolvedCloseLabel}
            title={resolvedCloseLabel}
            onclick={close}
          >
            <Icon name="close" size={16} />
          </button>
        </div>
      </header>
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div bind:this={bodyEl} class="nk-drawer-body" role="region" aria-label={title} tabindex="0">
        {@render children()}
      </div>
    </div>
  </div>
{/if}

<style>
  .nk-drawer-scrim {
    position: fixed;
    inset: 0;
    z-index: 85;
    display: flex;
    align-items: stretch;
    justify-content: flex-end;
    padding: 4.5rem 0.75rem 0.75rem 0;
    animation: nk-drawer-fade 180ms ease-out;
  }

  .nk-drawer-panel {
    width: min(100vw - 1rem, var(--nk-drawer-width, 28rem));
    height: 100%;
    color: var(--nk-text);
    border-radius: var(--glass-radius-lg, 22px);
    box-shadow:
      var(--nk-shadow-drawer, -14px 0 44px rgba(0, 0, 0, 0.42)),
      inset 0 1px 0 var(--glass-rim-top),
      inset 0 0 0 1px var(--glass-rim-hairline);
    display: flex;
    flex-direction: column;
    min-width: 0;
    overflow: visible;
    animation: nk-drawer-slide 240ms var(--ease-spring, cubic-bezier(0.22, 1, 0.36, 1));
  }

  .nk-drawer-panel:focus {
    outline: none;
  }

  .nk-drawer-head {
    position: relative;
    z-index: 2;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0.95rem 1.2rem;
    border-bottom: 1px solid var(--nk-hairline, var(--nk-divider));
    flex-shrink: 0;
  }

  .nk-drawer-titles {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 0.12rem;
  }

  .nk-drawer-title {
    margin: 0;
    font-size: 1.02rem;
    font-weight: 650;
    letter-spacing: -0.015em;
    line-height: 1.3;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-drawer-subtitle {
    margin: 0;
    font-size: 0.8rem;
    color: var(--nk-text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-drawer-head-actions {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    flex-shrink: 0;
  }

  .nk-drawer-body {
    flex: 1 1 auto;
    overflow-y: auto;
    padding: 1rem 1.2rem 1.5rem;
    min-width: 0;
  }

  @keyframes nk-drawer-fade {
    from {
      opacity: 0;
    }
    to {
      opacity: 1;
    }
  }

  @keyframes nk-drawer-slide {
    from {
      transform: translate3d(28px, 0, 0);
      opacity: 0.5;
    }
    to {
      transform: none;
      opacity: 1;
    }
  }

  @media (max-width: 640px) {
    .nk-drawer-scrim {
      padding: 0;
    }

    .nk-drawer-panel {
      width: 100vw;
      border-radius: 0;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .nk-drawer-scrim,
    .nk-drawer-panel {
      animation: none;
    }
  }
</style>
