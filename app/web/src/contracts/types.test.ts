import { afterEach, describe, expect, it, vi } from "vitest";
import apiContractManifest from "../../../contracts/api-contract.json";
import { apiRequest, setCsrfToken } from "../api/client";
import {
  CANONICAL_ERROR_CODES,
  CONTRACT_SCHEMA_VERSION,
  type AdminSmtpConfigResponse,
  type ApiError,
  type ApiErrorResponse,
  type CursorPage,
  type HealthSnapshot,
} from "./types";

describe("frontend TypeScript contracts parity with app/contracts/api-contract.json", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    setCsrfToken(null);
  });

  it("matches canonical schema version, error codes, and envelope fields", () => {
    expect(apiContractManifest.schema).toBe(CONTRACT_SCHEMA_VERSION);
    expect([...CANONICAL_ERROR_CODES]).toEqual(apiContractManifest.error_codes);

    const sampleError: ApiErrorResponse = {
      code: "VERSION_CONFLICT",
      message_id: "doc.error.version_conflict",
      message: "Version conflict",
      retryable: false,
      request_id: "00000000-0000-0000-0000-000000000001",
      current_version: 7,
    };
    expect(Object.keys(sampleError)).toEqual(apiContractManifest.types.ApiErrorResponse);

    const samplePage: CursorPage<string> = {
      items: ["a"],
      next_cursor: 2,
      has_more: true,
    };
    expect(Object.keys(samplePage)).toEqual(apiContractManifest.types.CursorPage);

    const sampleHealth: HealthSnapshot = {
      request_id: "00000000-0000-0000-0000-000000000002",
      status: "ok",
      default_locale: "zh-CN",
      checked_at_rfc3339: "2026-01-01T00:00:00Z",
    };
    expect(Object.keys(sampleHealth)).toEqual(apiContractManifest.types.HealthSnapshot);

    const smtpSample: AdminSmtpConfigResponse = {
      enabled: true,
      host: "smtp.example.com",
      port: 587,
      tls_mode: "starttls",
      username: "mailer@example.com",
      has_password: true,
      password_fingerprint: "sha256:abcd1234",
      from_addr: "noreply@example.com",
      source: "database",
    };
    expect(smtpSample.tls_mode).toBe("starttls");
  });

  it("normalizes canonical ApiErrorResponse fields in apiRequest throws", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue({
        ok: false,
        status: 409,
        statusText: "Conflict",
        text: async () =>
          JSON.stringify({
            code: "VERSION_CONFLICT",
            message_id: "table.error.version_conflict",
            message: "Resource version conflict",
            retryable: false,
            request_id: "req-409",
            current_version: 12,
          }),
      }),
    );

    let caught: ApiError | null = null;
    try {
      await apiRequest("/api/v1/test");
    } catch (e) {
      caught = e as ApiError;
    }
    expect(caught).not.toBeNull();
    expect(caught?.status).toBe(409);
    expect(caught?.code).toBe("VERSION_CONFLICT");
    expect(caught?.message_id).toBe("table.error.version_conflict");
    expect(caught?.retryable).toBe(false);
    expect(caught?.request_id).toBe("req-409");
    expect(caught?.current_version).toBe(12);
  });
});
