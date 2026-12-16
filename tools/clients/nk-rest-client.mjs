#!/usr/bin/env node
/**
 * Nookrel EC-16 Standalone External Agent REST v1 Client (T129–T134).
 *
 * Zero-dependency Node 24 ESM script using built-in `fetch` with strictly
 * Bearer-token authentication (zero web session cookies, zero hardcoded secrets).
 *
 * Usage:
 *   node tools/clients/nk-rest-client.mjs --base-url http://127.0.0.1:18080 --token "$NK_REST_TOKEN" --verify-t129
 *   node tools/clients/nk-rest-client.mjs --base-url http://127.0.0.1:18080 --token "$NK_REST_TOKEN" --method GET --path /api/v1/ext/meta
 */

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { pathToFileURL } from "node:url";

export function redactSecret(secret) {
  if (!secret || typeof secret !== "string") return "<none>";
  if (secret.length <= 8) return "***";
  return `${secret.slice(0, 4)}***${secret.slice(-2)}`;
}

export class NookrelRestClient {
  /**
   * @param {{ baseUrl: string; token?: string; locale?: string }} opts
   */
  constructor(opts) {
    this.baseUrl = String(opts.baseUrl || "http://127.0.0.1:18080").replace(/\/+$/, "");
    this.token = opts.token ?? "";
    this.locale = opts.locale ?? "";
  }

  /**
   * Executes an HTTP request against the Nookrel REST API without web cookies.
   *
   * @param {{
   *   method?: string;
   *   path: string;
   *   token?: string | null;
   *   rawAuthorization?: string | null;
   *   locale?: string | null;
   *   acceptLanguage?: string | null;
   *   idempotencyKey?: string | null;
   *   requestId?: string | null;
   *   extraHeaders?: Record<string, string>;
   *   body?: unknown;
   * }} req
   */
  async request(req) {
    const method = (req.method || "GET").toUpperCase();
    const url = `${this.baseUrl}${req.path.startsWith("/") ? req.path : `/${req.path}`}`;
    const headers = new Headers();
    headers.set("Accept", "application/json");

    if (req.rawAuthorization !== undefined) {
      if (req.rawAuthorization !== null) {
        headers.set("Authorization", req.rawAuthorization);
      }
    } else {
      const tok = req.token !== undefined ? req.token : this.token;
      if (tok) {
        headers.set("Authorization", `Bearer ${tok}`);
      }
    }

    const loc = req.locale !== undefined ? req.locale : this.locale;
    if (loc) {
      headers.set("X-Nookrel-Locale", loc);
    }
    if (req.acceptLanguage) {
      headers.set("Accept-Language", req.acceptLanguage);
    }
    if (req.idempotencyKey) {
      headers.set("Idempotency-Key", req.idempotencyKey);
    }
    if (req.requestId) {
      headers.set("X-Request-Id", req.requestId);
    }
    if (req.extraHeaders) {
      for (const [k, v] of Object.entries(req.extraHeaders)) {
        headers.set(k, v);
      }
    }

    let bodyPayload;
    if (req.rawBody !== undefined) {
      if (!headers.has("Content-Type")) {
        headers.set("Content-Type", "application/octet-stream");
      }
      bodyPayload = req.rawBody;
    } else if (req.body !== undefined) {
      headers.set("Content-Type", "application/json");
      bodyPayload = typeof req.body === "string" ? req.body : JSON.stringify(req.body);
    }

    const resp = await fetch(url, {
      method,
      headers,
      body: bodyPayload,
      redirect: "manual",
    });

    const headerObj = {};
    resp.headers.forEach((v, k) => {
      headerObj[k.toLowerCase()] = v;
    });

    if (req.binary) {
      const bytes = Buffer.from(await resp.arrayBuffer());
      let json = null;
      let text = "";
      const ct = headerObj["content-type"] || "";
      if (ct.includes("application/json")) {
        text = bytes.toString("utf8");
        try {
          json = text ? JSON.parse(text) : null;
        } catch {
          json = null;
        }
      }
      return {
        status: resp.status,
        ok: resp.ok,
        headers: headerObj,
        bytes,
        json,
        text,
      };
    }

    const text = await resp.text();
    let json = null;
    try {
      json = text ? JSON.parse(text) : null;
    } catch {
      json = null;
    }

    return {
      status: resp.status,
      ok: resp.ok,
      headers: headerObj,
      json,
      text,
    };
  }

  getOpenApi() {
    return this.request({ method: "GET", path: "/api/v1/openapi.json", token: null });
  }

  getMeta(opts = {}) {
    return this.request({ method: "GET", path: "/api/v1/ext/meta", ...opts });
  }

  listProjects(params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.cursor !== undefined && params.cursor !== null) qs.set("cursor", String(params.cursor));
    if (params.limit !== undefined && params.limit !== null) qs.set("limit", String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({ method: "GET", path: `/api/v1/ext/projects${suffix}`, ...opts });
  }

  listCursorPage(endpointPath, params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.cursor !== undefined && params.cursor !== null) qs.set("cursor", String(params.cursor));
    if (params.limit !== undefined && params.limit !== null) qs.set("limit", String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({ method: "GET", path: `${endpointPath}${suffix}`, ...opts });
  }

  echoIdempotent(payload, idempotencyKey, opts = {}) {
    return this.request({
      method: "POST",
      path: "/api/v1/ext/echo-idempotent",
      idempotencyKey: idempotencyKey ?? null,
      body: { payload },
      ...opts,
    });
  }

  getResultRef(refUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/result-refs/${encodeURIComponent(refUid)}`,
      ...opts,
    });
  }

  // --- T130: Projects, Search, Progress, Activity & Project Creation Requests ---

  getProject(projectUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}`,
      ...opts,
    });
  }

  search(params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.q !== undefined && params.q !== null) qs.set("q", String(params.q));
    if (params.project_uid) qs.set("project_uid", String(params.project_uid));
    if (params.types) qs.set("types", String(params.types));
    if (params.cursor) qs.set("cursor", String(params.cursor));
    if (params.limit !== undefined && params.limit !== null) qs.set("limit", String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({ method: "GET", path: `/api/v1/ext/search${suffix}`, ...opts });
  }

  getProjectProgress(projectUid, params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.due_soon_days !== undefined) qs.set("due_soon_days", String(params.due_soon_days));
    if (params.timezone) qs.set("timezone", String(params.timezone));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/progress${suffix}`,
      ...opts,
    });
  }

  listProjectActivity(projectUid, params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.action) qs.set("action", String(params.action));
    if (params.cursor) qs.set("cursor", String(params.cursor));
    if (params.limit !== undefined && params.limit !== null) qs.set("limit", String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/activity${suffix}`,
      ...opts,
    });
  }

  createProjectRequest(body, idempotencyKey, opts = {}) {
    return this.request({
      method: "POST",
      path: "/api/v1/ext/projects/creation-requests",
      idempotencyKey: idempotencyKey ?? null,
      body,
      ...opts,
    });
  }

  getProjectRequest(requestUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/creation-requests/${encodeURIComponent(requestUid)}`,
      ...opts,
    });
  }

  // --- T131: Tasks, Comments & Block-Scoped Documents ---

  listTasks(projectUid, params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.status) qs.set("status", String(params.status));
    if (params.assignee_uid) qs.set("assignee_uid", String(params.assignee_uid));
    if (params.cursor) qs.set("cursor", String(params.cursor));
    if (params.limit !== undefined && params.limit !== null) qs.set("limit", String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tasks${suffix}`,
      ...opts,
    });
  }

  getTask(projectUid, taskUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}`,
      ...opts,
    });
  }

  createTask(projectUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tasks`,
      body,
      ...opts,
    });
  }

  updateTask(projectUid, taskUid, body, opts = {}) {
    return this.request({
      method: "PATCH",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}`,
      body,
      ...opts,
    });
  }

  completeTask(projectUid, taskUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/complete`,
      body,
      ...opts,
    });
  }

  listTaskComments(projectUid, taskUid, params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.cursor) qs.set("cursor", String(params.cursor));
    if (params.limit !== undefined && params.limit !== null) qs.set("limit", String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/comments${suffix}`,
      ...opts,
    });
  }

  createTaskComment(projectUid, taskUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tasks/${encodeURIComponent(taskUid)}/comments`,
      body,
      ...opts,
    });
  }

  listDocs(projectUid, params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.cursor) qs.set("cursor", String(params.cursor));
    if (params.limit !== undefined && params.limit !== null) qs.set("limit", String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/docs${suffix}`,
      ...opts,
    });
  }

  getDoc(projectUid, docUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/docs/${encodeURIComponent(docUid)}`,
      ...opts,
    });
  }

  readDocBlocks(projectUid, docUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/docs/${encodeURIComponent(docUid)}/blocks`,
      ...opts,
    });
  }

  createDoc(projectUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/docs`,
      body,
      ...opts,
    });
  }

  previewDocDiff(projectUid, docUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/docs/${encodeURIComponent(docUid)}/diff-preview`,
      body,
      ...opts,
    });
  }

  localEditDoc(projectUid, docUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/docs/${encodeURIComponent(docUid)}/local-edit`,
      body,
      ...opts,
    });
  }

  listDocVersions(projectUid, docUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/docs/${encodeURIComponent(docUid)}/versions`,
      ...opts,
    });
  }

  // --- T132: Structured Tables, Schema, Views, Formulas, Relations, Records, Autofill & Export ---

  listTables(projectUid, params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.cursor) qs.set("cursor", String(params.cursor));
    if (params.limit !== undefined && params.limit !== null) qs.set("limit", String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables${suffix}`,
      ...opts,
    });
  }

  createTable(projectUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables`,
      body,
      ...opts,
    });
  }

  getTableSchema(projectUid, tableUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}`,
      ...opts,
    });
  }

  createTableField(projectUid, tableUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/fields`,
      body,
      ...opts,
    });
  }

  updateTableField(projectUid, tableUid, fieldUid, body, opts = {}) {
    return this.request({
      method: "PATCH",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/fields/${encodeURIComponent(fieldUid)}`,
      body,
      ...opts,
    });
  }

  createTableRelation(projectUid, tableUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/relations`,
      body,
      ...opts,
    });
  }

  validateTableFormula(projectUid, tableUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/formulas/validate`,
      body,
      ...opts,
    });
  }

  setTableFieldFormula(projectUid, tableUid, fieldUid, body, opts = {}) {
    return this.request({
      method: "PUT",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/fields/${encodeURIComponent(fieldUid)}/formula`,
      body,
      ...opts,
    });
  }

  listTableViews(projectUid, tableUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/views`,
      ...opts,
    });
  }

  createTableView(projectUid, tableUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/views`,
      body,
      ...opts,
    });
  }

  queryTableRecords(projectUid, tableUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records/query`,
      body: body ?? {},
      ...opts,
    });
  }

  aggregateTableRecords(projectUid, tableUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records/aggregate`,
      body: body ?? {},
      ...opts,
    });
  }

  batchMutateTableRecords(projectUid, tableUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/records/batch`,
      body,
      ...opts,
    });
  }

  runTableAutofill(projectUid, tableUid, fieldUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/fields/${encodeURIComponent(fieldUid)}/autofill/run`,
      body: body ?? {},
      ...opts,
    });
  }

  exportTable(projectUid, tableUid, format = "csv", opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/tables/${encodeURIComponent(tableUid)}/export?format=${encodeURIComponent(format)}`,
      ...opts,
    });
  }

  // --- T133: Headless Workbook Operations (Zero Web Session) ---

  listWorkbooks(projectUid, params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.cursor) qs.set("cursor", String(params.cursor));
    if (params.limit !== undefined && params.limit !== null) qs.set("limit", String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks${suffix}`,
      ...opts,
    });
  }

  createWorkbook(projectUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks`,
      body,
      ...opts,
    });
  }

  listWorkbookSheets(projectUid, wbUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/sheets`,
      ...opts,
    });
  }

  createWorkbookSheet(projectUid, wbUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/sheets`,
      body: body ?? {},
      ...opts,
    });
  }

  readWorkbookRange(projectUid, wbUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/ranges/read`,
      body,
      ...opts,
    });
  }

  writeWorkbookRange(projectUid, wbUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/ranges/write`,
      body,
      ...opts,
    });
  }

  appendWorkbookRows(projectUid, wbUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/ranges/append`,
      body,
      ...opts,
    });
  }

  formatWorkbookRange(projectUid, wbUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/ranges/format`,
      body,
      ...opts,
    });
  }

  setWorkbookFormulas(projectUid, wbUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/ranges/formula`,
      body,
      ...opts,
    });
  }

  recalcWorkbook(projectUid, wbUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/recalc`,
      body: body ?? {},
      ...opts,
    });
  }

  verifyWorkbookReadback(projectUid, wbUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/verify`,
      body: body ?? {},
      ...opts,
    });
  }

  listWorkbookVersions(projectUid, wbUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/versions`,
      ...opts,
    });
  }

  saveWorkbookVersion(projectUid, wbUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/versions`,
      body: body ?? {},
      ...opts,
    });
  }

  exportWorkbook(projectUid, wbUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/workbooks/${encodeURIComponent(wbUid)}/export`,
      body,
      ...opts,
    });
  }

  // --- T134: Files, Upload/Download, Parse Progress, Execution Plans, Approvals, Runs & Restore Requests ---

  listFiles(projectUid, params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.folder_uid) qs.set("folder_uid", String(params.folder_uid));
    if (params.cursor) qs.set("cursor", String(params.cursor));
    if (params.limit !== undefined && params.limit !== null) qs.set("limit", String(params.limit));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/files${suffix}`,
      ...opts,
    });
  }

  listFileVersions(projectUid, fileUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileUid)}/versions`,
      ...opts,
    });
  }

  createFileUploadSession(projectUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/files/upload-sessions`,
      body,
      ...opts,
    });
  }

  uploadFileChunk(projectUid, sessionUid, chunkIndex, chunkBytes, opts = {}) {
    return this.request({
      method: "PUT",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/files/upload-sessions/${encodeURIComponent(sessionUid)}/chunks/${chunkIndex}`,
      rawBody: chunkBytes,
      ...opts,
    });
  }

  completeFileUpload(projectUid, sessionUid, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/files/upload-sessions/${encodeURIComponent(sessionUid)}/complete`,
      body: {},
      ...opts,
    });
  }

  downloadFile(projectUid, fileUid, versionUid = null, opts = {}) {
    const suffix = versionUid ? `?version_uid=${encodeURIComponent(versionUid)}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileUid)}/download${suffix}`,
      binary: true,
      ...opts,
    });
  }

  getFileParseStatus(projectUid, fileUid, versionUid = null, opts = {}) {
    const suffix = versionUid ? `?version_uid=${encodeURIComponent(versionUid)}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/files/${encodeURIComponent(fileUid)}/parse-status${suffix}`,
      ...opts,
    });
  }

  createChangePlan(projectUid, body, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/ai/change-plans`,
      body,
      ...opts,
    });
  }

  submitChangePlanForApproval(projectUid, planUid, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/ai/change-plans/${encodeURIComponent(planUid)}/submit-for-approval`,
      body: {},
      ...opts,
    });
  }

  getApprovalStatus(projectUid, approvalUid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/ai/approvals/${encodeURIComponent(approvalUid)}`,
      ...opts,
    });
  }

  getRunStatus(projectUid, runUid, params = {}, opts = {}) {
    const qs = new URLSearchParams();
    if (params.step_cursor) qs.set("step_cursor", String(params.step_cursor));
    if (params.step_limit !== undefined && params.step_limit !== null) qs.set("step_limit", String(params.step_limit));
    if (params.create_result_ref !== undefined) qs.set("create_result_ref", String(Boolean(params.create_result_ref)));
    if (params.result_ref_ttl_secs !== undefined) qs.set("result_ref_ttl_secs", String(params.result_ref_ttl_secs));
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/ai/runs/${encodeURIComponent(runUid)}${suffix}`,
      ...opts,
    });
  }

  cancelRun(projectUid, runUid, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/ai/runs/${encodeURIComponent(runUid)}/cancel`,
      body: {},
      ...opts,
    });
  }

  retryRun(projectUid, runUid, body = {}, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/ai/runs/${encodeURIComponent(runUid)}/retry`,
      body,
      ...opts,
    });
  }

  requestRunRestore(projectUid, runUid, body = {}, opts = {}) {
    return this.request({
      method: "POST",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/ai/runs/${encodeURIComponent(runUid)}/restore-request`,
      body,
      ...opts,
    });
  }

  listResourceVersions(projectUid, kind, uid, opts = {}) {
    return this.request({
      method: "GET",
      path: `/api/v1/ext/projects/${encodeURIComponent(projectUid)}/resources/${encodeURIComponent(kind)}/${encodeURIComponent(uid)}/versions`,
      ...opts,
    });
  }
}

