import { apiRequest, getCsrfToken } from "../api/client";
import type { LeaseSnapshot, TableLeasesView } from "./types";

export interface TableLeaseControllerOptions {
  getProjectUid: () => string;
  getUserUid?: () => string;
  request?: typeof apiRequest;
  fetchFn?: typeof fetch;
  getCsrf?: () => string | null;
  heartbeatIntervalMs?: number;
  waitingPollIntervalMs?: number;
}

/**
 * Reactive Svelte 5 lease controller for Structured Data Tables.
 * Manages schema and record edit leases, active heartbeat renewal intervals,
 * waiting-for-lock background polling when another collaborator holds a lease,
 * and keepalive release on pagehide/unmount.
 */
export class TableLeaseController {
  schemaLeaseToken = $state<string | null>(null);
  schemaLeaseTableUid = $state<string | null>(null);
  schemaLeaseSnapshot = $state<LeaseSnapshot | null>(null);
  editingRecordUid = $state<string | null>(null);
  editingRecordTableUid = $state<string | null>(null);
  editingRecordLeaseToken = $state<string | null>(null);
  recordLeasesByUid = $state<Record<string, LeaseSnapshot>>({});
  activeTableUid = $state<string | null>(null);

  readonly #getProjectUid: () => string;
  readonly #getUserUid: () => string;
  readonly #request: typeof apiRequest;
  readonly #fetchFn: typeof fetch | undefined;
  readonly #getCsrf: () => string | null;
  readonly #heartbeatIntervalMs: number;
  readonly #waitingPollIntervalMs: number;

  #heartbeatTimer: ReturnType<typeof setInterval> | null = null;
  #waitingPollTimer: ReturnType<typeof setInterval> | null = null;
  #disposed = false;

  constructor(options: TableLeaseControllerOptions) {
    this.#getProjectUid = options.getProjectUid;
    this.#getUserUid = options.getUserUid ?? (() => "");
    this.#request = options.request ?? apiRequest;
    this.#fetchFn = options.fetchFn ?? (typeof fetch === "function" ? fetch.bind(globalThis) : undefined);
    this.#getCsrf = options.getCsrf ?? getCsrfToken;
    this.#heartbeatIntervalMs = options.heartbeatIntervalMs ?? 45_000;
    this.#waitingPollIntervalMs = options.waitingPollIntervalMs ?? 15_000;
  }

  setActiveTable(tableUid: string | null): void {
    if (this.activeTableUid === tableUid) return;
    this.activeTableUid = tableUid;
    if (!tableUid) {
      this.schemaLeaseSnapshot = null;
      this.recordLeasesByUid = {};
    }
    this.#syncTimers();
  }

  clearEditingRecordState(): void {
    this.editingRecordUid = null;
    this.editingRecordTableUid = null;
    this.editingRecordLeaseToken = null;
    this.#syncTimers();
  }

  async refreshLeases(tableUid = this.activeTableUid): Promise<void> {
    if (!tableUid || this.#disposed) return;
    const projectUid = this.#getProjectUid();
    try {
      const res = await this.#request<{ leases: TableLeasesView }>(
        `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/leases`,
      );
      if (this.#disposed) return;
      if (this.activeTableUid && this.activeTableUid !== tableUid) return;
      this.schemaLeaseSnapshot = res.leases.schema_lease;
      const map: Record<string, LeaseSnapshot> = {};
      const prefix = `table_record:${tableUid}:`;
      for (const l of res.leases.record_leases ?? []) {
        if (l.resource_key.startsWith(prefix)) {
          map[l.resource_key.slice(prefix.length)] = l;
        }
      }
      this.recordLeasesByUid = map;
      this.#syncTimers();
    } catch {
      // Non-fatal background lease poll failure
    }
  }

  async acquireSchemaLease(tableUid: string): Promise<string> {
    const projectUid = this.#getProjectUid();
    const res = await this.#request<{ lease: { lease_token: string } }>(
      `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/schema-lease`,
      { method: "POST", csrf: true, body: {} },
    );
    this.schemaLeaseToken = res.lease.lease_token;
    this.schemaLeaseTableUid = tableUid;
    this.activeTableUid = tableUid;
    this.#syncTimers();
    await this.refreshLeases(tableUid);
    return res.lease.lease_token;
  }

