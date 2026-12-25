import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SharedEventStream } from "./eventStream";

class MockEventSource {
  static instances: MockEventSource[] = [];
  readonly url: string;
  readonly withCredentials: boolean;
  closed = false;
  private listeners = new Map<string, Array<(ev: unknown) => void>>();

  constructor(url: string, init?: EventSourceInit) {
    this.url = url;
    this.withCredentials = Boolean(init?.withCredentials);
    MockEventSource.instances.push(this);
  }

  addEventListener(type: string, fn: (ev: unknown) => void): void {
    const list = this.listeners.get(type) ?? [];
    list.push(fn);
    this.listeners.set(type, list);
  }

  emit(type: string, data?: unknown): void {
    for (const fn of this.listeners.get(type) ?? []) {
      fn(data);
    }
  }

  close(): void {
    this.closed = true;
  }
}

describe("SharedEventStream cursor reconnect, exponential backoff & offline pause", () => {
  let onlineState = true;
  const winListeners = new Map<string, Set<() => void>>();

  beforeEach(() => {
    vi.useFakeTimers();
    MockEventSource.instances = [];
    onlineState = true;
    winListeners.clear();

    vi.stubGlobal("EventSource", MockEventSource);
    vi.stubGlobal("navigator", {
      get onLine() {
        return onlineState;
      },
    });
    vi.stubGlobal("window", {
      addEventListener(type: string, fn: () => void) {
        const set = winListeners.get(type) ?? new Set();
        set.add(fn);
        winListeners.set(type, set);
      },
      removeEventListener(type: string, fn: () => void) {
        winListeners.get(type)?.delete(fn);
      },
      dispatch(type: string) {
        for (const fn of winListeners.get(type) ?? []) fn();
      },
    });
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("closes stale EventSource on error and reconnects with updated ?cursor=seq using exponential backoff", () => {
    const onNotification = vi.fn();
    const stream = new SharedEventStream(
      5,
      {
        onNotification,
        onResync: vi.fn(),
        onRevoked: vi.fn(),
      },
      { baseDelayMs: 200, maxDelayMs: 2000, random: () => 0.5 }, // jitterFactor = 1.0
    );

    stream.start();
    expect(MockEventSource.instances).toHaveLength(1);
    const first = MockEventSource.instances[0]!;
    expect(first.url).toBe("/api/v1/events/stream?cursor=5");

    first.emit("notification.created", { data: JSON.stringify({ seq: 14, payload: { id: 1 } }) });
    expect(onNotification).toHaveBeenCalledWith({ id: 1 }, 14);
    expect(stream.getCursor()).toBe(14);

    // Simulate disconnect error: stale socket closes, reconnect waits 200ms and uses cursor=14!
    first.emit("error");
    expect(first.closed).toBe(true);
    expect(MockEventSource.instances).toHaveLength(1);

    vi.advanceTimersByTime(199);
    expect(MockEventSource.instances).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(MockEventSource.instances).toHaveLength(2);
    const second = MockEventSource.instances[1]!;
    expect(second.url).toBe("/api/v1/events/stream?cursor=14");

    // Second consecutive failure backs off to 400ms
    second.emit("error");
    expect(second.closed).toBe(true);
    vi.advanceTimersByTime(399);
    expect(MockEventSource.instances).toHaveLength(2);
    vi.advanceTimersByTime(1);
    expect(MockEventSource.instances).toHaveLength(3);

    stream.close();
  });

  it("pauses reconnects while offline and reconnects immediately when window online fires", () => {
    const stream = new SharedEventStream(
      21,
      {
        onNotification: vi.fn(),
        onResync: vi.fn(),
        onRevoked: vi.fn(),
      },
      { baseDelayMs: 200, maxDelayMs: 2000, random: () => 0.5 },
    );

    stream.start();
    expect(MockEventSource.instances).toHaveLength(1);

    onlineState = false;
    (window as unknown as { dispatch(t: string): void }).dispatch("offline");
    expect(MockEventSource.instances[0]!.closed).toBe(true);

    // Even after 60s offline, zero reconnect attempts are made
    vi.advanceTimersByTime(60_000);
    expect(MockEventSource.instances).toHaveLength(1);

    // Browser comes back online -> immediate reconnect with latest cursor
    onlineState = true;
    (window as unknown as { dispatch(t: string): void }).dispatch("online");
    expect(MockEventSource.instances).toHaveLength(2);
    expect(MockEventSource.instances[1]!.url).toBe("/api/v1/events/stream?cursor=21");

    stream.close();
  });
});