function assertCheck(checks, name, condition, detail) {
  checks.push({ name, ok: Boolean(condition), detail });
  if (!condition) {
    throw new Error(`Check failed [${name}]: ${detail}`);
  }
}

/**
 * Runs the T129 live verification matrix against a running Nookrel server.
 *
 * @param {{
 *   baseUrl: string;
 *   token: string;
 *   revokedToken?: string;
 *   expiredToken?: string;
 *   mcpToken?: string;
 *   modelKey?: string;
 *   rateLimitToken?: string;
 *   checkRateLimit?: boolean;
 * }} cfg
 */
export async function verifyT129(cfg) {
  if (!cfg.token) {
    throw new Error("Missing REST Bearer token (--token or NK_REST_TOKEN)");
  }

  const client = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.token });
  const checks = [];

  // 1. OpenAPI 3.1 discovery
  const oa = await client.getOpenApi();
  assertCheck(checks, "openapi_status", oa.status === 200, `status=${oa.status}`);
  assertCheck(
    checks,
    "openapi_version_3_1",
    typeof oa.json?.openapi === "string" && oa.json.openapi.startsWith("3.1"),
    `openapi=${String(oa.json?.openapi)}`,
  );
  assertCheck(
    checks,
    "openapi_bearer_scheme",
    Boolean(oa.json?.components?.securitySchemes?.bearerAuth),
    "components.securitySchemes.bearerAuth present",
  );
  assertCheck(
    checks,
    "openapi_ext_meta_path",
    Boolean(oa.json?.paths?.["/api/v1/ext/meta"]),
    "paths['/api/v1/ext/meta'] present",
  );

  // 2. Valid REST Bearer call + tracing & rate-limit headers
  const reqId = `ec16-${crypto.randomUUID().slice(0, 8)}`;
  const meta = await client.getMeta({ requestId: reqId });
  assertCheck(checks, "valid_rest_meta", meta.status === 200, `status=${meta.status}`);
  assertCheck(checks, "meta_channel_rest", meta.json?.channel === "rest", `channel=${meta.json?.channel}`);
  assertCheck(
    checks,
    "meta_identity_fields",
    Boolean(meta.json?.agent_uid && meta.json?.token_uid),
    `agent_uid=${meta.json?.agent_uid}`,
  );
  assertCheck(
    checks,
    "tracing_request_id_header",
    Boolean(meta.headers["x-request-id"]),
    `x-request-id=${meta.headers["x-request-id"]}`,
  );
  assertCheck(
    checks,
    "rate_limit_headers_present",
    Boolean(
      meta.headers["x-ratelimit-limit"] &&
        meta.headers["x-ratelimit-remaining"] !== undefined &&
        meta.headers["x-ratelimit-reset"],
    ),
    `limit=${meta.headers["x-ratelimit-limit"]} rem=${meta.headers["x-ratelimit-remaining"]}`,
  );

  // 3. Missing, malformed, invalid, and cookie-only rejections
  const noAuth = await client.getMeta({ token: null });
  assertCheck(checks, "missing_bearer_401", noAuth.status === 401, `status=${noAuth.status}`);

  const malformed = await client.getMeta({ rawAuthorization: "Basic dXNlcjpwYXNz" });
  assertCheck(checks, "malformed_bearer_401", malformed.status === 401, `status=${malformed.status}`);

  const badTok = await client.getMeta({ token: `invalid-${crypto.randomUUID()}` });
  assertCheck(checks, "invalid_bearer_401", badTok.status === 401, `status=${badTok.status}`);

  const cookieOnly = await client.getMeta({
    token: null,
    extraHeaders: { Cookie: "nookrel_session=synthetic-cookie-must-not-work" },
  });
  assertCheck(
    checks,
    "web_cookie_rejected",
    cookieOnly.status === 401 || cookieOnly.status === 403,
    `status=${cookieOnly.status}`,
  );

  // 4. Optional revoked / expired / wrong-channel tokens
  if (cfg.revokedToken) {
    const rev = await client.getMeta({ token: cfg.revokedToken });
    assertCheck(
      checks,
      "revoked_token_401",
      rev.status === 401 && (rev.json?.code === "TOKEN_REVOKED" || rev.json?.code === "UNAUTHORIZED"),
      `status=${rev.status} code=${rev.json?.code}`,
    );
  }
  if (cfg.expiredToken) {
    const exp = await client.getMeta({ token: cfg.expiredToken });
    assertCheck(
      checks,
      "expired_token_401",
      exp.status === 401 && (exp.json?.code === "TOKEN_EXPIRED" || exp.json?.code === "UNAUTHORIZED"),
      `status=${exp.status} code=${exp.json?.code}`,
    );
  }
  if (cfg.mcpToken) {
    const mcp = await client.getMeta({ token: cfg.mcpToken });
    assertCheck(
      checks,
      "mcp_token_on_rest_403_channel_mismatch",
      mcp.status === 403 && mcp.json?.code === "CHANNEL_MISMATCH",
      `status=${mcp.status} code=${mcp.json?.code}`,
    );
  }
  if (cfg.modelKey) {
    const mk = await client.getMeta({ token: cfg.modelKey });
    assertCheck(
      checks,
      "model_key_on_rest_403_channel_mismatch",
      mk.status === 403 && mk.json?.code === "CHANNEL_MISMATCH",
      `status=${mk.status} code=${mk.json?.code}`,
    );
  }

  // Resolve cursor endpoint (/api/v1/ext/projects primary, /api/v1/ext/ping-items fallback)
  let cursorPath = "/api/v1/ext/projects";
  const probeCursor = await client.listCursorPage(cursorPath, { limit: 1 });
  if (probeCursor.status === 404) {
    cursorPath = "/api/v1/ext/ping-items";
  }

  // 5. Bilingual error responses (zh-CN vs en) with stable code/message_id/retryable/request_id
  const errZh = await client.listCursorPage(cursorPath, { limit: 0 }, { locale: "zh-CN" });
  const errEn = await client.listCursorPage(cursorPath, { limit: 0 }, { locale: "en" });
  assertCheck(checks, "bilingual_err_status_400", errZh.status === 400 && errEn.status === 400, `zh=${errZh.status} en=${errEn.status}`);
  assertCheck(
    checks,
    "bilingual_stable_codes",
    Boolean(errZh.json?.code) &&
      errZh.json?.code === errEn.json?.code &&
      Boolean(errZh.json?.message_id) &&
      errZh.json?.message_id === errEn.json?.message_id &&
      typeof errZh.json?.retryable === "boolean" &&
      Boolean(errZh.json?.request_id),
    `code=${errZh.json?.code} message_id=${errZh.json?.message_id}`,
  );
  assertCheck(
    checks,
    "bilingual_localized_messages",
    errZh.json?.message !== errEn.json?.message && /[\u4e00-\u9fff]/.test(String(errZh.json?.message || "")),
    `zh="${errZh.json?.message}" en="${errEn.json?.message}"`,
  );

  // 6. Cursor pagination boundaries
  const seenIds = new Set();
  let cursor = null;
  let pages = 0;
  let hasMore = true;
  while (hasMore && pages < 50) {
    const pageResp = await client.listCursorPage(cursorPath, { limit: 2, cursor });
    assertCheck(checks, `cursor_page_${pages + 1}_status`, pageResp.status === 200, `status=${pageResp.status}`);
    const items = Array.isArray(pageResp.json?.items) ? pageResp.json.items : [];
    assertCheck(checks, `cursor_page_${pages + 1}_limit`, items.length <= 2, `len=${items.length}`);
    for (const item of items) {
      const id = String(item?.project_uid ?? item?.id ?? item?.item_uid ?? JSON.stringify(item));
      assertCheck(checks, `cursor_no_dup_${id}`, !seenIds.has(id), `duplicate=${id}`);
      seenIds.add(id);
    }
    hasMore = Boolean(pageResp.json?.has_more);
    cursor = pageResp.json?.next_cursor ?? null;
    pages += 1;
  }
  assertCheck(checks, "cursor_terminates_cleanly", !hasMore && cursor === null, `pages=${pages} items=${seenIds.size}`);

  const badCursor = await client.listCursorPage(cursorPath, { cursor: "!!!not-a-valid-cursor!!!" });
  assertCheck(checks, "invalid_cursor_400", badCursor.status === 400, `status=${badCursor.status}`);

  const overLimit = await client.listCursorPage(cursorPath, { limit: 500 });
  assertCheck(checks, "over_limit_400", overLimit.status === 400, `status=${overLimit.status}`);

  // 7. Idempotency replay & conflict
  const idemKey = `ec16-idem-${crypto.randomUUID()}`;
  const firstEcho = await client.echoIdempotent({ tag: "t129", seq: 1 }, idemKey);
  assertCheck(checks, "idempotency_first_200", firstEcho.status === 200, `status=${firstEcho.status}`);
  const firstEchoUid = firstEcho.json?.echo_uid;
  assertCheck(checks, "idempotency_echo_uid", Boolean(firstEchoUid), `echo_uid=${firstEchoUid}`);

  const replayEcho = await client.echoIdempotent({ tag: "t129", seq: 1 }, idemKey);
  assertCheck(
    checks,
    "idempotency_replay_200_same_uid",
    replayEcho.status === 200 &&
      replayEcho.json?.echo_uid === firstEchoUid &&
      (replayEcho.headers["x-idempotency-replayed"] === "true" || replayEcho.json?.replayed === true),
    `status=${replayEcho.status} uid=${replayEcho.json?.echo_uid} hdr=${replayEcho.headers["x-idempotency-replayed"]}`,
  );

  const conflictEcho = await client.echoIdempotent({ tag: "t129", seq: 2 }, idemKey);
  assertCheck(
    checks,
    "idempotency_conflict_409",
    conflictEcho.status === 409 && conflictEcho.json?.code === "IDEMPOTENCY_KEY_CONFLICT",
    `status=${conflictEcho.status} code=${conflictEcho.json?.code}`,
  );

  const missingIdem = await client.echoIdempotent({ tag: "t129", seq: 3 }, null);
  assertCheck(checks, "idempotency_missing_key_400", missingIdem.status === 400, `status=${missingIdem.status}`);

  // 8. Rate-limit 429 burst check (opt-in via --check-rate-limit or dedicated --rate-limit-token)
  if (cfg.checkRateLimit || cfg.rateLimitToken) {
    const rlClient = new NookrelRestClient({
      baseUrl: cfg.baseUrl,
      token: cfg.rateLimitToken || cfg.token,
    });
    const probe = await rlClient.getMeta();
    const limitNum = Number(probe.headers["x-ratelimit-limit"] || "60");
    const maxAttempts = Math.min(Math.max(limitNum + 10, 20), 250);
    let hit429 = null;
    for (let i = 0; i < maxAttempts; i += 1) {
      const r = await rlClient.getMeta();
      if (r.status === 429) {
        hit429 = r;
        break;
      }
    }
    assertCheck(
      checks,
      "rate_limit_429_triggered",
      Boolean(hit429) &&
        hit429.json?.code === "RATE_LIMITED" &&
        hit429.json?.retryable === true &&
        Boolean(hit429.headers["retry-after"]),
      hit429
        ? `status=429 code=${hit429.json?.code} retry-after=${hit429.headers["retry-after"]}`
        : `not triggered within ${maxAttempts} requests`,
    );
  }

  return {
    ok: true,
    base_url: client.baseUrl,
    token_redacted: redactSecret(cfg.token),
    total_checks: checks.length,
    checks,
  };
}