  async releaseSchemaLease(tableUid = this.schemaLeaseTableUid): Promise<void> {
    if (!tableUid || !this.schemaLeaseToken) return;
    const projectUid = this.#getProjectUid();
    const tok = this.schemaLeaseToken;
    this.schemaLeaseToken = null;
    this.schemaLeaseTableUid = null;
    this.#syncTimers();
    await this.#request(
      `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/schema-lease/release`,
      { method: "POST", csrf: true, body: { lease_token: tok } },
    );
    await this.refreshLeases(tableUid);
  }

  async takeoverSchemaLease(tableUid: string, reason: string): Promise<string> {
    const projectUid = this.#getProjectUid();
    const res = await this.#request<{ lease: { lease_token: string } }>(
      `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/schema-lease/takeover`,
      { method: "POST", csrf: true, body: { reason } },
    );
    this.schemaLeaseToken = res.lease.lease_token;
    this.schemaLeaseTableUid = tableUid;
    this.activeTableUid = tableUid;
    this.#syncTimers();
    await this.refreshLeases(tableUid);
    return res.lease.lease_token;
  }

  async acquireRecordLease(tableUid: string, recordUid: string): Promise<string> {
    if (
      this.editingRecordUid &&
      this.editingRecordUid !== recordUid &&
      this.editingRecordLeaseToken
    ) {
      await this.releaseRecordLease();
    }
    const projectUid = this.#getProjectUid();
    const res = await this.#request<{ lease: { lease_token: string } }>(
      `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records/${encodeURIComponent(recordUid)}/lease`,
      { method: "POST", csrf: true, body: {} },
    );
    this.editingRecordTableUid = tableUid;
    this.editingRecordUid = recordUid;
    this.editingRecordLeaseToken = res.lease.lease_token;
    this.activeTableUid = tableUid;
    this.#syncTimers();
    return res.lease.lease_token;
  }

  async releaseRecordLease(keepalive = false): Promise<void> {
    const tableUid = this.editingRecordTableUid ?? this.activeTableUid;
    const recordUid = this.editingRecordUid;
    const tok = this.editingRecordLeaseToken;
    if (!tableUid || !recordUid || !tok) return;
    this.editingRecordLeaseToken = null;
    this.#syncTimers();
    const projectUid = this.#getProjectUid();
    const url = `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records/${encodeURIComponent(recordUid)}/lease/release`;
    await this.#sendRelease(url, tok, keepalive);
  }

  async takeoverRecordLease(tableUid: string, recordUid: string, reason: string): Promise<void> {
    const projectUid = this.#getProjectUid();
    await this.#request(
      `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records/${encodeURIComponent(recordUid)}/lease/takeover`,
      { method: "POST", csrf: true, body: { reason } },
    );
    await this.refreshLeases(tableUid);
  }

  async renewActiveLeases(): Promise<void> {
    if (this.#disposed) return;
    const projectUid = this.#getProjectUid();
    const tasks: Promise<void>[] = [];

    if (this.schemaLeaseToken && this.schemaLeaseTableUid) {
      const tok = this.schemaLeaseToken;
      const tuid = this.schemaLeaseTableUid;
      tasks.push(
        this.#request(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tuid)}/schema-lease/renew`,
          { method: "POST", csrf: true, body: { lease_token: tok } },
        )
          .then(() => undefined)
          .catch(async () => {
            if (this.schemaLeaseToken === tok) {
              this.schemaLeaseToken = null;
              this.schemaLeaseTableUid = null;
              this.#syncTimers();
            }
            await this.refreshLeases(tuid);
          }),
      );
    }

    if (this.editingRecordLeaseToken && this.editingRecordUid && this.editingRecordTableUid) {
      const tok = this.editingRecordLeaseToken;
      const ruid = this.editingRecordUid;
      const tuid = this.editingRecordTableUid;
      tasks.push(
        this.#request(
          `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tuid)}/records/${encodeURIComponent(ruid)}/lease/renew`,
          { method: "POST", csrf: true, body: { lease_token: tok } },
        )
          .then(() => undefined)
          .catch(async () => {
            if (this.editingRecordLeaseToken === tok) {
              this.editingRecordLeaseToken = null;
              this.#syncTimers();
            }
            await this.refreshLeases(tuid);
          }),
      );
    }

    if (tasks.length > 0) {
      await Promise.all(tasks);
    }
  }

  async releaseAllQuiet(keepalive = false): Promise<void> {
    const projectUid = this.#getProjectUid();
    const tasks: Promise<void>[] = [];

    if (this.editingRecordUid && this.editingRecordLeaseToken) {
      const tuid = this.editingRecordTableUid ?? this.activeTableUid;
      const ruid = this.editingRecordUid;
      const tok = this.editingRecordLeaseToken;
      this.editingRecordLeaseToken = null;
      this.editingRecordUid = null;
      this.editingRecordTableUid = null;
      if (tuid) {
        const url = `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tuid)}/records/${encodeURIComponent(ruid)}/lease/release`;
        tasks.push(this.#sendRelease(url, tok, keepalive));
      }
    }

    if (this.schemaLeaseToken && this.schemaLeaseTableUid) {
      const tuid = this.schemaLeaseTableUid;
      const tok = this.schemaLeaseToken;
      this.schemaLeaseToken = null;
      this.schemaLeaseTableUid = null;
      const url = `/api/v1/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tuid)}/schema-lease/release`;
      tasks.push(this.#sendRelease(url, tok, keepalive));
    }

    this.#syncTimers();
    if (tasks.length > 0) {
      await Promise.all(tasks);
    }
  }

  dispose(): void {
    this.#disposed = true;
    this.#clearHeartbeat();
    this.#clearWaitingPoll();
  }

  get hasHeldLease(): boolean {
    return Boolean(
      (this.schemaLeaseToken && this.schemaLeaseTableUid) ||
        (this.editingRecordLeaseToken && this.editingRecordUid && this.editingRecordTableUid),
    );
  }

  get isWaitingOnForeignLease(): boolean {
    if (!this.activeTableUid) return false;
    const currentUser = this.#getUserUid();
    if (this.schemaLeaseSnapshot && this.schemaLeaseSnapshot.holder_uid !== currentUser) {
      return true;
    }
    for (const lease of Object.values(this.recordLeasesByUid)) {
      if (lease.holder_uid !== currentUser) {
        return true;
      }
    }
    return false;
  }

  async #sendRelease(url: string, token: string, keepalive: boolean): Promise<void> {
    if (keepalive && this.#fetchFn) {
      const csrf = this.#getCsrf();
      const hdrs: Record<string, string> = { "content-type": "application/json" };
      if (csrf) hdrs["x-csrf-token"] = csrf;
      await this.#fetchFn(url, {
        method: "POST",
        credentials: "same-origin",
        headers: hdrs,
        body: JSON.stringify({ lease_token: token }),
        keepalive: true,
      }).catch(() => {});
      return;
    }
    await this.#request(url, {
      method: "POST",
      csrf: true,
      body: { lease_token: token },
    }).catch(() => {});
  }

  #syncTimers(): void {
    if (this.#disposed) {
      this.#clearHeartbeat();
      this.#clearWaitingPoll();
      return;
    }

    if (this.hasHeldLease) {
      if (!this.#heartbeatTimer) {
        this.#heartbeatTimer = setInterval(() => {
          void this.renewActiveLeases();
        }, this.#heartbeatIntervalMs);
      }
    } else {
      this.#clearHeartbeat();
    }

    if (this.isWaitingOnForeignLease) {
      if (!this.#waitingPollTimer) {
        this.#waitingPollTimer = setInterval(() => {
          if (this.activeTableUid) {
            void this.refreshLeases(this.activeTableUid);
          }
        }, this.#waitingPollIntervalMs);
      }
    } else {
      this.#clearWaitingPoll();
    }
  }

  #clearHeartbeat(): void {
    if (this.#heartbeatTimer) {
      clearInterval(this.#heartbeatTimer);
      this.#heartbeatTimer = null;
    }
  }

  #clearWaitingPoll(): void {
    if (this.#waitingPollTimer) {
      clearInterval(this.#waitingPollTimer);
      this.#waitingPollTimer = null;
    }
  }
}
