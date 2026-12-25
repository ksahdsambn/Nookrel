// Page-shared SSE EventSource client (T044 / 2.3):
// - Monotonic commit-cursor resume (?cursor=...)
// - Closes stale EventSource on error & reconnects with jittered exponential backoff
//   using the updated ?cursor=${this.lastSeq} URL
// - Pauses reconnect attempts while offline and resumes cleanly when online
// - Deduplicates events by seq
// - Triggers clean resync on cursor_expired / slow_consumer_lagged
// - Stops cleanly on revocation or destroy

export interface SseStreamCallbacks {
  onNotification: (payload: unknown, seq: number) => void;
  onResync: (latestSeq: number) => void;
  onRevoked: () => void;
}

export interface SharedEventStreamOptions {
  baseDelayMs?: number;
  maxDelayMs?: number;
  random?: () => number;
}

export class SharedEventStream {
  private es: EventSource | null = null;
  private lastSeq = 0;
  private closed = false;
  private started = false;
  private reconnectAttempts = 0;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private callbacks: SseStreamCallbacks;
  private readonly baseDelayMs: number;
  private readonly maxDelayMs: number;
  private readonly randomFn: () => number;
  private readonly unloadHandler: () => void;
  private readonly onlineHandler: () => void;
  private readonly offlineHandler: () => void;

  constructor(
    initialCursor: number,
    callbacks: SseStreamCallbacks,
    options: SharedEventStreamOptions = {},
  ) {
    this.lastSeq = Math.max(0, initialCursor);
    this.callbacks = callbacks;
    this.baseDelayMs = Math.max(50, options.baseDelayMs ?? 1000);
    this.maxDelayMs = Math.max(this.baseDelayMs, options.maxDelayMs ?? 30_000);
    this.randomFn = options.random ?? Math.random;

    this.unloadHandler = () => this.close();
    this.onlineHandler = () => {
      if (this.closed || !this.started) return;
      this.clearReconnectTimer();
      this.reconnectAttempts = 0;
      if (!this.es) {
        this.connect();
      }
    };
    this.offlineHandler = () => {
      if (this.closed) return;
      this.clearReconnectTimer();
      this.closeActiveSocket();
    };

    if (typeof window !== "undefined") {
      window.addEventListener("pagehide", this.unloadHandler);
      window.addEventListener("beforeunload", this.unloadHandler);
      window.addEventListener("online", this.onlineHandler);
      window.addEventListener("offline", this.offlineHandler);
    }
  }

  public getCursor(): number {
    return this.lastSeq;
  }

  private isBrowserOffline(): boolean {
    return typeof navigator !== "undefined" && navigator.onLine === false;
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private closeActiveSocket(): void {
    if (this.es) {
      this.es.close();
      this.es = null;
    }
  }

  private computeBackoffMs(): number {
    const exp = Math.min(
      this.maxDelayMs,
      this.baseDelayMs * Math.pow(2, Math.min(this.reconnectAttempts, 10)),
    );
    // Jitter in [0.75 * exp, 1.25 * exp], capped at maxDelayMs
    const jitterFactor = 0.75 + Math.max(0, Math.min(1, this.randomFn())) * 0.5;
    return Math.min(this.maxDelayMs, Math.max(this.baseDelayMs * 0.5, Math.round(exp * jitterFactor)));
  }

  private scheduleReconnect(): void {
    if (this.closed || !this.started) return;
    if (this.isBrowserOffline()) {
      // Wait quietly for the window `online` event without burning timers/sockets.
      this.clearReconnectTimer();
      return;
    }
    if (this.reconnectTimer !== null) return;
    const delayMs = this.computeBackoffMs();
    this.reconnectAttempts += 1;
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      if (this.closed || !this.started) return;
      if (this.isBrowserOffline()) return;
      this.connect();
    }, delayMs);
  }

  public start(): void {
    if (this.closed || typeof EventSource === "undefined") return;
    this.started = true;
    if (this.es || this.reconnectTimer !== null) return;
    if (this.isBrowserOffline()) return;
    this.connect();
  }

  private connect(): void {
    if (this.closed || typeof EventSource === "undefined" || this.es) return;
    const url = `/api/v1/events/stream?cursor=${encodeURIComponent(String(this.lastSeq))}`;
    const es = new EventSource(url, { withCredentials: true });
    this.es = es;

    es.addEventListener("connected", (ev) => {
      if (this.es !== es || this.closed) return;
      this.reconnectAttempts = 0;
      const me = ev as MessageEvent<string>;
      try {
        const data = JSON.parse(me.data) as { cursor?: number };
        if (typeof data.cursor === "number" && data.cursor > this.lastSeq) {
          this.lastSeq = data.cursor;
        }
      } catch {
        // Ignore malformed cursor frame.
      }
    });

    es.addEventListener("notification.created", (ev) => {
      if (this.es !== es || this.closed) return;
      this.reconnectAttempts = 0;
      const me = ev as MessageEvent<string>;
      try {
        const data = JSON.parse(me.data) as { seq?: number; payload?: unknown };
        const seq = typeof data.seq === "number" ? data.seq : Number(me.lastEventId || 0);
        if (seq > 0 && seq <= this.lastSeq) {
          return; // Deduplicated!
        }
        if (seq > this.lastSeq) {
          this.lastSeq = seq;
        }
        this.callbacks.onNotification(data.payload, seq);
      } catch {
        // Ignore malformed event.
      }
    });

    es.addEventListener("resync", (ev) => {
      if (this.es !== es || this.closed) return;
      this.reconnectAttempts = 0;
      const me = ev as MessageEvent<string>;
      let latest = this.lastSeq;
      try {
        const data = JSON.parse(me.data) as { latest_seq?: number };
        if (typeof data.latest_seq === "number") {
          latest = data.latest_seq;
          this.lastSeq = latest;
        }
      } catch {
        // Ignore.
      }
      this.callbacks.onResync(latest);
    });

    es.addEventListener("revoked", () => {
      if (this.closed) return;
      this.close();
      this.callbacks.onRevoked();
    });

    es.addEventListener("error", () => {
      if (this.es !== es) return;
      // Close stale EventSource so native EventSource doesn't reconnect with stale ?cursor=0 URL.
      this.closeActiveSocket();
      if (!this.closed) {
        this.scheduleReconnect();
      }
    });
  }

  public close(): void {
    this.closed = true;
    this.started = false;
    this.clearReconnectTimer();
    this.closeActiveSocket();
    if (typeof window !== "undefined") {
      window.removeEventListener("pagehide", this.unloadHandler);
      window.removeEventListener("beforeunload", this.unloadHandler);
      window.removeEventListener("online", this.onlineHandler);
      window.removeEventListener("offline", this.offlineHandler);
    }
  }
}