/**
 * Runs the T130 live verification matrix against a running Nookrel server:
 * Projects, unauthorized 404 zero-leak, Search, Progress, Activity, and all 3
 * independent Agent `can_create_project` flows + self-approval block.
 *
 * @param {{
 *   baseUrl: string;
 *   token: string;
 *   authorizedProject?: string;
 *   unauthorizedProject?: string;
 *   searchQuery?: string;
 *   canarySecret?: string;
 *   noCreateToken?: string;
 *   createToken?: string;
 *   ownerUserUid?: string;
 *   humanCookie?: string;
 *   humanCsrf?: string;
 * }} cfg
 */
export async function verifyT130(cfg) {
  if (!cfg.token) {
    throw new Error("Missing REST Bearer token (--token or NK_REST_TOKEN)");
  }

  const client = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.token });
  const checks = [];

  // 1. OpenAPI 3.1 includes T130 paths
  const oa = await client.getOpenApi();
  assertCheck(checks, "t130_openapi_200", oa.status === 200, `status=${oa.status}`);
  for (const p of [
    "/api/v1/ext/projects/{project_uid}",
    "/api/v1/ext/search",
    "/api/v1/ext/projects/{project_uid}/progress",
    "/api/v1/ext/projects/{project_uid}/activity",
    "/api/v1/ext/projects/creation-requests",
  ]) {
    assertCheck(checks, `t130_openapi_path_${p}`, Boolean(oa.json?.paths?.[p]), `path=${p}`);
  }

  // 2. Authorized project discovery + unauthorized 404 zero-leak
  const projList = await client.listProjects({ limit: 20 });
  assertCheck(checks, "t130_list_projects_200", projList.status === 200, `status=${projList.status}`);
  const listedProjects = Array.isArray(projList.json?.items) ? projList.json.items : [];
  const authProjUid = cfg.authorizedProject || listedProjects[0]?.project_uid || "";
  assertCheck(checks, "t130_has_authorized_project", Boolean(authProjUid), `project_uid=${authProjUid}`);

  const unauthProjUid = cfg.unauthorizedProject || `prj-unauth-${crypto.randomUUID().slice(0, 8)}`;
  assertCheck(
    checks,
    "t130_unauth_excluded_from_list",
    !listedProjects.some((p) => p?.project_uid === unauthProjUid),
    `unauth=${unauthProjUid}`,
  );

  const authProjRes = await client.getProject(authProjUid);
  assertCheck(
    checks,
    "t130_get_authorized_project_200",
    authProjRes.status === 200 && authProjRes.json?.project?.project_uid === authProjUid,
    `status=${authProjRes.status}`,
  );

  const unauthProjRes = await client.getProject(unauthProjUid);
  assertCheck(
    checks,
    "t130_get_unauthorized_project_404",
    unauthProjRes.status === 404 && unauthProjRes.json?.code === "NOT_FOUND",
    `status=${unauthProjRes.status} code=${unauthProjRes.json?.code}`,
  );

  // 3. Search strictly scoped to authorized projects & zero canary/sensitive leaks
  const queryText = cfg.searchQuery || "a";
  const searchRes = await client.search({ q: queryText, limit: 20 });
  assertCheck(checks, "t130_search_200", searchRes.status === 200, `status=${searchRes.status}`);
  const hits = Array.isArray(searchRes.json?.items) ? searchRes.json.items : [];
  assertCheck(
    checks,
    "t130_search_no_unauth_hits",
    !hits.some((h) => h?.project_uid === unauthProjUid),
    `hits=${hits.length}`,
  );
  if (cfg.canarySecret) {
    assertCheck(
      checks,
      "t130_search_no_canary_leak",
      !JSON.stringify(hits).includes(cfg.canarySecret),
      "canary absent from search hits",
    );
  }
  const unauthSearchRes = await client.search({ q: queryText, project_uid: unauthProjUid });
  assertCheck(
    checks,
    "t130_search_unauth_project_404",
    unauthSearchRes.status === 404,
    `status=${unauthSearchRes.status}`,
  );

  // 4. Project progress (authorized 200, unauthorized 404)
  const progRes = await client.getProjectProgress(authProjUid, { due_soon_days: 7 });
  assertCheck(
    checks,
    "t130_progress_200",
    progRes.status === 200 && Boolean(progRes.json?.progress),
    `status=${progRes.status}`,
  );
  const unauthProgRes = await client.getProjectProgress(unauthProjUid);
  assertCheck(checks, "t130_progress_unauth_404", unauthProgRes.status === 404, `status=${unauthProgRes.status}`);

  // 5. Project activity (cursor-paginated, zero audit_logs leak, unauthorized 404)
  const actRes = await client.listProjectActivity(authProjUid, { limit: 2 });
  assertCheck(
    checks,
    "t130_activity_200",
    actRes.status === 200 && Array.isArray(actRes.json?.items),
    `status=${actRes.status}`,
  );
  const unauthActRes = await client.listProjectActivity(unauthProjUid);
  assertCheck(checks, "t130_activity_unauth_404", unauthActRes.status === 404, `status=${unauthActRes.status}`);

  // 6. Case A: Agent WITHOUT can_create_project -> 403 PROJECT_CREATE_FORBIDDEN
  if (cfg.noCreateToken) {
    const noCreateClient = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.noCreateToken });
    const deniedRes = await noCreateClient.createProjectRequest(
      {
        name: `T130-Denied-${crypto.randomUUID().slice(0, 6)}`,
        description: "must be rejected",
        owner_user_uid: cfg.ownerUserUid || undefined,
      },
      `t130-deny-${crypto.randomUUID()}`,
    );
    assertCheck(
      checks,
      "t130_case_a_no_create_403",
      deniedRes.status === 403 && deniedRes.json?.code === "PROJECT_CREATE_FORBIDDEN",
      `status=${deniedRes.status} code=${deniedRes.json?.code}`,
    );
  }

  // 7. Case B & Case C: Agent WITH can_create_project -> pending request, self-approve blocked, human confirmation
  const createTok = cfg.createToken || cfg.token;
  const createClient = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: createTok });
  const createMeta = await createClient.getMeta();
  if (createMeta.status === 200 && createMeta.json?.can_create_project) {
    const idemB = `t130-caseb-${crypto.randomUUID()}`;
    const reqB = await createClient.createProjectRequest(
      {
        name: `T130-NoJoin-${crypto.randomUUID().slice(0, 6)}`,
        description: "Case B create-right-only",
        owner_user_uid: cfg.ownerUserUid || undefined,
      },
      idemB,
    );
    assertCheck(
      checks,
      "t130_case_b_request_201_pending",
      reqB.status === 201 &&
        reqB.json?.request?.status === "pending_human_confirmation" &&
        !reqB.json?.request?.created_project_uid,
      `status=${reqB.status} req_status=${reqB.json?.request?.status}`,
    );
    const reqBUid = reqB.json?.request?.request_uid;

    // Replay same Idempotency-Key -> identical request_uid
    const reqBReplay = await createClient.createProjectRequest(
      {
        name: reqB.json?.request?.name,
        description: "Case B create-right-only",
        owner_user_uid: cfg.ownerUserUid || undefined,
      },
      idemB,
    );
    assertCheck(
      checks,
      "t130_case_b_idempotent_replay",
      (reqBReplay.status === 200 || reqBReplay.status === 201) &&
        reqBReplay.json?.request?.request_uid === reqBUid,
      `status=${reqBReplay.status} uid=${reqBReplay.json?.request?.request_uid}`,
    );

    // Agent self-approval MUST be blocked!
    const selfApprove = await createClient.request({
      method: "POST",
      path: `/api/v1/projects/creation-requests/${encodeURIComponent(reqBUid)}/approve`,
      body: { grant_agent_access: true, agent_role: "editor", granted_actions: ["read"] },
    });
    assertCheck(
      checks,
      "t130_agent_self_approval_blocked",
      selfApprove.status === 401 || selfApprove.status === 403,
      `status=${selfApprove.status}`,
    );

    // Human confirms Case B (grant_agent_access=false) & Case C (grant_agent_access=true)
    if (cfg.humanCookie && cfg.humanCsrf) {
      const origin = new URL(cfg.baseUrl).origin;
      const humanHeaders = {
        Cookie: cfg.humanCookie,
        "X-CSRF-Token": cfg.humanCsrf,
        Origin: origin,
      };
      const approveB = await createClient.request({
        method: "POST",
        path: `/api/v1/projects/creation-requests/${encodeURIComponent(reqBUid)}/approve`,
        token: null,
        extraHeaders: humanHeaders,
        body: { grant_agent_access: false },
      });
      assertCheck(
        checks,
        "t130_case_b_human_approve_200",
        approveB.status === 200 && Boolean(approveB.json?.request?.created_project_uid),
        `status=${approveB.status}`,
      );
      const projBUid = approveB.json?.request?.created_project_uid;
      const probeB = await createClient.getProject(projBUid);
      assertCheck(
        checks,
        "t130_case_b_agent_zero_access_404",
        probeB.status === 404,
        `status=${probeB.status} proj=${projBUid}`,
      );

      // Case C: approved join with explicit minimal granted_actions
      const reqC = await createClient.createProjectRequest(
        {
          name: `T130-ApprovedJoin-${crypto.randomUUID().slice(0, 6)}`,
          description: "Case C approved join",
          owner_user_uid: cfg.ownerUserUid || undefined,
          requested_agent_scope: { role: "viewer", actions: ["read"] },
        },
        `t130-casec-${crypto.randomUUID()}`,
      );
      assertCheck(checks, "t130_case_c_request_201", reqC.status === 201, `status=${reqC.status}`);
      const reqCUid = reqC.json?.request?.request_uid;
      const approveC = await createClient.request({
        method: "POST",
        path: `/api/v1/projects/creation-requests/${encodeURIComponent(reqCUid)}/approve`,
        token: null,
        extraHeaders: humanHeaders,
        body: { grant_agent_access: true, agent_role: "viewer", granted_actions: ["read"] },
      });
      assertCheck(
        checks,
        "t130_case_c_human_approve_200",
        approveC.status === 200 && Boolean(approveC.json?.request?.created_project_uid),
        `status=${approveC.status}`,
      );
      const projCUid = approveC.json?.request?.created_project_uid;
      const probeC = await createClient.getProject(projCUid);
      assertCheck(
        checks,
        "t130_case_c_agent_approved_access_200",
        probeC.status === 200 && probeC.json?.project?.project_uid === projCUid,
        `status=${probeC.status} proj=${projCUid}`,
      );
    }
  }

  return {
    ok: true,
    base_url: client.baseUrl,
    token_redacted: redactSecret(cfg.token),
    total_checks: checks.length,
    checks,
  };
}

