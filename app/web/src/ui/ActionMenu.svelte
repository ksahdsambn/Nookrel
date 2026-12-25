<script lang="ts" module>
  import type { IconName } from "./Icon.svelte";

  export interface ActionMenuItem {
    id: string;
    label: string;
    icon?: IconName;
    danger?: boolean;
    disabled?: boolean;
    active?: boolean;
    hint?: string;
    testid?: string;
    dividerBefore?: boolean;
    onSelect: () => void;
  }
</script>

<script lang="ts">
  import { onDestroy, tick, type Snippet } from "svelte";
  import type { Translator } from "../contracts/types";
  import Icon from "./Icon.svelte";

  let {
    items,
    label = undefined,
    t = undefined,
    triggerText = "",
    triggerIcon = "more-horizontal",
    align = "right",
    testid = undefined,
    menuTestid = undefined,
    compact = false,
    disabled = false,
    children = undefined,
  }: {
    items: ActionMenuItem[];
    label?: string;
    t?: Translator;
    triggerText?: string;
    triggerIcon?: IconName;
    align?: "left" | "right";
    testid?: string;
    menuTestid?: string;
    compact?: boolean;
    disabled?: boolean;
    children?: Snippet<[{ close: () => void }]>;
  } = $props();

  let open = $state(false);
  let rootEl = $state<HTMLDivElement | null>(null);
  let triggerEl = $state<HTMLButtonElement | null>(null);
  let menuEl = $state<HTMLDivElement | null>(null);

  function isEnglishDocument(): boolean {
    if (typeof document === "undefined") return false;
    return (document.documentElement.lang || "").toLowerCase().startsWith("en");
  }

  const resolvedLabel = $derived.by(() => {
    const explicit = label?.trim();
    if (explicit) return explicit;
    if (t) {
      const translated = t("ui.menu.more_actions");
      if (translated && translated !== "ui.menu.more_actions") return translated;
    }
    return isEnglishDocument() ? "More actions" : "更多操作";
  });

  function getEnabledMenuItems(): HTMLButtonElement[] {
    if (!menuEl) return [];
    return Array.from(
      menuEl.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'),
    );
  }

  function focusMenuItem(target: "first" | "last" | number): void {
    const enabled = getEnabledMenuItems();
    if (enabled.length === 0) return;
    let idx = 0;
    if (target === "last") {
      idx = enabled.length - 1;
    } else if (typeof target === "number") {
      idx = ((target % enabled.length) + enabled.length) % enabled.length;
    }
    enabled[idx]?.focus();
  }

  function openMenu(initialFocus: "first" | "last" | "none"): void {
    if (disabled) return;
    open = true;
    bindWindowListeners();
    if (initialFocus !== "none") {
      void tick().then(() => {
        if (!open) return;
        focusMenuItem(initialFocus);
      });
    }
  }

  function close(restoreFocus = false): void {
    if (!open) return;
    open = false;
    unbindWindowListeners();
    if (restoreFocus) {
      triggerEl?.focus();
    }
  }

  function onWindowPointerDown(ev: PointerEvent): void {
    const target = ev.target as Node | null;
    if (rootEl && target && !rootEl.contains(target)) {
      close(false);
    }
  }

  function isTextEditingTarget(target: EventTarget | null): boolean {
    if (!(target instanceof HTMLElement)) return false;
    const tag = target.tagName;
    return (
      tag === "INPUT" ||
      tag === "TEXTAREA" ||
      tag === "SELECT" ||
      target.isContentEditable
    );
  }

  function onWindowKeyDown(ev: KeyboardEvent): void {
    if (!open) return;
    if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      close(true);
      return;
    }
    if (ev.key === "Tab") {
      close(false);
      return;
    }
    if (isTextEditingTarget(ev.target)) {
      return;
    }
    if (
      ev.key === "ArrowDown" ||
      ev.key === "ArrowUp" ||
      ev.key === "Home" ||
      ev.key === "End"
    ) {
      const enabled = getEnabledMenuItems();
      if (enabled.length === 0) return;
      ev.preventDefault();
      ev.stopPropagation();
      const activeIdx = enabled.indexOf(document.activeElement as HTMLButtonElement);
      if (ev.key === "Home") {
        focusMenuItem(0);
      } else if (ev.key === "End") {
        focusMenuItem(enabled.length - 1);
      } else if (ev.key === "ArrowDown") {
        focusMenuItem(activeIdx < 0 ? 0 : activeIdx + 1);
      } else if (ev.key === "ArrowUp") {
        focusMenuItem(activeIdx <= 0 ? enabled.length - 1 : activeIdx - 1);
      }
    }
  }

  function bindWindowListeners(): void {
    if (typeof window === "undefined") return;
    window.addEventListener("pointerdown", onWindowPointerDown, true);
    window.addEventListener("keydown", onWindowKeyDown, true);
  }

  function unbindWindowListeners(): void {
    if (typeof window === "undefined") return;
    window.removeEventListener("pointerdown", onWindowPointerDown, true);
    window.removeEventListener("keydown", onWindowKeyDown, true);
  }

  function handleTriggerClick(ev: MouseEvent): void {
    ev.stopPropagation();
    if (disabled) return;
    if (open) {
      close(false);
    } else {
      // ev.detail === 0 indicates keyboard activation (Enter / Space) -> focus first menu item!
      openMenu(ev.detail === 0 ? "first" : "none");
    }
  }

  function handleTriggerKeyDown(ev: KeyboardEvent): void {
    if (disabled) return;
    if (ev.key === "ArrowDown") {
      ev.preventDefault();
      ev.stopPropagation();
      if (!open) {
        openMenu("first");
      } else {
        focusMenuItem(0);
      }
    } else if (ev.key === "ArrowUp") {
      ev.preventDefault();
      ev.stopPropagation();
      if (!open) {
        openMenu("last");
      } else {
        focusMenuItem("last");
      }
    } else if ((ev.key === "Enter" || ev.key === " ") && !open) {
      ev.preventDefault();
      ev.stopPropagation();
      openMenu("first");
    }
  }

  function handleSelect(item: ActionMenuItem, ev: MouseEvent): void {
    ev.stopPropagation();
    if (item.disabled) return;
    close(false);
    item.onSelect();
  }

  onDestroy(() => {
    unbindWindowListeners();
  });
