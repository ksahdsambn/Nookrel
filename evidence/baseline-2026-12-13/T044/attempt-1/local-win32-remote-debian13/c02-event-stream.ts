// Page-shared SSE EventSource client (T044):
// - Monotonic commit-cursor resume (?cursor=...)
// - Deduplicates events by seq
// - Triggers clean resync on cursor_expired / slow_consumer_lagged
// - Stops cleanly on revocation
// - Cleans up on page unload / destroy with zero polling

export interface SseStreamCallbacks {
  onNotification: (payload: unknown, seq: number) => void;
  onResync: (latestSeq: number) => void;
  onRevoked: () => void;
}

export class SharedEventStream {
  private es: EventSource | null = null;
  private lastSeq = 0;
  private closed = false;
  private callbacks: SseStreamCallbacks;
  private unloadHandler: () => void;

  constructor(initialCursor: number, callbacks: SseStreamCallbacks) {
    this.lastSeq = Math.max(0, initialCursor);
    this.callbacks = callbacks;
    this.unloadHandler = () => this.close();
    if (typeof window !== "undefined") {
      window.addEventListener("pagehide", this.unloadHandler);
      window.addEventListener("beforeunload", this.unloadHandler);
    }
  }

  public start(): void {
    if (this.closed || typeof EventSource === "undefined") return;
    if (this.es) return;
    const url = `/api/v1/events/stream?cursor=${encodeURIComponent(String(this.lastSeq))}`;
    const es = new EventSource(url, { withCredentials: true });
    this.es = es;

    es.addEventListener("connected", (ev) => {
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
      this.close();
      this.callbacks.onRevoked();
    });
  }

  public close(): void {
    this.closed = true;
    if (this.es) {
      this.es.close();
      this.es = null;
    }
    if (typeof window !== "undefined") {
      window.removeEventListener("pagehide", this.unloadHandler);
      window.removeEventListener("beforeunload", this.unloadHandler);
    }
  }
}