/**
 * Runs the T131 live verification matrix against a running Nookrel server:
 * Tasks CRUD, comments, normal complete, Agent-assigned task complete 409,
 * block-scoped doc create/read-blocks/diff-preview/local-edit/versions,
 * stale expected_version 409 no-overwrite, and rejected/unapproved zero-write.
 *
 * @param {{
 *   baseUrl: string;
 *   token: string;
 *   projectUid?: string;
 *   preauthUid?: string;
 *   agentTaskUid?: string;
 *   rejectedApprovalUid?: string;
 *   unapprovedToken?: string;
 * }} cfg
 */
export async function verifyT131(cfg) {
  if (!cfg.token) {
    throw new Error("Missing REST Bearer token (--token or NK_REST_TOKEN)");
  }
  const client = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.token });
  const checks = [];
  const authExtras = cfg.preauthUid ? { preauth_uid: cfg.preauthUid } : {};

  // 1. OpenAPI 3.1 includes T131 task & doc paths
  const oa = await client.getOpenApi();
  assertCheck(checks, "t131_openapi_200", oa.status === 200, `status=${oa.status}`);
  for (const p of [
    "/api/v1/ext/projects/{project_uid}/tasks",
    "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}",
    "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/complete",
    "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/comments",
    "/api/v1/ext/projects/{project_uid}/docs",
    "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/blocks",
    "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/diff-preview",
    "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/local-edit",
    "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/versions",
  ]) {
    assertCheck(checks, `t131_openapi_path_${p}`, Boolean(oa.json?.paths?.[p]), `path=${p}`);
  }

  // Resolve target authorized project
  let projectUid = cfg.projectUid || "";
  if (!projectUid) {
    const pList = await client.listProjects({ limit: 5 });
    assertCheck(checks, "t131_discover_project_200", pList.status === 200, `status=${pList.status}`);
    projectUid = pList.json?.items?.[0]?.project_uid || "";
  }
  assertCheck(checks, "t131_has_project_uid", Boolean(projectUid), `project_uid=${projectUid}`);

  // 2. Task create -> readback -> update -> stale 409 no-overwrite -> comment -> normal complete
  const tag = crypto.randomUUID().slice(0, 6);
  const createdTask = await client.createTask(projectUid, {
    title: `T131 Task ${tag}`,
    description: "Initial description",
    priority: "medium",
    status: "todo",
    ...authExtras,
  });
  assertCheck(
    checks,
    "t131_task_create_201",
    createdTask.status === 201 && Boolean(createdTask.json?.task?.task_uid),
    `status=${createdTask.status}`,
  );
  const taskUid = createdTask.json.task.task_uid;
  const v1 = createdTask.json.task.version;

  const taskRead1 = await client.getTask(projectUid, taskUid);
  assertCheck(
    checks,
    "t131_task_readback_v1",
    taskRead1.status === 200 && taskRead1.json?.task?.title === `T131 Task ${tag}`,
    `status=${taskRead1.status}`,
  );

  const taskUpd = await client.updateTask(projectUid, taskUid, {
    expected_version: v1,
    title: `T131 Task Updated ${tag}`,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t131_task_update_200",
    taskUpd.status === 200 && taskUpd.json?.task?.version > v1,
    `status=${taskUpd.status} ver=${taskUpd.json?.task?.version}`,
  );
  const v2 = taskUpd.json.task.version;

  // Stale expected_version MUST fail 409 VERSION_CONFLICT without overwriting!
  const staleTaskUpd = await client.updateTask(projectUid, taskUid, {
    expected_version: v1,
    title: `STALE_OVERWRITE_${tag}`,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t131_task_stale_409_conflict",
    staleTaskUpd.status === 409 && staleTaskUpd.json?.code === "VERSION_CONFLICT",
    `status=${staleTaskUpd.status} code=${staleTaskUpd.json?.code}`,
  );
  const taskReadAfterStale = await client.getTask(projectUid, taskUid);
  assertCheck(
    checks,
    "t131_task_stale_no_overwrite",
    taskReadAfterStale.json?.task?.title === `T131 Task Updated ${tag}` &&
      taskReadAfterStale.json?.task?.version === v2,
    `title=${taskReadAfterStale.json?.task?.title} ver=${taskReadAfterStale.json?.task?.version}`,
  );

  // Task comments create + readback
  const cmtCreate = await client.createTaskComment(projectUid, taskUid, {
    body: `T131 comment ${tag}`,
    ...authExtras,
  });
  assertCheck(checks, "t131_comment_create_201", cmtCreate.status === 201, `status=${cmtCreate.status}`);
  const cmtList = await client.listTaskComments(projectUid, taskUid, { limit: 20 });
  assertCheck(
    checks,
    "t131_comment_readback",
    cmtList.status === 200 &&
      Array.isArray(cmtList.json?.items) &&
      cmtList.json.items.some((c) => String(c?.body || "").includes(tag)),
    `status=${cmtList.status} count=${cmtList.json?.items?.length}`,
  );

  // Normal task complete -> 200 done
  const doneRes = await client.completeTask(projectUid, taskUid, {
    expected_version: v2,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t131_normal_task_complete_200",
    doneRes.status === 200 && doneRes.json?.task?.status === "done",
    `status=${doneRes.status} task_status=${doneRes.json?.task?.status}`,
  );

  // 3. Agent-assigned task complete MUST be rejected 409 AGENT_TASK_REQUIRES_DELIVERY_FLOW!
  let agentTaskUid = cfg.agentTaskUid || "";
  let agentTaskVersion = 1;
  if (!agentTaskUid) {
    const listed = await client.listTasks(projectUid, { limit: 50 });
    const found = (listed.json?.items || []).find((t) => t?.assignee_kind === "agent");
    if (found) {
      agentTaskUid = found.task_uid;
      agentTaskVersion = found.version ?? 1;
    }
  } else {
    const got = await client.getTask(projectUid, agentTaskUid);
    if (got.status === 200) agentTaskVersion = got.json?.task?.version ?? 1;
  }
  if (agentTaskUid) {
    const blockedComplete = await client.completeTask(projectUid, agentTaskUid, {
      expected_version: agentTaskVersion,
      ...authExtras,
    });
    assertCheck(
      checks,
      "t131_agent_task_complete_409_delivery_flow",
      blockedComplete.status === 409 &&
        blockedComplete.json?.code === "AGENT_TASK_REQUIRES_DELIVERY_FLOW",
      `status=${blockedComplete.status} code=${blockedComplete.json?.code}`,
    );
  }

  // 4. Rejected / unapproved write -> 403 APPROVAL_REQUIRED & zero writes
  if (cfg.rejectedApprovalUid) {
    const rejRes = await client.createTask(projectUid, {
      title: `T131 Rejected ${tag}`,
      description: "must not be written",
      priority: "low",
      status: "todo",
      approval_uid: cfg.rejectedApprovalUid,
    });
    assertCheck(
      checks,
      "t131_rejected_approval_403_zero_write",
      rejRes.status === 403 && rejRes.json?.code === "APPROVAL_REQUIRED",
      `status=${rejRes.status} code=${rejRes.json?.code}`,
    );
  }
  if (cfg.unapprovedToken) {
    const unappClient = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.unapprovedToken });
    const unappRes = await unappClient.createTask(projectUid, {
      title: `T131 Unapproved ${tag}`,
      description: "must not be written",
      priority: "low",
      status: "todo",
    });
    assertCheck(
      checks,
      "t131_unapproved_write_403_zero_write",
      unappRes.status === 403 && unappRes.json?.code === "APPROVAL_REQUIRED",
      `status=${unappRes.status} code=${unappRes.json?.code}`,
    );
  }

  // 5. Block-scoped Document create -> read blocks -> zero-write diff-preview -> local-edit -> stale 409 -> versions
  const docCreate = await client.createDoc(projectUid, {
    title: `T131 Doc ${tag}`,
    blocks: [
      { block_type: "paragraph", content: [{ type: "text", text: `Intro block ${tag}` }] },
      { block_type: "paragraph", content: [{ type: "text", text: `Untouched invariant ${tag}` }] },
    ],
    ...authExtras,
  });
  assertCheck(
    checks,
    "t131_doc_create_201",
    docCreate.status === 201 && Boolean(docCreate.json?.doc?.doc_uid),
    `status=${docCreate.status}`,
  );
  const docUid = docCreate.json.doc.doc_uid;
  const docV1 = docCreate.json.doc.current_version ?? docCreate.json.doc.version ?? 1;

  const blocks1 = await client.readDocBlocks(projectUid, docUid);
  assertCheck(
    checks,
    "t131_doc_read_blocks_200",
    blocks1.status === 200 && Array.isArray(blocks1.json?.blocks) && blocks1.json.blocks.length >= 2,
    `status=${blocks1.status} count=${blocks1.json?.blocks?.length}`,
  );
  const b0 = blocks1.json.blocks[0];
  const b1 = blocks1.json.blocks[1];
  const editOps = [
    {
      op: "update",
      block_uid: b0.block_uid,
      block_type: "paragraph",
      content: [{ type: "text", text: `Edited intro ${tag}` }],
    },
  ];

  // Diff preview MUST NOT write!
  const diffRes = await client.previewDocDiff(projectUid, docUid, {
    expected_version: docV1,
    ops: editOps,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t131_doc_diff_preview_200",
    diffRes.status === 200 && Boolean(diffRes.json?.diff),
    `status=${diffRes.status}`,
  );
  const docAfterDiff = await client.getDoc(projectUid, docUid);
  assertCheck(
    checks,
    "t131_doc_diff_zero_write",
    (docAfterDiff.json?.doc?.current_version ?? docAfterDiff.json?.doc?.version) === docV1,
    `ver=${docAfterDiff.json?.doc?.current_version ?? docAfterDiff.json?.doc?.version}`,
  );

  // Local edit updates ONLY b0, preserves b1 verbatim
  const editRes = await client.localEditDoc(projectUid, docUid, {
    expected_version: docV1,
    ops: editOps,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t131_doc_local_edit_200",
    editRes.status === 200 &&
      (editRes.json?.doc?.current_version ?? editRes.json?.doc?.version) > docV1,
    `status=${editRes.status}`,
  );
  const blocks2 = await client.readDocBlocks(projectUid, docUid);
  const b0After = (blocks2.json?.blocks || []).find((b) => b.block_uid === b0.block_uid);
  const b1After = (blocks2.json?.blocks || []).find((b) => b.block_uid === b1.block_uid);
  assertCheck(
    checks,
    "t131_doc_untouched_block_preserved",
    Boolean(b0After && b1After) &&
      JSON.stringify(b0After.content).includes(`Edited intro ${tag}`) &&
      JSON.stringify(b1After.content) === JSON.stringify(b1.content) &&
      (b1.content_hash ? b1After.content_hash === b1.content_hash : true),
    `b1_uid=${b1.block_uid}`,
  );

  // Stale expected_version on local-edit -> 409 VERSION_CONFLICT
  const staleDocEdit = await client.localEditDoc(projectUid, docUid, {
    expected_version: docV1,
    ops: editOps,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t131_doc_stale_409_conflict",
    staleDocEdit.status === 409 && staleDocEdit.json?.code === "VERSION_CONFLICT",
    `status=${staleDocEdit.status} code=${staleDocEdit.json?.code}`,
  );

  // Versions readback
  const versRes = await client.listDocVersions(projectUid, docUid);
  assertCheck(
    checks,
    "t131_doc_versions_200",
    versRes.status === 200 && Array.isArray(versRes.json?.versions) && versRes.json.versions.length >= 2,
    `status=${versRes.status} count=${versRes.json?.versions?.length}`,
  );

  return {
    ok: true,
    base_url: client.baseUrl,
    token_redacted: redactSecret(cfg.token),
    total_checks: checks.length,
    checks,
  };
}

/**
 * Runs the T132 live verification matrix against a running Nookrel server:
 * Table schema, fields, relations, formulas, views, stable-ID record batch/query/aggregate,
 * sensitive-column redaction parity, autofill, CSV/JSON export, and deny checks.
 *
 * @param {{
 *   baseUrl: string;
 *   token: string;
 *   projectUid?: string;
 *   preauthUid?: string;
 *   noSchemaToken?: string;
 *   noExportToken?: string;
 *   unapprovedToken?: string;
 *   sensitiveTableUid?: string;
 *   sensitiveCanary?: string;
 *   autofillTableUid?: string;
 *   autofillFieldUid?: string;
 * }} cfg
 */
export async function verifyT132(cfg) {
  if (!cfg.token) {
    throw new Error("Missing REST Bearer token (--token or NK_REST_TOKEN)");
  }
  const client = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.token });
  const checks = [];
  const authExtras = cfg.preauthUid ? { preauth_uid: cfg.preauthUid } : {};

  // 1. OpenAPI 3.1 includes all T132 table paths
  const oa = await client.getOpenApi();
  assertCheck(checks, "t132_openapi_200", oa.status === 200, `status=${oa.status}`);
  for (const p of [
    "/api/v1/ext/projects/{project_uid}/tables",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/relations",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/formulas/validate",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/formula",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/views",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/query",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/aggregate",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/batch",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/autofill/run",
    "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/export",
  ]) {
    assertCheck(checks, `t132_openapi_path_${p}`, Boolean(oa.json?.paths?.[p]), `path=${p}`);
  }

  let projectUid = cfg.projectUid || "";
  if (!projectUid) {
    const pList = await client.listProjects({ limit: 5 });
    assertCheck(checks, "t132_discover_project_200", pList.status === 200, `status=${pList.status}`);
    projectUid = pList.json?.items?.[0]?.project_uid || "";
  }
  assertCheck(checks, "t132_has_project_uid", Boolean(projectUid), `project_uid=${projectUid}`);

  // 2. Create Vendors & Assets tables + field CRUD + relation + formula + view
  const tag = crypto.randomUUID().slice(0, 6);
  const vendorCreate = await client.createTable(projectUid, {
    name: `T132Vendors-${tag}`,
    description: "Vendor directory",
    fields: [{ name: "供应商名称", field_type: "text", is_primary: true }],
    ...authExtras,
  });
  assertCheck(
    checks,
    "t132_create_vendor_table_201",
    vendorCreate.status === 201 && Boolean(vendorCreate.json?.table?.table_uid),
    `status=${vendorCreate.status}`,
  );
  const vendorTableUid = vendorCreate.json.table.table_uid;

  const assetCreate = await client.createTable(projectUid, {
    name: `T132Assets-${tag}`,
    description: "Asset table",
    fields: [
      { name: "名称", field_type: "text", is_primary: true },
      { name: "月费", field_type: "currency", config: { default_currency: "USD", scale: 2, rounding: "half_up" } },
      { name: "数量", field_type: "integer" },
      { name: "年费公式", field_type: "formula" },
    ],
    ...authExtras,
  });
  assertCheck(
    checks,
    "t132_create_asset_table_201",
    assetCreate.status === 201 && Boolean(assetCreate.json?.table?.table_uid),
    `status=${assetCreate.status}`,
  );
  const assetTable = assetCreate.json.table;
  const assetTableUid = assetTable.table_uid;
  const fields = assetTable.fields || [];
  const nameFid = fields.find((f) => f.name === "名称")?.field_uid;
  const feeFid = fields.find((f) => f.name === "月费")?.field_uid;
  const qtyFid = fields.find((f) => f.name === "数量")?.field_uid;
  const formulaFid = fields.find((f) => f.name === "年费公式")?.field_uid;
  assertCheck(checks, "t132_schema_field_uids", Boolean(nameFid && feeFid && qtyFid && formulaFid), "all field_uids present");

  const schemaGet = await client.getTableSchema(projectUid, assetTableUid);
  assertCheck(checks, "t132_get_schema_200", schemaGet.status === 200, `status=${schemaGet.status}`);

  const addField = await client.createTableField(projectUid, assetTableUid, {
    name: "备注",
    field_type: "text",
    ...authExtras,
  });
  assertCheck(checks, "t132_create_field_201", addField.status === 201 && Boolean(addField.json?.field?.field_uid), `status=${addField.status}`);
  const noteFid = addField.json.field.field_uid;

  const patchField = await client.updateTableField(projectUid, assetTableUid, noteFid, {
    description: `Updated note ${tag}`,
    ...authExtras,
  });
  assertCheck(checks, "t132_patch_field_200", patchField.status === 200, `status=${patchField.status}`);

  const relRes = await client.createTableRelation(projectUid, assetTableUid, {
    name: "关联供应商",
    target_table_uid: vendorTableUid,
    cardinality: "many_to_one",
    ...authExtras,
  });
  assertCheck(checks, "t132_create_relation_201", relRes.status === 201, `status=${relRes.status}`);

  const valFormula = await client.validateTableFormula(projectUid, assetTableUid, {
    expression: `{${qtyFid}} * 12`,
    field_uid: formulaFid,
  });
  assertCheck(checks, "t132_validate_formula_200", valFormula.status === 200 && valFormula.json?.validation?.valid === true, `status=${valFormula.status}`);

  const setFormula = await client.setTableFieldFormula(projectUid, assetTableUid, formulaFid, {
    expression: `{${qtyFid}} * 12`,
    ...authExtras,
  });
  assertCheck(checks, "t132_set_formula_200", setFormula.status === 200, `status=${setFormula.status}`);

  const circularFormula = await client.setTableFieldFormula(projectUid, assetTableUid, formulaFid, {
    expression: `{${formulaFid}} + 1`,
    ...authExtras,
  });
  assertCheck(checks, "t132_circular_formula_400", circularFormula.status === 400, `status=${circularFormula.status}`);

  const viewCreate = await client.createTableView(projectUid, assetTableUid, {
    name: `T132Grid-${tag}`,
    view_type: "grid",
    ...authExtras,
  });
  assertCheck(checks, "t132_create_view_201", viewCreate.status === 201, `status=${viewCreate.status}`);
  const viewList = await client.listTableViews(projectUid, assetTableUid);
  assertCheck(checks, "t132_list_views_200", viewList.status === 200 && (viewList.json?.views?.length || 0) >= 1, `status=${viewList.status}`);

  // 3. Batch create/update records by stable record_uid/field_uid + query + aggregate + export
  const batchCreate = await client.batchMutateTableRecords(projectUid, assetTableUid, {
    ops: [
      { op: "create", values: { [nameFid]: `NodeA-${tag}`, [feeFid]: { amount: "100.00", currency: "USD" }, [qtyFid]: 2 } },
      { op: "create", values: { [nameFid]: `NodeB-${tag}`, [feeFid]: { amount: "250.00", currency: "CNY" }, [qtyFid]: 3 } },
    ],
    ...authExtras,
  });
  assertCheck(checks, "t132_batch_create_200", batchCreate.status === 200, `status=${batchCreate.status}`);

  const queryRes = await client.queryTableRecords(projectUid, assetTableUid, { limit: 20 });
  assertCheck(
    checks,
    "t132_query_records_200",
    queryRes.status === 200 && (queryRes.json?.records?.length || queryRes.json?.items?.length || 0) >= 2,
    `status=${queryRes.status}`,
  );
  const recs = queryRes.json.records || queryRes.json.items || [];
  const rec0 = recs[0];

  const batchUpdate = await client.batchMutateTableRecords(projectUid, assetTableUid, {
    ops: [{ op: "update", record_uid: rec0.record_uid, expected_version: rec0.version, values: { [qtyFid]: 5 } }],
    ...authExtras,
  });
  assertCheck(checks, "t132_batch_update_200", batchUpdate.status === 200, `status=${batchUpdate.status}`);

  const staleBatch = await client.batchMutateTableRecords(projectUid, assetTableUid, {
    ops: [{ op: "update", record_uid: rec0.record_uid, expected_version: rec0.version, values: { [qtyFid]: 9 } }],
    ...authExtras,
  });
  assertCheck(
    checks,
    "t132_batch_stale_409",
    staleBatch.status === 409 && staleBatch.json?.code === "VERSION_CONFLICT",
    `status=${staleBatch.status} code=${staleBatch.json?.code}`,
  );

  const aggRes = await client.aggregateTableRecords(projectUid, assetTableUid, {
    agg_field_uids: [feeFid],
  });
  assertCheck(
    checks,
    "t132_aggregate_200_engine",
    aggRes.status === 200 && Boolean(aggRes.json?.aggregate),
    `status=${aggRes.status}`,
  );

  const expCsv = await client.exportTable(projectUid, assetTableUid, "csv");
  assertCheck(checks, "t132_export_csv_200", expCsv.status === 200 && Boolean(expCsv.json?.export), `status=${expCsv.status}`);
  const expJson = await client.exportTable(projectUid, assetTableUid, "json");
  assertCheck(checks, "t132_export_json_200", expJson.status === 200 && Boolean(expJson.json?.export), `status=${expJson.status}`);

  // 4. Sensitive-column redaction parity across query, aggregate & export
  if (cfg.sensitiveTableUid && cfg.sensitiveCanary) {
    const sq = await client.queryTableRecords(projectUid, cfg.sensitiveTableUid, { limit: 20 });
    assertCheck(checks, "t132_sensitive_query_redacted", sq.status === 200 && !sq.text.includes(cfg.sensitiveCanary), "canary absent in query");
    const sa = await client.aggregateTableRecords(projectUid, cfg.sensitiveTableUid, {});
    assertCheck(checks, "t132_sensitive_agg_redacted", sa.status === 200 && !sa.text.includes(cfg.sensitiveCanary), "canary absent in aggregate");
    const se = await client.exportTable(projectUid, cfg.sensitiveTableUid, "csv");
    assertCheck(checks, "t132_sensitive_export_redacted", se.status === 200 && !se.text.includes(cfg.sensitiveCanary), "canary absent in export");
  }

  // 5. Optional autofill run
  if (cfg.autofillTableUid && cfg.autofillFieldUid) {
    const af = await client.runTableAutofill(projectUid, cfg.autofillTableUid, cfg.autofillFieldUid, {
      mode: "manual",
      ...authExtras,
    });
    assertCheck(checks, "t132_autofill_run_200", af.status === 200 && Boolean(af.json?.autofill), `status=${af.status}`);
  }

  // 6. Deny checks (category grants & approval gate)
  if (cfg.noSchemaToken) {
    const c = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.noSchemaToken });
    const d = await c.createTable(projectUid, { name: "Denied", fields: [{ name: "A", field_type: "text", is_primary: true }] });
    assertCheck(checks, "t132_no_schema_grant_403", d.status === 403, `status=${d.status}`);
  }
  if (cfg.noExportToken) {
    const c = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.noExportToken });
    const d = await c.exportTable(projectUid, assetTableUid, "csv");
    assertCheck(checks, "t132_no_export_grant_403", d.status === 403, `status=${d.status}`);
  }
  if (cfg.unapprovedToken) {
    const c = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.unapprovedToken });
    const d = await c.createTable(projectUid, { name: "Unapproved", fields: [{ name: "A", field_type: "text", is_primary: true }] });
    assertCheck(checks, "t132_unapproved_write_403", d.status === 403 && d.json?.code === "APPROVAL_REQUIRED", `status=${d.status} code=${d.json?.code}`);
  }

  return {
    ok: true,
    base_url: client.baseUrl,
    token_redacted: redactSecret(cfg.token),
    total_checks: checks.length,
    checks,
  };
}

