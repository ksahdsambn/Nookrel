export type UnifiedViewState =
  | "ready"
  | "loading"
  | "empty"
  | "no_match"
  | "offline"
  | "forbidden"
  | "not_found"
  | "readonly"
  | "error";

/**
 * Ensure unauthorized or deleted/invalid views NEVER expose a previously cached resource title.
 */
export function resolveVisibleTitle(
  state: UnifiedViewState,
  cachedTitle: string | null | undefined,
): string | null {
  if (state === "forbidden" || state === "not_found") {
    return null;
  }
  const trimmed = cachedTitle?.trim() ?? "";
  return trimmed.length > 0 ? trimmed : null;
}

/**
 * Compute list view state from loading/offline/error/filter/count inputs.
 */
export function resolveListState(opts: {
  loading: boolean;
  offline: boolean;
  forbidden?: boolean;
  notFound?: boolean;
  error?: boolean;
  totalCount: number;
  filteredCount: number;
  hasFilter: boolean;
}): UnifiedViewState {
  if (opts.forbidden) return "forbidden";
  if (opts.notFound) return "not_found";
  if (opts.offline) return "offline";
  if (opts.loading) return "loading";
  if (opts.error) return "error";
  if (opts.totalCount === 0) return "empty";
  if (opts.hasFilter && opts.filteredCount === 0) return "no_match";
  return "ready";
}

function makeKey(prefix: string, seq: number): string {
  const rand =
    typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
      ? crypto.randomUUID()
      : `${Date.now()}-${Math.random().toString(16).slice(2)}`;
  return `${prefix}-${seq}-${rand}`;
}

export interface SubmitAttemptResult<T> {
  ok: boolean;
  data?: T;
  error?: unknown;
  idempotencyKey: string;
  skippedDuplicate?: boolean;
}

/**
 * Idempotent form submitter (T032):
 * - Blocks concurrent duplicate clicks while a submission is in-flight
 * - Reuses the EXACT same `Idempotency-Key` across retries of the same payload
 * - Preserves caller input on failure; only rotates key after confirmed success or payload change
 */
export class IdempotentSubmitter {
  private readonly prefix: string;
  private seq = 0;
  private inFlight = false;
  private lastPayloadSignature: string | null = null;
  private currentKey: string | null = null;

  constructor(prefix = "nk-idem") {
    this.prefix = prefix;
  }

  isBusy(): boolean {
    return this.inFlight;
  }

  activeKey(): string | null {
    return this.currentKey;
  }

  markEdited(): void {
    this.lastPayloadSignature = null;
    this.currentKey = null;
  }

  async submit<T>(
    payloadSignature: string,
    executor: (idempotencyKey: string) => Promise<T>,
  ): Promise<SubmitAttemptResult<T>> {
    if (this.inFlight) {
      return {
        ok: false,
        idempotencyKey: this.currentKey ?? "",
        skippedDuplicate: true,
      };
    }
    if (this.lastPayloadSignature !== payloadSignature || !this.currentKey) {
      this.seq += 1;
      this.lastPayloadSignature = payloadSignature;
      this.currentKey = makeKey(this.prefix, this.seq);
    }
    const key = this.currentKey;
    this.inFlight = true;
    try {
      const data = await executor(key);
      // Confirmed success -> rotate key for any future submission
      this.lastPayloadSignature = null;
      this.currentKey = null;
      return { ok: true, data, idempotencyKey: key };
    } catch (error) {
      // Failure -> KEEP currentKey and lastPayloadSignature so retry reuses exact same key
      return { ok: false, error, idempotencyKey: key };
    } finally {
      this.inFlight = false;
    }
  }
}