</script>

<div class="nk-action-menu" bind:this={rootEl}>
  <button
    bind:this={triggerEl}
    type="button"
    class={triggerText
      ? `nk-btn-ghost nk-am-trigger-text ${compact ? "is-compact" : ""} ${open ? "is-open" : ""}`
      : `nk-icon-btn ${compact ? "nk-icon-btn--sm" : ""} ${open ? "is-open" : ""}`}
    aria-haspopup="menu"
    aria-expanded={open}
    aria-label={resolvedLabel}
    title={resolvedLabel}
    {disabled}
    data-testid={testid}
    onclick={handleTriggerClick}
    onkeydown={handleTriggerKeyDown}
  >
    <Icon name={triggerIcon} size={compact ? 15 : 16} />
    {#if triggerText}
      <span>{triggerText}</span>
      <Icon name="chevron-down" size={13} class="nk-am-caret" />
    {/if}
  </button>

  {#if open}
    <div
      class={`nk-am-dropdown liquid-glass-menu nk-popover-card nk-materialize ${align === "left" ? "is-left" : "is-right"}`}
      data-testid={menuTestid}
    >
      <div bind:this={menuEl} class="nk-am-items" role="menu" aria-label={resolvedLabel}>
        {#each items as item (item.id)}
          {#if item.dividerBefore}
            <div class="nk-am-divider" role="separator"></div>
          {/if}
          <button
            type="button"
            role="menuitem"
            class={`nk-am-item ${item.danger ? "is-danger" : ""} ${item.active ? "is-active" : ""}`}
            disabled={item.disabled}
            data-testid={item.testid}
            onclick={(e) => handleSelect(item, e)}
          >
            {#if item.icon}
              <Icon name={item.icon} size={15} class="nk-am-item-icon" />
            {/if}
            <span class="nk-am-item-label">{item.label}</span>
            {#if item.hint}
              <span class="nk-am-item-hint">{item.hint}</span>
            {:else if item.active}
              <Icon name="check" size={14} class="nk-am-check" />
            {/if}
          </button>
        {/each}
      </div>

      {#if children}
        <div class="nk-am-divider"></div>
        <div class="nk-am-extra">
          {@render children({ close: () => close(false) })}
        </div>
      {/if}
    </div>
  {/if}
</div>

<style>
  .nk-action-menu {
    position: relative;
    display: inline-flex;
    align-items: center;
  }

  .nk-am-trigger-text.is-compact {
    padding: 0.28rem 0.55rem;
    font-size: 0.82rem;
  }

  .nk-action-menu :global(.is-open) {
    background: var(--nk-surface-hover);
    color: var(--nk-text);
  }

  .nk-action-menu :global(.nk-am-caret) {
    opacity: 0.65;
  }

  .nk-am-dropdown {
    position: absolute;
    top: calc(100% + 0.35rem);
    z-index: 70;
    min-width: 11.5rem;
    max-width: 17.5rem;
    max-height: min(72vh, 26rem);
    overflow-y: auto;
    padding: 0.32rem;
    display: flex;
    flex-direction: column;
  }

  .nk-am-items {
    display: flex;
    flex-direction: column;
    gap: 0.08rem;
  }

  .nk-am-dropdown.is-right {
    right: 0;
  }

  .nk-am-dropdown.is-left {
    left: 0;
  }

  .nk-am-divider {
    height: 1px;
    background: var(--nk-hairline, var(--nk-divider));
    margin: 0.28rem 0.2rem;
  }

  .nk-am-item {
    font: inherit;
    width: 100%;
    display: flex;
    align-items: center;
    gap: 0.55rem;
    padding: 0.46rem 0.6rem;
    border: none;
    border-radius: 0.5rem;
    background: transparent;
    color: var(--nk-text);
    font-size: 0.86rem;
    font-weight: 450;
    line-height: 1.3;
    text-align: left;
    cursor: pointer;
    transition: background 120ms ease, color 120ms ease;
  }

  .nk-am-item:hover:not(:disabled),
  .nk-am-item:focus-visible:not(:disabled) {
    background: var(--nk-surface-hover);
  }

  .nk-am-item:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .nk-am-item.is-active {
    color: var(--nk-accent);
    font-weight: 550;
  }

  .nk-am-item.is-danger {
    color: var(--nk-danger);
  }

  .nk-am-item.is-danger:hover:not(:disabled),
  .nk-am-item.is-danger:focus-visible:not(:disabled) {
    background: var(--nk-danger-bg);
  }

  .nk-am-item :global(.nk-am-item-icon) {
    color: var(--nk-text-muted);
    flex-shrink: 0;
  }

  .nk-am-item.is-active :global(.nk-am-item-icon),
  .nk-am-item :global(.nk-am-check) {
    color: var(--nk-accent);
  }

  .nk-am-item.is-danger :global(.nk-am-item-icon) {
    color: var(--nk-danger);
  }

  .nk-am-item-label {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .nk-am-item-hint {
    font-size: 0.74rem;
    color: var(--nk-text-muted);
    flex-shrink: 0;
  }

  .nk-am-extra {
    padding: 0.35rem 0.5rem;
    font-size: 0.8rem;
    color: var(--nk-text-muted);
  }
</style>