/**
 * Runs the T133 headless workbook live verification matrix (ZERO web session):
 * Create workbook, sheets, write range, stale expected_version 409 no-overwrite,
 * append rows, format range, set formulas, headless recalc, readback verify,
 * save/list versions, XLSX/PDF export (optionally saving XLSX to disk for EC-10 Excel),
 * plus category-grant & approval deny checks.
 *
 * @param {{
 *   baseUrl: string;
 *   token: string;
 *   projectUid?: string;
 *   preauthUid?: string;
 *   saveXlsxPath?: string;
 *   noWorkbooksToken?: string;
 *   noExportToken?: string;
 *   unapprovedToken?: string;
 * }} cfg
 */
export async function verifyT133(cfg) {
  if (!cfg.token) {
    throw new Error("Missing REST Bearer token (--token or NK_REST_TOKEN)");
  }
  const client = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.token });
  const checks = [];
  const authExtras = cfg.preauthUid ? { preauth_uid: cfg.preauthUid } : {};

  // 1. OpenAPI 3.1 includes T133 workbook paths
  const oa = await client.getOpenApi();
  assertCheck(checks, "t133_openapi_200", oa.status === 200, `status=${oa.status}`);
  for (const p of [
    "/api/v1/ext/projects/{project_uid}/workbooks",
    "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/sheets",
    "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/ranges/read",
    "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/ranges/write",
    "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/ranges/append",
    "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/ranges/format",
    "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/ranges/formula",
    "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/recalc",
    "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/verify",
    "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/versions",
    "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/export",
  ]) {
    const altPath = p.replace("{workbook_uid}", "{wb_uid}");
    assertCheck(
      checks,
      `t133_openapi_path_${p}`,
      Boolean(oa.json?.paths?.[p] || oa.json?.paths?.[altPath]),
      `path=${p}`,
    );
  }

  let projectUid = cfg.projectUid || "";
  if (!projectUid) {
    const pList = await client.listProjects({ limit: 5 });
    assertCheck(checks, "t133_discover_project_200", pList.status === 200, `status=${pList.status}`);
    projectUid = pList.json?.items?.[0]?.project_uid || "";
  }
  assertCheck(checks, "t133_has_project_uid", Boolean(projectUid), `project_uid=${projectUid}`);

  // 2. Create workbook + list workbooks + list/create sheets
  const tag = crypto.randomUUID().slice(0, 6);
  const wbCreate = await client.createWorkbook(projectUid, {
    name: `T133HeadlessWb-${tag}`,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t133_create_wb_201",
    wbCreate.status === 201 && Boolean(wbCreate.json?.workbook?.workbook_uid),
    `status=${wbCreate.status}`,
  );
  const wbUid = wbCreate.json.workbook.workbook_uid;
  const sheetUid = wbCreate.json.workbook.active_sheet_uid;
  let curVer = wbCreate.json.workbook.current_version;

  const wbList = await client.listWorkbooks(projectUid, { limit: 20 });
  assertCheck(
    checks,
    "t133_list_wbs_200",
    wbList.status === 200 &&
      (wbList.json?.items || []).some((w) => w?.workbook_uid === wbUid),
    `status=${wbList.status}`,
  );

  const sheets1 = await client.listWorkbookSheets(projectUid, wbUid);
  assertCheck(
    checks,
    "t133_list_sheets_200",
    sheets1.status === 200 && (sheets1.json?.sheets?.length || 0) >= 1,
    `status=${sheets1.status}`,
  );

  const sheet2 = await client.createWorkbookSheet(projectUid, wbUid, {
    name: `Summary-${tag}`,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t133_create_sheet_201",
    sheet2.status === 201 && Boolean(sheet2.json?.sheet?.sheet_uid),
    `status=${sheet2.status}`,
  );
  curVer = sheet2.json?.current_version ?? curVer + 1;

  // 3. Write range A1:C2 + verify stale expected_version 409 no-overwrite
  const staleVer = curVer;
  const writeRes = await client.writeWorkbookRange(projectUid, wbUid, {
    sheet_uid: sheetUid,
    range: "A1:C2",
    values: [
      ["Item", "Amount", "Double"],
      ["Alpha", 10, 0],
    ],
    expected_version: curVer,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t133_write_range_200",
    writeRes.status === 200 && Boolean(writeRes.json?.mutation?.version),
    `status=${writeRes.status}`,
  );
  curVer = writeRes.json.mutation.version;

  const staleWrite = await client.writeWorkbookRange(projectUid, wbUid, {
    sheet_uid: sheetUid,
    range: "B2:B2",
    values: [[9999]],
    expected_version: staleVer,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t133_stale_write_409_conflict",
    staleWrite.status === 409 && staleWrite.json?.code === "VERSION_CONFLICT",
    `status=${staleWrite.status} code=${staleWrite.json?.code}`,
  );

  const readCheck = await client.readWorkbookRange(projectUid, wbUid, {
    sheet_uid: sheetUid,
    range: "B2:B2",
  });
  assertCheck(
    checks,
    "t133_stale_write_no_overwrite",
    readCheck.status === 200 && String(readCheck.json?.range?.rows?.[0]?.[0] ?? "") === "10",
    `val=${JSON.stringify(readCheck.json?.range?.rows)}`,
  );

  // 4. Append row + Format range + Set formulas
  const appendRes = await client.appendWorkbookRows(projectUid, wbUid, {
    sheet_uid: sheetUid,
    rows: [["Beta", 25, 0]],
    expected_version: curVer,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t133_append_rows_200",
    appendRes.status === 200 && Boolean(appendRes.json?.append?.version),
    `status=${appendRes.status}`,
  );
  curVer = appendRes.json.append.version;

  const fmtRes = await client.formatWorkbookRange(projectUid, wbUid, {
    sheet_uid: sheetUid,
    range: "B2:B3",
    number_format: "#,##0.00",
    style: { bold: true },
    expected_version: curVer,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t133_format_range_200",
    fmtRes.status === 200 && Boolean(fmtRes.json?.mutation?.version),
    `status=${fmtRes.status}`,
  );
  curVer = fmtRes.json.mutation.version;

  const formulaRes = await client.setWorkbookFormulas(projectUid, wbUid, {
    sheet_uid: sheetUid,
    formulas: [
      { address: "C2", formula: "=B2*2" },
      { address: "C3", formula: "=B3*2" },
      { address: "B4", formula: "=SUM(B2:B3)" },
      { address: "C4", formula: "=SUM(C2:C3)" },
    ],
    expected_version: curVer,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t133_set_formulas_200",
    formulaRes.status === 200 && Boolean(formulaRes.json?.mutation?.version),
    `status=${formulaRes.status}`,
  );
  curVer = formulaRes.json.mutation.version;

  // 5. Headless background recalc + readback verification
  const recalcRes = await client.recalcWorkbook(projectUid, wbUid, {
    expected_version: curVer,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t133_recalc_200_succeeded",
    recalcRes.status === 200 && recalcRes.json?.recalc?.status === "succeeded",
    `status=${recalcRes.status} job=${recalcRes.json?.recalc?.status}`,
  );
  curVer = recalcRes.json?.recalc?.published_version ?? curVer;

  const verifyRes = await client.verifyWorkbookReadback(projectUid, wbUid, {
    fail_on_formula_errors: true,
    checks: [
      { sheet_uid: sheetUid, address: "C2", expected_display: "20" },
      { sheet_uid: sheetUid, address: "C3", expected_display: "50" },
      { sheet_uid: sheetUid, address: "B4", expected_display: "35" },
      { sheet_uid: sheetUid, address: "C4", expected_display: "70" },
    ],
  });
  assertCheck(
    checks,
    "t133_verify_readback_ok",
    verifyRes.status === 200 &&
      verifyRes.json?.verification?.ok === true &&
      (verifyRes.json?.verification?.formula_error_cells?.length ?? 0) === 0,
    `status=${verifyRes.status} ok=${verifyRes.json?.verification?.ok}`,
  );

  // 6. Save & list versions
  const saveVer = await client.saveWorkbookVersion(projectUid, wbUid, {
    label: `T133-Snapshot-${tag}`,
    expected_version: curVer,
    ...authExtras,
  });
  assertCheck(checks, "t133_save_version_201", saveVer.status === 201, `status=${saveVer.status}`);

  const listVer = await client.listWorkbookVersions(projectUid, wbUid);
  assertCheck(
    checks,
    "t133_list_versions_200",
    listVer.status === 200 && (listVer.json?.versions?.length || 0) >= 2,
    `status=${listVer.status} count=${listVer.json?.versions?.length}`,
  );

  // 7. Export XLSX (editable, calamine-verified) + optional save to disk + PDF export
  const xlsxExp = await client.exportWorkbook(projectUid, wbUid, { format: "xlsx" });
  const expObj = xlsxExp.json?.export;
  assertCheck(
    checks,
    "t133_export_xlsx_200_verified",
    xlsxExp.status === 200 &&
      expObj?.calamine_verified === true &&
      (expObj?.formula_count ?? 0) >= 4 &&
      (expObj?.sheet_count ?? 0) >= 2 &&
      (expObj?.size_bytes ?? 0) > 0 &&
      Boolean(expObj?.content_base64),
    `status=${xlsxExp.status} bytes=${expObj?.size_bytes} formulas=${expObj?.formula_count} sheets=${expObj?.sheet_count}`,
  );
  const xlsxBytes = Buffer.from(expObj.content_base64, "base64");
  assertCheck(
    checks,
    "t133_xlsx_zip_magic",
    xlsxBytes.length >= 4 && xlsxBytes[0] === 0x50 && xlsxBytes[1] === 0x4b,
    `len=${xlsxBytes.length}`,
  );
  if (cfg.saveXlsxPath) {
    const target = path.resolve(cfg.saveXlsxPath);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, xlsxBytes);
    assertCheck(checks, "t133_saved_xlsx_disk", fs.existsSync(target), `path=${target}`);
  }

  const pdfExp = await client.exportWorkbook(projectUid, wbUid, { format: "pdf", sheet_uid: sheetUid });
  assertCheck(
    checks,
    "t133_export_pdf_200",
    pdfExp.status === 200 && (pdfExp.json?.export?.size_bytes ?? 0) > 0,
    `status=${pdfExp.status} bytes=${pdfExp.json?.export?.size_bytes}`,
  );

  // 8. Deny checks (category grant, export permission, approval gate)
  if (cfg.noWorkbooksToken) {
    const c = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.noWorkbooksToken });
    const d = await c.listWorkbooks(projectUid);
    assertCheck(checks, "t133_no_workbooks_grant_403", d.status === 403, `status=${d.status}`);
  }
  if (cfg.noExportToken) {
    const c = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.noExportToken });
    const d = await c.exportWorkbook(projectUid, wbUid, { format: "xlsx" });
    assertCheck(checks, "t133_no_export_grant_403", d.status === 403, `status=${d.status}`);
  }
  if (cfg.unapprovedToken) {
    const c = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.unapprovedToken });
    const d = await c.createWorkbook(projectUid, { name: "UnapprovedWb" });
    assertCheck(
      checks,
      "t133_unapproved_write_403",
      d.status === 403 && d.json?.code === "APPROVAL_REQUIRED",
      `status=${d.status} code=${d.json?.code}`,
    );
  }

  return {
    ok: true,
    base_url: client.baseUrl,
    token_redacted: redactSecret(cfg.token),
    workbook_uid: wbUid,
    saved_xlsx: cfg.saveXlsxPath || null,
    total_checks: checks.length,
    checks,
  };
}

