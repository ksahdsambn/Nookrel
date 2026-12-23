<script lang="ts">
  import Icon, { type IconName } from "./Icon.svelte";
  import { liquidGlass } from "./liquidGlass";
  import type { UnifiedViewState } from "./requestGuard";

  type Translator = (id: string, params?: Record<string, string | number | Date>) => string;

  let {
    t,
    state,
    detail = null,
    onRetry = null,
    retrying = false,
  }: {
    t: Translator;
    state: UnifiedViewState;
    detail?: string | null;
    onRetry?: (() => void) | null;
    retrying?: boolean;
  } = $props();

  const messageKey = $derived.by(() => {
    switch (state) {
      case "loading":
        return "ui.state.loading";
      case "empty":
        return "ui.state.empty";
      case "no_match":
        return "ui.state.no_match";
      case "offline":
        return "ui.state.offline";
      case "forbidden":
        return "ui.state.forbidden";
      case "not_found":
        return "ui.state.not_found";
      case "readonly":
        return "ui.state.readonly";
      case "error":
        return "ui.state.error";
      default:
        return "";
    }
  });

  const iconName = $derived.by((): IconName => {
    switch (state) {
      case "loading":
        return "refresh";
      case "empty":
        return "folder";
      case "no_match":
        return "search";
      case "offline":
      case "error":
        return "alert";
      case "forbidden":
        return "shield";
      case "not_found":
        return "info";
      case "readonly":
        return "info";
      default:
        return "info";
    }
  });

  const isAlert = $derived(
    state === "offline" || state === "forbidden" || state === "not_found" || state === "error",
  );
</script>

{#if state !== "ready"}
  <div
    class={isAlert
      ? "nk-alert-error nk-view-state nk-view-state--alert nk-fade-slide-in"
      : "nk-sheet liquid-glass nk-view-state nk-fade-slide-in"}
    role={isAlert ? "alert" : "status"}
    data-testid={`view-state-${state}`}
    use:liquidGlass
  >
    <div class="nk-view-state__inner">
      <span class={`nk-view-state__icon ${state === "loading" ? "is-loading" : ""}`}>
        <Icon name={iconName} size={18} />
      </span>
      <div class="nk-view-state__body">
        <p class="nk-view-state__msg">{t(messageKey)}</p>
        {#if detail}
          <p class="nk-muted nk-view-state__detail">{detail}</p>
        {/if}
      </div>
    </div>
    {#if onRetry && (state === "offline" || state === "error")}
      <button
        type="button"
        class="nk-button nk-view-state__retry"
        disabled={retrying}
        data-testid="view-state-retry"
        onclick={onRetry}
      >
        <Icon name="refresh" size={14} />
        <span>{t("ui.state.retry")}</span>
      </button>
    {/if}
  </div>
{/if}

<style>
  .nk-view-state {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0.95rem 1.1rem;
  }

  .nk-view-state__inner {
    display: flex;
    align-items: center;
    gap: 0.75rem;
    min-width: 0;
    flex: 1 1 14rem;
  }

  .nk-view-state__icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 2rem;
    height: 2rem;
    border-radius: 9999px;
    background: var(--nk-surface-subtle);
    color: var(--nk-accent);
    flex-shrink: 0;
  }

  .nk-view-state--alert .nk-view-state__icon {
    background: rgba(200, 50, 50, 0.12);
    color: var(--nk-danger);
  }

  .nk-view-state__icon.is-loading :global(.nk-icon) {
    animation: nk-vs-spin 1.1s linear infinite;
  }

  .nk-view-state__body {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
  }

  .nk-view-state__msg {
    margin: 0;
    font-weight: 500;
    font-size: 0.9rem;
  }

  .nk-view-state__detail {
    margin: 0;
    font-size: 0.84rem;
  }

  .nk-view-state--alert .nk-view-state__detail {
    color: inherit;
    opacity: 0.9;
  }

  .nk-view-state__retry {
    flex-shrink: 0;
  }

  @keyframes nk-vs-spin {
    from {
      transform: rotate(0deg);
    }
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .nk-view-state__icon.is-loading :global(.nk-icon) {
      animation: none;
    }
  }
</style>
