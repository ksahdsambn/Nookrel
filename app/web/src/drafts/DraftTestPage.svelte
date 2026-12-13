<script lang="ts">
  import { onMount } from "svelte";
  import { DraftController } from "./draftStore";

  let {
    t,
  }: {
    t: (id: string, params?: Record<string, string | number | Date>) => string;
  } = $props();

  const ACCOUNTS = ["usr-alice", "usr-bob"] as const;
  const RESOURCE_KEY = "synth_doc:t029";

  let activeAccount = $state<string>("usr-alice");
  let sensitivePolicy = $state<boolean>(false);
  let isOnline = $state<boolean>(true);
  let content = $state<string>("");
  let statusKey = $state<string>("");
  let submittedCount = $state<number>(0);

  let controller: DraftController | null = null;

  function syncOnline(): void {
    isOnline = typeof navigator !== "undefined" ? navigator.onLine : true;
  }

  onMount(() => {
    syncOnline();
    controller = new DraftController(window.localStorage, activeAccount, RESOURCE_KEY, sensitivePolicy);
    const existing = controller.loadLocal();
    content = existing?.content ?? "";

    window.addEventListener("online", syncOnline);
    window.addEventListener("offline", syncOnline);
    return () => {
      window.removeEventListener("online", syncOnline);
      window.removeEventListener("offline", syncOnline);
    };
  });

  function onAccountChange(nextAccount: string): void {
    activeAccount = nextAccount;
    if (!controller) return;
    const recovered = controller.setAccount(nextAccount);
    content = recovered?.content ?? "";
    statusKey = recovered ? "draft.test.saved_local" : "";
  }

  function onInput(nextValue: string): void {
    content = nextValue;
    if (!controller) return;
    const out = controller.saveLocal(nextValue);
    statusKey = out.saved ? "draft.test.saved_local" : "draft.test.disabled_local";
  }

  function onToggleSensitive(nextSensitive: boolean): void {
    sensitivePolicy = nextSensitive;
    if (!controller) return;
    controller.setSensitivePolicy(nextSensitive);
    statusKey = nextSensitive ? "draft.test.disabled_local" : "";
  }

  async function onSubmit(): Promise<void> {
    syncOnline();
    if (!controller) return;
    const res = await controller.attemptSubmit(isOnline, content, () => {
      submittedCount += 1;
    });
    if (res.blockedOffline) {
      statusKey = "draft.test.offline_banner";
    } else if (res.submitted) {
      content = "";
      statusKey = "";
    }
  }
</script>

<section aria-labelledby="draft-test-heading">
  <h1 id="draft-test-heading">{t("draft.test.title")}</h1>

  <p role="status" data-testid="network-banner">
    {isOnline ? t("draft.test.online_banner") : t("draft.test.offline_banner")}
  </p>

  <div>
    <label for="account-select">{t("draft.test.account_label")}</label>
    <select
      id="account-select"
      data-testid="account-select"
      value={activeAccount}
      onchange={(e) => onAccountChange((e.currentTarget as HTMLSelectElement).value)}
    >
      {#each ACCOUNTS as acct (acct)}
        <option value={acct}>{acct}</option>
      {/each}
    </select>
  </div>

  <div>
    <label for="sensitive-toggle">
      <input
        id="sensitive-toggle"
        data-testid="sensitive-toggle"
        type="checkbox"
        checked={sensitivePolicy}
        onchange={(e) => onToggleSensitive((e.currentTarget as HTMLInputElement).checked)}
      />
      {t("draft.test.sensitive_label")}
    </label>
  </div>

  <div>
    <label for="draft-textarea">{t("draft.test.input_label")}</label>
    <textarea
      id="draft-textarea"
      data-testid="draft-textarea"
      rows="4"
      value={content}
      oninput={(e) => onInput((e.currentTarget as HTMLTextAreaElement).value)}
    ></textarea>
  </div>

  <button type="button" data-testid="submit-btn" onclick={() => void onSubmit()}>
    {t("draft.test.submit")}
  </button>

  <p data-testid="draft-status">{statusKey ? t(statusKey) : ""}</p>
  <p data-testid="submit-count">{t("draft.test.submitted_count", { count: submittedCount })}</p>
</section>