/**
 * Runs the T134 live verification matrix:
 * Files (upload original v1 + v2, versions, parse-status, download before/after revoke),
 * Execution & Recovery (submit change plan zero-write, read-only approval query,
 * bounded paginated run + expiring ext_result_refs, idempotent cancel & failed-only retry,
 * resource versions, and restore-request creating pending human approval with zero direct mutation).
 *
 * @param {{
 *   baseUrl: string;
 *   token: string;
 *   projectUid?: string;
 *   preauthUid?: string;
 *   noDownloadToken?: string;
 *   revokedDownloadToken?: string;
 *   unapprovedToken?: string;
 *   runUid?: string;
 *   cancelRunUid?: string;
 *   retryRunUid?: string;
 *   restoreRunUid?: string;
 *   expiredRefUid?: string;
 * }} cfg
 */
export async function verifyT134(cfg) {
  if (!cfg.token) {
    throw new Error("Missing REST Bearer token (--token or NK_REST_TOKEN)");
  }
  const client = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.token });
  const checks = [];
  const authExtras = cfg.preauthUid ? { preauth_uid: cfg.preauthUid } : {};

  // 1. OpenAPI 3.1 includes all T134 file & execution/recovery paths
  const oa = await client.getOpenApi();
  assertCheck(checks, "t134_openapi_200", oa.status === 200, `status=${oa.status}`);
  for (const p of [
    "/api/v1/ext/projects/{project_uid}/files",
    "/api/v1/ext/projects/{project_uid}/files/{file_uid}/versions",
    "/api/v1/ext/projects/{project_uid}/files/upload-sessions",
    "/api/v1/ext/projects/{project_uid}/files/{file_uid}/download",
    "/api/v1/ext/projects/{project_uid}/files/{file_uid}/parse-status",
    "/api/v1/ext/projects/{project_uid}/ai/change-plans",
    "/api/v1/ext/projects/{project_uid}/ai/change-plans/{plan_uid}/submit-for-approval",
    "/api/v1/ext/projects/{project_uid}/ai/approvals/{approval_uid}",
    "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}",
    "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/cancel",
    "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/retry",
    "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/restore-request",
    "/api/v1/ext/projects/{project_uid}/resources/{kind}/{uid}/versions",
  ]) {
    assertCheck(checks, `t134_openapi_path_${p}`, Boolean(oa.json?.paths?.[p]), `path=${p}`);
  }

  let projectUid = cfg.projectUid || "";
  if (!projectUid) {
    const pList = await client.listProjects({ limit: 5 });
    assertCheck(checks, "t134_discover_project_200", pList.status === 200, `status=${pList.status}`);
    projectUid = pList.json?.items?.[0]?.project_uid || "";
  }
  assertCheck(checks, "t134_has_project_uid", Boolean(projectUid), `project_uid=${projectUid}`);

  // 2. Upload file original v1 + new version v2 + versions + parse-status + download
  const tag = crypto.randomUUID().slice(0, 6);
  const fileName = `t134-artifact-${tag}.txt`;
  const v1Bytes = Buffer.from(`Nookrel T134 v1 payload ${tag}\n`, "utf8");
  const v2Bytes = Buffer.from(`Nookrel T134 v2 updated payload ${tag}\n`, "utf8");

  const sess1 = await client.createFileUploadSession(projectUid, {
    file_name: fileName,
    declared_mime: "text/plain",
    total_size_bytes: v1Bytes.length,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t134_upload_v1_session_201",
    sess1.status === 201 && Boolean(sess1.json?.session?.session_uid),
    `status=${sess1.status}`,
  );
  const s1Uid = sess1.json.session.session_uid;

  const ch1 = await client.uploadFileChunk(projectUid, s1Uid, 0, v1Bytes);
  assertCheck(checks, "t134_upload_v1_chunk_200", ch1.status === 200, `status=${ch1.status}`);

  const comp1 = await client.completeFileUpload(projectUid, s1Uid);
  assertCheck(
    checks,
    "t134_upload_v1_complete_201",
    comp1.status === 201 &&
      Boolean(comp1.json?.file?.file_uid) &&
      comp1.json?.file?.version_no === 1,
    `status=${comp1.status} ver=${comp1.json?.file?.version_no}`,
  );
  const fileUid = comp1.json.file.file_uid;
  const v1Uid = comp1.json.file.version_uid;

  // Upload v2 on existing file_uid (v1 MUST remain immutable!)
  const sess2 = await client.createFileUploadSession(projectUid, {
    target_file_uid: fileUid,
    file_name: fileName,
    declared_mime: "text/plain",
    total_size_bytes: v2Bytes.length,
    ...authExtras,
  });
  assertCheck(
    checks,
    "t134_upload_v2_session_201",
    sess2.status === 201 && Boolean(sess2.json?.session?.session_uid),
    `status=${sess2.status}`,
  );
  const s2Uid = sess2.json.session.session_uid;
  const ch2 = await client.uploadFileChunk(projectUid, s2Uid, 0, v2Bytes);
  assertCheck(checks, "t134_upload_v2_chunk_200", ch2.status === 200, `status=${ch2.status}`);
  const comp2 = await client.completeFileUpload(projectUid, s2Uid);
  assertCheck(
    checks,
    "t134_upload_v2_complete_201",
    comp2.status === 201 && comp2.json?.file?.version_no === 2,
    `status=${comp2.status} ver=${comp2.json?.file?.version_no}`,
  );

  const fileList = await client.listFiles(projectUid, { limit: 20 });
  assertCheck(
    checks,
    "t134_list_files_200",
    fileList.status === 200 &&
      (fileList.json?.items || []).some((f) => f?.file_uid === fileUid),
    `status=${fileList.status}`,
  );

  const fileVers = await client.listFileVersions(projectUid, fileUid);
  assertCheck(
    checks,
    "t134_list_file_versions_200",
    fileVers.status === 200 &&
      fileVers.json?.current_version === 2 &&
      (fileVers.json?.versions?.length || 0) >= 2,
    `status=${fileVers.status} count=${fileVers.json?.versions?.length}`,
  );

  const parseSt = await client.getFileParseStatus(projectUid, fileUid);
  assertCheck(
    checks,
    "t134_parse_status_200",
    parseSt.status === 200 && Boolean(parseSt.json?.parse?.parse_status),
    `status=${parseSt.status}`,
  );

  const dlLatest = await client.downloadFile(projectUid, fileUid);
  assertCheck(
    checks,
    "t134_download_latest_v2_exact",
    dlLatest.status === 200 && Buffer.compare(dlLatest.bytes, v2Bytes) === 0,
    `status=${dlLatest.status} len=${dlLatest.bytes?.length}`,
  );
  const dlV1 = await client.downloadFile(projectUid, fileUid, v1Uid);
  assertCheck(
    checks,
    "t134_download_original_v1_immutable",
    dlV1.status === 200 && Buffer.compare(dlV1.bytes, v1Bytes) === 0,
    `status=${dlV1.status} len=${dlV1.bytes?.length}`,
  );

  // Deny & immediate revocation check on the SAME download entry
  if (cfg.noDownloadToken) {
    const c = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.noDownloadToken });
    const d = await c.downloadFile(projectUid, fileUid);
    assertCheck(checks, "t134_download_no_grant_403", d.status === 403, `status=${d.status}`);
  }
  if (cfg.revokedDownloadToken) {
    const c = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.revokedDownloadToken });
    const d = await c.downloadFile(projectUid, fileUid);
    assertCheck(checks, "t134_download_revoked_401_or_403", d.status === 401 || d.status === 403, `status=${d.status}`);
  }
  if (cfg.unapprovedToken) {
    const c = new NookrelRestClient({ baseUrl: cfg.baseUrl, token: cfg.unapprovedToken });
    const d = await c.createFileUploadSession(projectUid, {
      file_name: "denied.txt",
      total_size_bytes: 5,
    });
    assertCheck(
      checks,
      "t134_upload_unapproved_403",
      d.status === 403 && d.json?.code === "APPROVAL_REQUIRED",
      `status=${d.status} code=${d.json?.code}`,
    );
  }

  // 3. Submit change plan (zero writes) + submit for approval + read-only approval query + resource versions
  const planCreate = await client.createChangePlan(projectUid, {
    title: `T134 Plan ${tag}`,
    items: [
      {
        resource_kind: "task",
        action_kind: "create",
        payload: { title: `Deferred Task ${tag}` },
        risk_level: "low",
        summary: "Create task only after human approval",
      },
    ],
  });
  assertCheck(
    checks,
    "t134_create_plan_201",
    planCreate.status === 201 && Boolean(planCreate.json?.plan?.plan_uid),
    `status=${planCreate.status}`,
  );
  const planUid = planCreate.json.plan.plan_uid;

  const submitRes = await client.submitChangePlanForApproval(projectUid, planUid);
  assertCheck(
    checks,
    "t134_submit_plan_201_pending",
    submitRes.status === 201 &&
      Boolean(submitRes.json?.approval?.approval_uid) &&
      submitRes.json?.approval?.status === "pending",
    `status=${submitRes.status} apr_status=${submitRes.json?.approval?.status}`,
  );
  const approvalUid = submitRes.json.approval.approval_uid;

  const aprRead = await client.getApprovalStatus(projectUid, approvalUid);
  assertCheck(
    checks,
    "t134_get_approval_200_readonly",
    aprRead.status === 200 && aprRead.json?.approval?.status === "pending",
    `status=${aprRead.status}`,
  );

  const resVers = await client.listResourceVersions(projectUid, "file", fileUid);
  assertCheck(
    checks,
    "t134_resource_versions_200",
    resVers.status === 200 && (resVers.json?.versions?.length || 0) >= 2,
    `status=${resVers.status} count=${resVers.json?.versions?.length}`,
  );

  // 4. Optional live run queries (bounded pagination + expiring result ref, retry, cancel, restore-request)
  if (cfg.runUid) {
    const runSt = await client.getRunStatus(projectUid, cfg.runUid, {
      step_limit: 1,
      create_result_ref: true,
      result_ref_ttl_secs: 120,
    });
    assertCheck(
      checks,
      "t134_run_status_paginated_200",
      runSt.status === 200 &&
        Array.isArray(runSt.json?.steps) &&
        runSt.json.steps.length <= 1,
      `status=${runSt.status} steps=${runSt.json?.steps?.length}`,
    );
    if (runSt.json?.result_ref_uid) {
      const refGet = await client.getResultRef(runSt.json.result_ref_uid);
      assertCheck(checks, "t134_run_result_ref_200", refGet.status === 200, `status=${refGet.status}`);
    }
  }

  if (cfg.retryRunUid) {
    const retryKey = `t134-retry-${crypto.randomUUID()}`;
    const r1 = await client.retryRun(projectUid, cfg.retryRunUid, { idempotency_key: retryKey });
    assertCheck(checks, "t134_retry_run_200", r1.status === 200, `status=${r1.status}`);
    const r2 = await client.retryRun(projectUid, cfg.retryRunUid, { idempotency_key: retryKey });
    assertCheck(
      checks,
      "t134_retry_run_idempotent_replay",
      r2.status === 200 && r2.json?.idempotent_replay === true,
      `status=${r2.status} replay=${r2.json?.idempotent_replay}`,
    );
  }

  if (cfg.cancelRunUid) {
    const c1 = await client.cancelRun(projectUid, cfg.cancelRunUid);
    assertCheck(checks, "t134_cancel_run_first_200", c1.status === 200, `status=${c1.status}`);
    const c2 = await client.cancelRun(projectUid, cfg.cancelRunUid);
    assertCheck(
      checks,
      "t134_cancel_run_idempotent",
      c2.status === 200 && c2.json?.already_canceled === true,
      `status=${c2.status} already=${c2.json?.already_canceled}`,
    );
  }

  const targetRestoreRunUid = cfg.restoreRunUid || cfg.runUid;
  if (targetRestoreRunUid) {
    const restReq = await client.requestRunRestore(projectUid, targetRestoreRunUid, {
      reason: `T134 restore request ${tag}`,
    });
    const rr = restReq.json?.restore_request;
    assertCheck(
      checks,
      "t134_restore_request_201_pending_no_direct_mutation",
      restReq.status === 201 &&
        rr?.direct_mutation_performed === false &&
        rr?.approval_status === "pending" &&
        Boolean(rr?.restore_plan_uid && rr?.approval_uid),
      `status=${restReq.status} direct=${rr?.direct_mutation_performed} apr=${rr?.approval_status}`,
    );
  }

  if (cfg.expiredRefUid) {
    const expRef = await client.getResultRef(cfg.expiredRefUid);
    assertCheck(
      checks,
      "t134_expired_result_ref_410",
      expRef.status === 410 && expRef.json?.code === "RESULT_REF_EXPIRED",
      `status=${expRef.status} code=${expRef.json?.code}`,
    );
  }

  return {
    ok: true,
    base_url: client.baseUrl,
    token_redacted: redactSecret(cfg.token),
    file_uid: fileUid,
    plan_uid: planUid,
    approval_uid: approvalUid,
    total_checks: checks.length,
    checks,
  };
}

