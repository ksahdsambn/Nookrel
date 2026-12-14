<script lang="ts">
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

  const isAlert = $derived(
    state === "offline" || state === "forbidden" || state === "not_found" || state === "error",
  );
</script>

{#if state !== "ready"}
  <div
    class={isAlert ? "nk-alert-error" : "nk-card"}
    role={isAlert ? "alert" : "status"}
    data-testid={`view-state-${state}`}
  >
    <p style="margin: 0 0 0.5rem 0;">{t(messageKey)}</p>
    {#if detail}
      <p class="nk-muted" style="margin: 0 0 0.5rem 0;">{detail}</p>
    {/if}
    {#if onRetry && (state === "offline" || state === "error")}
      <button
        type="button"
        class="nk-button"
        disabled={retrying}
        data-testid="view-state-retry"
        onclick={onRetry}
      >
        {t("ui.state.retry")}
      </button>
    {/if}
  </div>
{/if}
