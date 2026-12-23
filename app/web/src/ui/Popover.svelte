<script lang="ts">
  import { onDestroy, type Snippet } from "svelte";

  let {
    open = $bindable(false),
    align = "left",
    width = "20rem",
    label = "",
    testid = undefined,
    onClose = undefined,
    trigger,
    children,
  }: {
    open?: boolean;
    align?: "left" | "right";
    width?: string;
    label?: string;
    testid?: string;
    onClose?: () => void;
    trigger: Snippet<[{ toggle: () => void; open: boolean }]>;
    children: Snippet<[{ close: () => void }]>;
  } = $props();

  let rootEl = $state<HTMLDivElement | null>(null);

  function close(): void {
    if (!open) return;
    open = false;
    onClose?.();
  }

  function toggle(): void {
    if (open) {
      close();
    } else {
      open = true;
    }
  }

  function onWindowPointerDown(ev: PointerEvent): void {
    if (!open) return;
    const target = ev.target as Node | null;
    if (rootEl && target && !rootEl.contains(target)) {
      close();
    }
  }

  function onWindowKeyDown(ev: KeyboardEvent): void {
    if (!open) return;
    if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      close();
    }
  }

  $effect(() => {
    if (typeof window === "undefined") return;
    if (open) {
      window.addEventListener("pointerdown", onWindowPointerDown, true);
      window.addEventListener("keydown", onWindowKeyDown, true);
    }
    return () => {
      window.removeEventListener("pointerdown", onWindowPointerDown, true);
      window.removeEventListener("keydown", onWindowKeyDown, true);
    };
  });

  onDestroy(() => {
    if (typeof window === "undefined") return;
    window.removeEventListener("pointerdown", onWindowPointerDown, true);
    window.removeEventListener("keydown", onWindowKeyDown, true);
  });
</script>

<div class="nk-pop-root" bind:this={rootEl}>
  {@render trigger({ toggle, open })}
  {#if open}
    <div
      class={`nk-pop-panel liquid-glass-menu nk-popover-card nk-materialize ${align === "right" ? "is-right" : "is-left"}`}
      style={`--nk-pop-width: ${width};`}
      role="dialog"
      aria-label={label || "Options"}
      data-testid={testid}
    >
      {@render children({ close })}
    </div>
  {/if}
</div>

<style>
  .nk-pop-root {
    position: relative;
    display: inline-flex;
    align-items: center;
  }

  .nk-pop-panel {
    position: absolute;
    top: calc(100% + 0.35rem);
    z-index: 68;
    width: min(92vw, var(--nk-pop-width, 20rem));
    max-height: min(76vh, 32rem);
    overflow-y: auto;
    padding: 0.85rem 0.95rem;
  }

  .nk-pop-panel.is-left {
    left: 0;
  }

  .nk-pop-panel.is-right {
    right: 0;
  }
</style>