function parseCliArgs(argv) {
  const args = {
    baseUrl: process.env.NK_BASE_URL || "http://127.0.0.1:18080",
    token: process.env.NK_REST_TOKEN || "",
    revokedToken: process.env.NK_REVOKED_TOKEN || "",
    expiredToken: process.env.NK_EXPIRED_TOKEN || "",
    mcpToken: process.env.NK_MCP_TOKEN || "",
    modelKey: process.env.NK_MODEL_KEY || "",
    rateLimitToken: process.env.NK_RATE_LIMIT_TOKEN || "",
    locale: process.env.NK_LOCALE || "",
    verifyT129: false,
    verifyT130: false,
    verifyT131: false,
    verifyT132: false,
    verifyT133: false,
    verifyT134: false,
    checkRateLimit: false,
    saveXlsxPath: process.env.NK_SAVE_XLSX || "",
    noWorkbooksToken: process.env.NK_NO_WORKBOOKS_TOKEN || "",
    noDownloadToken: process.env.NK_NO_DOWNLOAD_TOKEN || "",
    revokedDownloadToken: process.env.NK_REVOKED_DOWNLOAD_TOKEN || "",
    runUid: process.env.NK_RUN_UID || "",
    cancelRunUid: process.env.NK_CANCEL_RUN_UID || "",
    retryRunUid: process.env.NK_RETRY_RUN_UID || "",
    restoreRunUid: process.env.NK_RESTORE_RUN_UID || "",
    expiredRefUid: process.env.NK_EXPIRED_REF_UID || "",
    projectUid: process.env.NK_PROJECT_UID || "",
    preauthUid: process.env.NK_PREAUTH_UID || "",
    agentTaskUid: process.env.NK_AGENT_TASK_UID || "",
    rejectedApprovalUid: process.env.NK_REJECTED_APPROVAL_UID || "",
    unapprovedToken: process.env.NK_UNAPPROVED_TOKEN || "",
    noSchemaToken: process.env.NK_NO_SCHEMA_TOKEN || "",
    noExportToken: process.env.NK_NO_EXPORT_TOKEN || "",
    sensitiveTableUid: process.env.NK_SENSITIVE_TABLE_UID || "",
    sensitiveCanary: process.env.NK_SENSITIVE_CANARY || "",
    autofillTableUid: process.env.NK_AUTOFILL_TABLE_UID || "",
    autofillFieldUid: process.env.NK_AUTOFILL_FIELD_UID || "",
    authorizedProject: process.env.NK_AUTHORIZED_PROJECT || "",
    unauthorizedProject: process.env.NK_UNAUTHORIZED_PROJECT || "",
    searchQuery: process.env.NK_SEARCH_QUERY || "",
    canarySecret: process.env.NK_CANARY_SECRET || "",
    noCreateToken: process.env.NK_NO_CREATE_TOKEN || "",
    createToken: process.env.NK_CREATE_TOKEN || "",
    ownerUserUid: process.env.NK_OWNER_USER_UID || "",
    humanCookie: process.env.NK_HUMAN_COOKIE || "",
    humanCsrf: process.env.NK_HUMAN_CSRF || "",
    method: "GET",
    path: "/api/v1/ext/meta",
    body: undefined,
    idempotencyKey: "",
    help: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--help" || a === "-h") args.help = true;
    else if (a === "--verify-t129") args.verifyT129 = true;
    else if (a === "--verify-t130") args.verifyT130 = true;
    else if (a === "--verify-t131") args.verifyT131 = true;
    else if (a === "--verify-t132") args.verifyT132 = true;
    else if (a === "--verify-t133") args.verifyT133 = true;
    else if (a === "--verify-t134") args.verifyT134 = true;
    else if (a === "--save-xlsx" && argv[i + 1]) args.saveXlsxPath = argv[++i];
    else if (a === "--no-workbooks-token" && argv[i + 1]) args.noWorkbooksToken = argv[++i];
    else if (a === "--no-download-token" && argv[i + 1]) args.noDownloadToken = argv[++i];
    else if (a === "--revoked-download-token" && argv[i + 1]) args.revokedDownloadToken = argv[++i];
    else if (a === "--run-uid" && argv[i + 1]) args.runUid = argv[++i];
    else if (a === "--cancel-run-uid" && argv[i + 1]) args.cancelRunUid = argv[++i];
    else if (a === "--retry-run-uid" && argv[i + 1]) args.retryRunUid = argv[++i];
    else if (a === "--restore-run-uid" && argv[i + 1]) args.restoreRunUid = argv[++i];
    else if (a === "--expired-ref-uid" && argv[i + 1]) args.expiredRefUid = argv[++i];
    else if (a === "--project-uid" && argv[i + 1]) args.projectUid = argv[++i];
    else if (a === "--preauth-uid" && argv[i + 1]) args.preauthUid = argv[++i];
    else if (a === "--agent-task-uid" && argv[i + 1]) args.agentTaskUid = argv[++i];
    else if (a === "--rejected-approval-uid" && argv[i + 1]) args.rejectedApprovalUid = argv[++i];
    else if (a === "--unapproved-token" && argv[i + 1]) args.unapprovedToken = argv[++i];
    else if (a === "--no-schema-token" && argv[i + 1]) args.noSchemaToken = argv[++i];
    else if (a === "--no-export-token" && argv[i + 1]) args.noExportToken = argv[++i];
    else if (a === "--sensitive-table-uid" && argv[i + 1]) args.sensitiveTableUid = argv[++i];
    else if (a === "--sensitive-canary" && argv[i + 1]) args.sensitiveCanary = argv[++i];
    else if (a === "--autofill-table-uid" && argv[i + 1]) args.autofillTableUid = argv[++i];
    else if (a === "--autofill-field-uid" && argv[i + 1]) args.autofillFieldUid = argv[++i];
    else if (a === "--check-rate-limit") args.checkRateLimit = true;
    else if (a === "--base-url" && argv[i + 1]) args.baseUrl = argv[++i];
    else if (a === "--token" && argv[i + 1]) args.token = argv[++i];
    else if (a === "--revoked-token" && argv[i + 1]) args.revokedToken = argv[++i];
    else if (a === "--expired-token" && argv[i + 1]) args.expiredToken = argv[++i];
    else if (a === "--mcp-token" && argv[i + 1]) args.mcpToken = argv[++i];
    else if (a === "--model-key" && argv[i + 1]) args.modelKey = argv[++i];
    else if (a === "--rate-limit-token" && argv[i + 1]) args.rateLimitToken = argv[++i];
    else if (a === "--authorized-project" && argv[i + 1]) args.authorizedProject = argv[++i];
    else if (a === "--unauthorized-project" && argv[i + 1]) args.unauthorizedProject = argv[++i];
    else if (a === "--search-query" && argv[i + 1]) args.searchQuery = argv[++i];
    else if (a === "--canary-secret" && argv[i + 1]) args.canarySecret = argv[++i];
    else if (a === "--no-create-token" && argv[i + 1]) args.noCreateToken = argv[++i];
    else if (a === "--create-token" && argv[i + 1]) args.createToken = argv[++i];
    else if (a === "--owner-user-uid" && argv[i + 1]) args.ownerUserUid = argv[++i];
    else if (a === "--human-cookie" && argv[i + 1]) args.humanCookie = argv[++i];
    else if (a === "--human-csrf" && argv[i + 1]) args.humanCsrf = argv[++i];
    else if (a === "--locale" && argv[i + 1]) args.locale = argv[++i];
    else if (a === "--method" && argv[i + 1]) args.method = argv[++i];
    else if (a === "--path" && argv[i + 1]) args.path = argv[++i];
    else if (a === "--body" && argv[i + 1]) args.body = argv[++i];
    else if (a === "--idempotency-key" && argv[i + 1]) args.idempotencyKey = argv[++i];
  }
  return args;
}

