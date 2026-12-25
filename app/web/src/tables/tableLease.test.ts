import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TableLeaseController } from "./tableLease.svelte";

describe("TableLeaseController heartbeat renewal & waiting poll", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("renews held schema and record leases on heartbeat interval and stops after release", async () => {
    const calls: Array<{ path: string; method: string; body?: unknown }> = [];
    const mockReq = vi.fn(async (path: string, opts?: { method?: string; body?: unknown }) => {
      calls.push({ path, method: opts?.method ?? "GET", body: opts?.body });
      if (path.endsWith("/schema-lease")) {
        return { lease: { lease_token: "tok-schema-1" } };
      }
      if (path.endsWith("/records/rec_1/lease")) {
        return { lease: { lease_token: "tok-rec-1" } };
      }
      if (path.endsWith("/leases")) {
        return {
          leases: {
            table_uid: "tbl_1",
            schema_version: 1,
            schema_lease: {
              resource_key: "table_schema:tbl_1",
              holder_uid: "usr_self",
              holder_kind: "user",
              expires_at_ms: Date.now() + 120_000,
            },
            record_leases: [],
          },
        };
      }
      return { ok: true };
    });

    const ctrl = new TableLeaseController({
      getProjectUid: () => "prj_1",
      getUserUid: () => "usr_self",
      request: mockReq as any,
      heartbeatIntervalMs: 1_000,
      waitingPollIntervalMs: 500,
    });

    await ctrl.acquireSchemaLease("tbl_1");
    await ctrl.acquireRecordLease("tbl_1", "rec_1");
    expect(ctrl.schemaLeaseToken).toBe("tok-schema-1");
    expect(ctrl.editingRecordLeaseToken).toBe("tok-rec-1");

    calls.length = 0;
    await vi.advanceTimersByTimeAsync(1_050);

    expect(calls.some((c) => c.path.endsWith("/schema-lease/renew"))).toBe(true);
    expect(calls.some((c) => c.path.endsWith("/records/rec_1/lease/renew"))).toBe(true);

    await ctrl.releaseAllQuiet(false);
    expect(ctrl.schemaLeaseToken).toBeNull();
    expect(ctrl.editingRecordLeaseToken).toBeNull();

    calls.length = 0;
    await vi.advanceTimersByTimeAsync(2_500);
    expect(calls).toHaveLength(0);

    ctrl.dispose();
  });

  it("polls leases while another user holds a lock and stops once unlocked", async () => {
    let lockedByOther = true;
    const mockReq = vi.fn(async () => ({
      leases: {
        table_uid: "tbl_1",
        schema_version: 2,
        schema_lease: lockedByOther
          ? {
              resource_key: "table_schema:tbl_1",
              holder_uid: "usr_other",
              holder_kind: "user",
              expires_at_ms: Date.now() + 90_000,
            }
          : null,
        record_leases: [],
      },
    }));

    const ctrl = new TableLeaseController({
      getProjectUid: () => "prj_1",
      getUserUid: () => "usr_self",
      request: mockReq as any,
      heartbeatIntervalMs: 10_000,
      waitingPollIntervalMs: 400,
    });

    ctrl.setActiveTable("tbl_1");
    await ctrl.refreshLeases("tbl_1");
    expect(ctrl.isWaitingOnForeignLease).toBe(true);

    mockReq.mockClear();
    await vi.advanceTimersByTimeAsync(450);
    expect(mockReq).toHaveBeenCalledTimes(1);

    // Foreign user releases the lock -> waiting poll detects it and stops polling
    lockedByOther = false;
    await vi.advanceTimersByTimeAsync(450);
    expect(ctrl.schemaLeaseSnapshot).toBeNull();
    expect(ctrl.isWaitingOnForeignLease).toBe(false);

    mockReq.mockClear();
    await vi.advanceTimersByTimeAsync(1_200);
    expect(mockReq).toHaveBeenCalledTimes(0);

    ctrl.dispose();
  });
});