function printUsage() {
  console.log(`Nookrel Standalone External Agent REST Client (EC-16)
Options:
  --base-url <url>           Server origin (default: $NK_BASE_URL or http://127.0.0.1:18080)
  --token <bearer>           REST Agent Bearer token (default: $NK_REST_TOKEN)
  --verify-t129              Run T129 live REST gateway verification suite
  --verify-t130              Run T130 live projects/search/progress/activity/creation suite
  --verify-t131              Run T131 live tasks/comments/docs/version-conflict/delivery-guard suite
  --verify-t132              Run T132 live tables/schema/formulas/views/records/autofill/export suite
  --verify-t133              Run T133 headless workbook suite (supports --save-xlsx <path>)
  --verify-t134              Run T134 files/upload/download/plans/approvals/runs/restore suite
  --save-xlsx <path>         Save exported XLSX from --verify-t133 to disk for Excel verification
  --revoked-token <tok>      Optional revoked REST token to verify 401 TOKEN_REVOKED
  --expired-token <tok>      Optional expired REST token to verify 401 TOKEN_EXPIRED
  --mcp-token <tok>          Optional MCP token to verify 403 CHANNEL_MISMATCH
  --model-key <tok>          Optional model key to verify 403 CHANNEL_MISMATCH
  --rate-limit-token <tok>   Optional dedicated token to trigger 429 RATE_LIMITED
  --check-rate-limit         Trigger 429 RATE_LIMITED burst check against active token
  --locale <zh-CN|en>        Optional X-Nookrel-Locale header
  --method <VERB>            HTTP method for single call (default: GET)
  --path </api/v1/ext/...>   Endpoint path for single call (default: /api/v1/ext/meta)
  --body <json>              Optional JSON body for single call
  --idempotency-key <key>    Optional Idempotency-Key header for single call`);
}

async function main() {
  const args = parseCliArgs(process.argv.slice(2));
  if (args.help) {
    printUsage();
    return;
  }

  if (args.verifyT129) {
    const result = await verifyT129({
      baseUrl: args.baseUrl,
      token: args.token,
      revokedToken: args.revokedToken || undefined,
      expiredToken: args.expiredToken || undefined,
      mcpToken: args.mcpToken || undefined,
      modelKey: args.modelKey || undefined,
      rateLimitToken: args.rateLimitToken || undefined,
      checkRateLimit: args.checkRateLimit,
    });
    console.log(JSON.stringify(result, null, 2));
    return;
  }

  if (args.verifyT130) {
    const result = await verifyT130({
      baseUrl: args.baseUrl,
      token: args.token,
      authorizedProject: args.authorizedProject || undefined,
      unauthorizedProject: args.unauthorizedProject || undefined,
      searchQuery: args.searchQuery || undefined,
      canarySecret: args.canarySecret || undefined,
      noCreateToken: args.noCreateToken || undefined,
      createToken: args.createToken || undefined,
      ownerUserUid: args.ownerUserUid || undefined,
      humanCookie: args.humanCookie || undefined,
      humanCsrf: args.humanCsrf || undefined,
    });
    console.log(JSON.stringify(result, null, 2));
    return;
  }

  if (args.verifyT131) {
    const result = await verifyT131({
      baseUrl: args.baseUrl,
      token: args.token,
      projectUid: args.projectUid || args.authorizedProject || undefined,
      preauthUid: args.preauthUid || undefined,
      agentTaskUid: args.agentTaskUid || undefined,
      rejectedApprovalUid: args.rejectedApprovalUid || undefined,
      unapprovedToken: args.unapprovedToken || undefined,
    });
    console.log(JSON.stringify(result, null, 2));
    return;
  }

  if (args.verifyT132) {
    const result = await verifyT132({
      baseUrl: args.baseUrl,
      token: args.token,
      projectUid: args.projectUid || args.authorizedProject || undefined,
      preauthUid: args.preauthUid || undefined,
      noSchemaToken: args.noSchemaToken || undefined,
      noExportToken: args.noExportToken || undefined,
      unapprovedToken: args.unapprovedToken || undefined,
      sensitiveTableUid: args.sensitiveTableUid || undefined,
      sensitiveCanary: args.sensitiveCanary || undefined,
      autofillTableUid: args.autofillTableUid || undefined,
      autofillFieldUid: args.autofillFieldUid || undefined,
    });
    console.log(JSON.stringify(result, null, 2));
    return;
  }

  if (args.verifyT133) {
    const result = await verifyT133({
      baseUrl: args.baseUrl,
      token: args.token,
      projectUid: args.projectUid || args.authorizedProject || undefined,
      preauthUid: args.preauthUid || undefined,
      saveXlsxPath: args.saveXlsxPath || undefined,
      noWorkbooksToken: args.noWorkbooksToken || undefined,
      noExportToken: args.noExportToken || undefined,
      unapprovedToken: args.unapprovedToken || undefined,
    });
    console.log(JSON.stringify(result, null, 2));
    return;
  }

  if (args.verifyT134) {
    const result = await verifyT134({
      baseUrl: args.baseUrl,
      token: args.token,
      projectUid: args.projectUid || args.authorizedProject || undefined,
      preauthUid: args.preauthUid || undefined,
      noDownloadToken: args.noDownloadToken || undefined,
      revokedDownloadToken: args.revokedDownloadToken || undefined,
      unapprovedToken: args.unapprovedToken || undefined,
      runUid: args.runUid || undefined,
      cancelRunUid: args.cancelRunUid || undefined,
      retryRunUid: args.retryRunUid || undefined,
      restoreRunUid: args.restoreRunUid || undefined,
      expiredRefUid: args.expiredRefUid || undefined,
    });
    console.log(JSON.stringify(result, null, 2));
    return;
  }

  const client = new NookrelRestClient({
    baseUrl: args.baseUrl,
    token: args.token,
    locale: args.locale,
  });
  const res = await client.request({
    method: args.method,
    path: args.path,
    body: args.body,
    idempotencyKey: args.idempotencyKey || null,
  });
  console.log(
    JSON.stringify(
      {
        status: res.status,
        ok: res.ok,
        request_id: res.headers["x-request-id"] || null,
        content_language: res.headers["content-language"] || null,
        rate_limit: {
          limit: res.headers["x-ratelimit-limit"] || null,
          remaining: res.headers["x-ratelimit-remaining"] || null,
          reset: res.headers["x-ratelimit-reset"] || null,
          retry_after: res.headers["retry-after"] || null,
        },
        body: res.json ?? res.text,
      },
      null,
      2,
    ),
  );
  if (!res.ok) {
    process.exitCode = 1;
  }
}

const isEntrypoint =
  process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (isEntrypoint) {
  main().catch((err) => {
    console.error(
      JSON.stringify({
        ok: false,
        error: err instanceof Error ? err.message : String(err),
      }),
    );
    process.exit(1);
  });
}
