import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { NookrelRestClient, redactSecret, verifyT129, verifyT130, verifyT131, verifyT132, verifyT133, verifyT134 } from "./nk-rest-client.mjs";

function startMockRestGateway() {
  const idemStore = new Map();
  let rlCount = 0;
  const RL_LIMIT = 4;

  const validTok = "rest-valid-placeholder";
  const rlTok = "rest-ratelimit-placeholder";
  const noCreateTok = "rest-nocreate-placeholder";
  const unapprovedTok = "rest-unapproved-placeholder";
  const noSchemaTok = "rest-noschema-placeholder";
  const noExportTok = "rest-noexport-placeholder";
  const noWorkbooksTok = "rest-noworkbooks-placeholder";
  const noDownloadTok = "rest-nodownload-placeholder";
  const revokedTok = "rest-revoked-placeholder";
  const expiredTok = "rest-expired-placeholder";
  const mcpTok = "mcp-wrong-channel-placeholder";
  const modelKey = "model-wrong-channel-placeholder";

  const authorizedProjects = new Set(["prj-auth-1"]);
  const creationReqs = new Map();
  const idemReqs = new Map();
  const tasks = new Map([
    [
      "tsk-agent-1",
      {
        task_uid: "tsk-agent-1",
        project_uid: "prj-auth-1",
        title: "Agent Assigned Task",
        status: "in_progress",
        assignee_kind: "agent",
        version: 1,
      },
    ],
  ]);
  const taskComments = new Map();
  const docs = new Map();
  const tables = new Map();
  const tableRecords = new Map();
  const workbooks = new Map();
  const uploadSessions = new Map();
  const files = new Map();
  const changePlans = new Map();
  const approvals = new Map();
  const retryKeys = new Set();
  const canceledRuns = new Set();
  let projSeq = 2;

  const items = [
    { id: "item-1", project_uid: "prj-auth-1", label: "One" },
    { id: "item-2", project_uid: "prj-auth-2", label: "Two" },
    { id: "item-3", project_uid: "prj-auth-3", label: "Three" },
  ];

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    const reqId = req.headers["x-request-id"] || "req-mock-1";
    const locale = req.headers["x-nookrel-locale"] === "en" ? "en" : "zh-CN";

    const send = (status, body, extra = {}) => {
      res.writeHead(status, {
        "Content-Type": "application/json",
        "X-Request-Id": String(reqId),
        "Content-Language": locale,
        "X-RateLimit-Limit": String(RL_LIMIT),
        "X-RateLimit-Remaining": String(Math.max(0, RL_LIMIT - rlCount)),
        "X-RateLimit-Reset": "1760000060",
        ...extra,
      });
      res.end(JSON.stringify(body));
    };

    if (req.method === "GET" && url.pathname === "/api/v1/openapi.json") {
      send(200, {
        openapi: "3.1.0",
        info: { title: "Nookrel External Agent REST API", version: "1.0.0" },
        components: { securitySchemes: { bearerAuth: { type: "http", scheme: "bearer" } } },
        paths: {
          "/api/v1/ext/meta": { get: {} },
          "/api/v1/ext/projects/{project_uid}": { get: {} },
          "/api/v1/ext/search": { get: {} },
          "/api/v1/ext/projects/{project_uid}/progress": { get: {} },
          "/api/v1/ext/projects/{project_uid}/activity": { get: {} },
          "/api/v1/ext/projects/creation-requests": { post: {} },
          "/api/v1/ext/projects/{project_uid}/tasks": { get: {}, post: {} },
          "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}": { get: {}, patch: {} },
          "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/complete": { post: {} },
          "/api/v1/ext/projects/{project_uid}/tasks/{task_uid}/comments": { get: {}, post: {} },
          "/api/v1/ext/projects/{project_uid}/docs": { get: {}, post: {} },
          "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/blocks": { get: {} },
          "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/diff-preview": { post: {} },
          "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/local-edit": { post: {} },
          "/api/v1/ext/projects/{project_uid}/docs/{doc_uid}/versions": { get: {} },
          "/api/v1/ext/projects/{project_uid}/tables": { get: {}, post: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}": { get: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields": { post: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/relations": { post: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/formulas/validate": { post: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/formula": { put: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/views": { get: {}, post: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/query": { post: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/aggregate": { post: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/records/batch": { post: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/fields/{field_uid}/autofill/run": { post: {} },
          "/api/v1/ext/projects/{project_uid}/tables/{table_uid}/export": { get: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks": { get: {}, post: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/sheets": { get: {}, post: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/ranges/read": { post: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/ranges/write": { post: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/ranges/append": { post: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/ranges/format": { post: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/ranges/formula": { post: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/recalc": { post: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/verify": { post: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/versions": { get: {}, post: {} },
          "/api/v1/ext/projects/{project_uid}/workbooks/{workbook_uid}/export": { post: {} },
          "/api/v1/ext/projects/{project_uid}/files": { get: {} },
          "/api/v1/ext/projects/{project_uid}/files/{file_uid}/versions": { get: {} },
          "/api/v1/ext/projects/{project_uid}/files/upload-sessions": { post: {} },
          "/api/v1/ext/projects/{project_uid}/files/{file_uid}/download": { get: {} },
          "/api/v1/ext/projects/{project_uid}/files/{file_uid}/parse-status": { get: {} },
          "/api/v1/ext/projects/{project_uid}/ai/change-plans": { post: {} },
          "/api/v1/ext/projects/{project_uid}/ai/change-plans/{plan_uid}/submit-for-approval": { post: {} },
          "/api/v1/ext/projects/{project_uid}/ai/approvals/{approval_uid}": { get: {} },
          "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}": { get: {} },
          "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/cancel": { post: {} },
          "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/retry": { post: {} },
          "/api/v1/ext/projects/{project_uid}/ai/runs/{run_uid}/restore-request": { post: {} },
          "/api/v1/ext/projects/{project_uid}/resources/{kind}/{uid}/versions": { get: {} },
        },
      });
      return;
    }

    // Human confirmation routes (session cookie + CSRF only; Bearer agent blocked!)
    if (req.method === "POST" && /^\/api\/v1\/projects\/creation-requests\/[^/]+\/approve$/.test(url.pathname)) {
      const reqUid = url.pathname.split("/")[5];
      if (!String(req.headers.cookie || "").includes("human_ok=1") || !req.headers["x-csrf-token"]) {
        send(403, { code: "FORBIDDEN", message: "Human session required" });
        return;
      }
      let rawBody = "";
      req.on("data", (c) => (rawBody += c));
      req.on("end", () => {
        const parsed = JSON.parse(rawBody || "{}");
        const rec = creationReqs.get(reqUid);
        if (!rec) {
          send(404, { code: "NOT_FOUND", message: "Not found" });
          return;
        }
        const newProjUid = `prj-created-${projSeq++}`;
        rec.status = "approved";
        rec.created_project_uid = newProjUid;
        if (parsed.grant_agent_access) {
          authorizedProjects.add(newProjUid);
        }
        send(200, { request: rec });
      });
      return;
    }

    const auth = String(req.headers.authorization || "");
    if (!auth.startsWith("Bearer ")) {
      send(401, {
        code: "UNAUTHORIZED",
        message_id: "ext.auth.unauthorized",
        message: locale === "en" ? "Missing Bearer token" : "缺少 Bearer 令牌",
        locale,
        retryable: false,
        request_id: String(reqId),
      });
      return;
    }
    const token = auth.slice("Bearer ".length).trim();
    if (token === revokedTok) {
      send(401, {
        code: "TOKEN_REVOKED",
        message_id: "ext.auth.revoked",
        message: locale === "en" ? "Token revoked" : "令牌已吊销",
        locale,
        retryable: false,
        request_id: String(reqId),
      });
      return;
    }
    if (token === expiredTok) {
      send(401, {
        code: "TOKEN_EXPIRED",
        message_id: "ext.auth.expired",
        message: locale === "en" ? "Token expired" : "令牌已过期",
        locale,
        retryable: false,
        request_id: String(reqId),
      });
      return;
    }
    if (token === mcpTok || token === modelKey) {
      send(403, {
        code: "CHANNEL_MISMATCH",
        message_id: "ext.auth.channel_mismatch",
        message: locale === "en" ? "Channel mismatch" : "通道不匹配",
        locale,
        retryable: false,
        request_id: String(reqId),
      });
      return;
    }
    if (token !== validTok && token !== rlTok && token !== noCreateTok && token !== unapprovedTok && token !== noSchemaTok && token !== noExportTok && token !== noWorkbooksTok && token !== noDownloadTok) {
      send(401, {
        code: "UNAUTHORIZED",
        message_id: "ext.auth.invalid",
        message: locale === "en" ? "Invalid token" : "无效令牌",
        locale,
        retryable: false,
        request_id: String(reqId),
      });
      return;
    }
    if (token === rlTok) {
      rlCount += 1;
      if (rlCount > RL_LIMIT) {
        send(
          429,
          {
            code: "RATE_LIMITED",
            message_id: "ext.rate.limited",
            message: locale === "en" ? "Rate limit exceeded" : "请求过于频繁",
            locale,
            retryable: true,
            request_id: String(reqId),
          },
          { "Retry-After": "15", "X-RateLimit-Remaining": "0" },
        );
        return;
      }
    }

    if (req.method === "GET" && url.pathname === "/api/v1/ext/meta") {
      send(200, {
        api_version: "v1",
        channel: "rest",
        agent_uid: "agt_mock_1",
        token_uid: "tok_mock_1",
        locale,
        can_create_project: token === validTok,
      });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+$/.test(url.pathname)) {
      const puid = url.pathname.split("/")[5];
      if (!authorizedProjects.has(puid)) {
        send(404, { code: "NOT_FOUND", message_id: "ext.not_found", message: "Not Found", retryable: false, request_id: String(reqId) });
        return;
      }
      send(200, { project: { project_uid: puid, name: `Project ${puid}` } });
      return;
    }

    if (req.method === "GET" && url.pathname === "/api/v1/ext/search") {
      const puid = url.searchParams.get("project_uid");
      if (puid && !authorizedProjects.has(puid)) {
        send(404, { code: "NOT_FOUND", message_id: "ext.not_found", message: "Not Found", retryable: false, request_id: String(reqId) });
        return;
      }
      send(200, {
        query: url.searchParams.get("q") || "",
        items: [{ project_uid: "prj-auth-1", resource_kind: "task", title: "Visible Task" }],
        next_cursor: null,
        has_more: false,
        limit: 20,
      });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/progress$/.test(url.pathname)) {
      const puid = url.pathname.split("/")[5];
      if (!authorizedProjects.has(puid)) {
        send(404, { code: "NOT_FOUND", message_id: "ext.not_found", message: "Not Found", retryable: false, request_id: String(reqId) });
        return;
      }
      send(200, { progress: { scope: "project", total_top_tasks: 2 } });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/activity$/.test(url.pathname)) {
      const puid = url.pathname.split("/")[5];
      if (!authorizedProjects.has(puid)) {
        send(404, { code: "NOT_FOUND", message_id: "ext.not_found", message: "Not Found", retryable: false, request_id: String(reqId) });
        return;
      }
      send(200, { items: [{ entry_uid: "act_1", action: "task.created" }], next_cursor: null, has_more: false, limit: 2 });
      return;
    }

    if (req.method === "POST" && url.pathname === "/api/v1/ext/projects/creation-requests") {
      if (token === noCreateTok) {
        send(403, { code: "PROJECT_CREATE_FORBIDDEN", message_id: "ext.project.create_forbidden", message: "Forbidden", retryable: false, request_id: String(reqId) });
        return;
      }
      const idemKey = String(req.headers["idempotency-key"] || "");
      let rawBody = "";
      req.on("data", (c) => (rawBody += c));
      req.on("end", () => {
        if (idemKey && idemReqs.has(idemKey)) {
          send(200, { request: idemReqs.get(idemKey) });
          return;
        }
        const parsed = JSON.parse(rawBody || "{}");
        const rec = {
          request_uid: `pcr_${creationReqs.size + 1}`,
          name: parsed.name,
          status: "pending_human_confirmation",
          created_project_uid: null,
        };
        creationReqs.set(rec.request_uid, rec);
        if (idemKey) idemReqs.set(idemKey, rec);
        send(201, { request: rec });
      });
      return;
    }

    // --- T131 Mock Routes ---
    const readJsonBody = (cb) => {
      let raw = "";
      req.on("data", (c) => (raw += c));
      req.on("end", () => cb(JSON.parse(raw || "{}")));
    };

    if (/^\/api\/v1\/ext\/projects\/[^/]+\/tasks$/.test(url.pathname)) {
      const puid = url.pathname.split("/")[5];
      if (!authorizedProjects.has(puid)) {
        send(404, { code: "NOT_FOUND", message: "Not found" });
        return;
      }
      if (req.method === "GET") {
        send(200, { items: [...tasks.values()], next_cursor: null, has_more: false, limit: 50 });
        return;
      }
      if (req.method === "POST") {
        readJsonBody((body) => {
          if (token === unapprovedTok || body.approval_uid === "apr_rejected") {
            send(403, { code: "APPROVAL_REQUIRED", message_id: "ext.write.approval_required", message: "Approval required", retryable: false, request_id: String(reqId) });
            return;
          }
          const t = {
            task_uid: `tsk-${tasks.size + 1}`,
            project_uid: puid,
            title: body.title,
            status: body.status || "todo",
            assignee_kind: "human",
            version: 1,
          };
          tasks.set(t.task_uid, t);
          send(201, { task: t });
        });
        return;
      }
    }

    if (/^\/api\/v1\/ext\/projects\/[^/]+\/tasks\/[^/]+$/.test(url.pathname)) {
      const tuid = url.pathname.split("/")[7];
      const t = tasks.get(tuid);
      if (!t) {
        send(404, { code: "NOT_FOUND", message: "Not found" });
        return;
      }
      if (req.method === "GET") {
        send(200, { task: t });
        return;
      }
      if (req.method === "PATCH") {
        readJsonBody((body) => {
          if (body.expected_version !== t.version) {
            send(409, { code: "VERSION_CONFLICT", current_version: t.version, message: "Version conflict" });
            return;
          }
          if (body.title) t.title = body.title;
          t.version += 1;
          send(200, { task: t });
        });
        return;
      }
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/tasks\/[^/]+\/complete$/.test(url.pathname)) {
      const tuid = url.pathname.split("/")[7];
      const t = tasks.get(tuid);
      if (!t) {
        send(404, { code: "NOT_FOUND", message: "Not found" });
        return;
      }
      readJsonBody((body) => {
        if (t.assignee_kind === "agent") {
          send(409, { code: "AGENT_TASK_REQUIRES_DELIVERY_FLOW", message: "Agent task requires delivery flow" });
          return;
        }
        if (body.expected_version !== t.version) {
          send(409, { code: "VERSION_CONFLICT", current_version: t.version, message: "Version conflict" });
          return;
        }
        t.status = "done";
        t.version += 1;
        send(200, { task: t });
      });
      return;
    }

    if (/^\/api\/v1\/ext\/projects\/[^/]+\/tasks\/[^/]+\/comments$/.test(url.pathname)) {
      const tuid = url.pathname.split("/")[7];
      if (req.method === "GET") {
        send(200, { items: taskComments.get(tuid) || [], next_cursor: null, has_more: false, limit: 20 });
        return;
      }
      if (req.method === "POST") {
        readJsonBody((body) => {
          const list = taskComments.get(tuid) || [];
          const c = { comment_uid: `cmt_${list.length + 1}`, body: body.body };
          list.push(c);
          taskComments.set(tuid, list);
          send(201, { comment: c });
        });
        return;
      }
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/docs$/.test(url.pathname)) {
      readJsonBody((body) => {
        const docUid = `doc-${docs.size + 1}`;
        const blks = (body.blocks || []).map((b, i) => ({
          block_uid: `blk-${i + 1}`,
          block_type: b.block_type || "paragraph",
          content: b.content || [],
          content_hash: `hash-${JSON.stringify(b.content || [])}`,
          updated_version: 1,
        }));
        const d = { doc_uid: docUid, title: body.title, current_version: 1, blocks: blks, versions: [{ version: 1 }] };
        docs.set(docUid, d);
        send(201, { doc: d });
      });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/docs\/[^/]+$/.test(url.pathname)) {
      const duid = url.pathname.split("/")[7];
      const d = docs.get(duid);
      send(d ? 200 : 404, d ? { doc: d } : { code: "NOT_FOUND" });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/docs\/[^/]+\/blocks$/.test(url.pathname)) {
      const duid = url.pathname.split("/")[7];
      const d = docs.get(duid);
      send(d ? 200 : 404, d ? { doc_uid: duid, blocks: d.blocks } : { code: "NOT_FOUND" });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/docs\/[^/]+\/diff-preview$/.test(url.pathname)) {
      const duid = url.pathname.split("/")[7];
      const d = docs.get(duid);
      readJsonBody((body) => {
        send(200, {
          diff: {
            doc_uid: duid,
            base_version: d.current_version,
            next_version: d.current_version + 1,
            target_block_uids: (body.ops || []).map((o) => o.block_uid),
            untouched_block_uids: d.blocks.slice(1).map((b) => b.block_uid),
            diffs: [],
          },
        });
      });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/docs\/[^/]+\/local-edit$/.test(url.pathname)) {
      const duid = url.pathname.split("/")[7];
      const d = docs.get(duid);
      readJsonBody((body) => {
        if (body.expected_version !== d.current_version) {
          send(409, { code: "VERSION_CONFLICT", current_version: d.current_version, message: "Conflict" });
          return;
        }
        d.current_version += 1;
        for (const op of body.ops || []) {
          const blk = d.blocks.find((b) => b.block_uid === op.block_uid);
          if (blk && op.op === "update") {
            blk.content = op.content;
            blk.content_hash = `hash-${JSON.stringify(op.content)}`;
            blk.updated_version = d.current_version;
          }
        }
        d.versions.push({ version: d.current_version });
        send(200, { doc: d });
      });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/docs\/[^/]+\/versions$/.test(url.pathname)) {
      const duid = url.pathname.split("/")[7];
      const d = docs.get(duid);
      send(d ? 200 : 404, d ? { doc_uid: duid, versions: d.versions } : { code: "NOT_FOUND" });
      return;
    }

    // --- T132 Mock Routes ---
    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables$/.test(url.pathname)) {
      readJsonBody((body) => {
        if (token === noSchemaTok) {
          send(403, { code: "FORBIDDEN", message: "Missing table_schema grant" });
          return;
        }
        if (token === unapprovedTok) {
          send(403, { code: "APPROVAL_REQUIRED", message: "Approval required" });
          return;
        }
        const tuid = `tbl-${tables.size + 1}`;
        const flds = (body.fields || []).map((f, i) => ({
          field_uid: `fld-${tables.size + 1}-${i + 1}`,
          name: f.name,
          field_type: f.field_type,
        }));
        const t = { table_uid: tuid, name: body.name, fields: flds, views: [], schema_version: 1 };
        tables.set(tuid, t);
        tableRecords.set(tuid, []);
        send(201, { table: t });
      });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+$/.test(url.pathname)) {
      const tuid = url.pathname.split("/")[7];
      const t = tables.get(tuid);
      send(t ? 200 : 404, t ? { table: t } : { code: "NOT_FOUND" });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+\/fields$/.test(url.pathname)) {
      const tuid = url.pathname.split("/")[7];
      const t = tables.get(tuid);
      readJsonBody((body) => {
        const f = { field_uid: `fld-${tuid}-${t.fields.length + 1}`, name: body.name, field_type: body.field_type };
        t.fields.push(f);
        t.schema_version += 1;
        send(201, { field: f, schema_version: t.schema_version });
      });
      return;
    }

    if (req.method === "PATCH" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+\/fields\/[^/]+$/.test(url.pathname)) {
      const tuid = url.pathname.split("/")[7];
      const fuid = url.pathname.split("/")[9];
      const t = tables.get(tuid);
      const f = t.fields.find((x) => x.field_uid === fuid);
      readJsonBody((body) => {
        if (body.description) f.description = body.description;
        t.schema_version += 1;
        send(200, { field: f, schema_version: t.schema_version });
      });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+\/relations$/.test(url.pathname)) {
      readJsonBody((body) => {
        send(201, { relation: { relation_uid: "rel-1", target_table_uid: body.target_table_uid } });
      });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+\/formulas\/validate$/.test(url.pathname)) {
      readJsonBody((body) => {
        send(200, { validation: { valid: !String(body.expression || "").includes(body.field_uid || "__none__"), expression: body.expression } });
      });
      return;
    }

    if (req.method === "PUT" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+\/fields\/[^/]+\/formula$/.test(url.pathname)) {
      const fuid = url.pathname.split("/")[9];
      readJsonBody((body) => {
        if (String(body.expression || "").includes(fuid)) {
          send(400, { code: "VALIDATION_ERROR", message: "Circular formula" });
          return;
        }
        send(200, { validation: { valid: true, expression: body.expression } });
      });
      return;
    }

    if (/^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+\/views$/.test(url.pathname)) {
      const tuid = url.pathname.split("/")[7];
      const t = tables.get(tuid);
      if (req.method === "GET") {
        send(200, { views: t.views });
        return;
      }
      if (req.method === "POST") {
        readJsonBody((body) => {
          const v = { view_uid: `viw-${t.views.length + 1}`, name: body.name, view_type: body.view_type || "grid" };
          t.views.push(v);
          send(201, { view: v });
        });
        return;
      }
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+\/records\/batch$/.test(url.pathname)) {
      const tuid = url.pathname.split("/")[7];
      const recs = tableRecords.get(tuid) || [];
      readJsonBody((body) => {
        for (const op of body.ops || []) {
          if (op.op === "create") {
            recs.push({ record_uid: `rec-${recs.length + 1}`, version: 1, values: op.values || {} });
          } else if (op.op === "update") {
            const r = recs.find((x) => x.record_uid === op.record_uid);
            if (!r) {
              send(404, { code: "NOT_FOUND" });
              return;
            }
            if (op.expected_version !== r.version) {
              send(409, { code: "VERSION_CONFLICT", current_version: r.version });
              return;
            }
            r.values = { ...r.values, ...(op.values || {}) };
            r.version += 1;
          }
        }
        send(200, { batch: { succeeded_count: (body.ops || []).length } });
      });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+\/records\/query$/.test(url.pathname)) {
      const tuid = url.pathname.split("/")[7];
      send(200, { records: tableRecords.get(tuid) || [], total_matched: (tableRecords.get(tuid) || []).length });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+\/records\/aggregate$/.test(url.pathname)) {
      send(200, { aggregate: { engine_computed: true, currency_aggregates: [] } });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/tables\/[^/]+\/export$/.test(url.pathname)) {
      if (token === noExportTok) {
        send(403, { code: "FORBIDDEN", message: "Export denied" });
        return;
      }
      send(200, { export: { format: url.searchParams.get("format") || "csv", content: "name\nNodeA" } });
      return;
    }

    // --- T133 Mock Routes ---
    if (/^\/api\/v1\/ext\/projects\/[^/]+\/workbooks$/.test(url.pathname)) {
      if (token === noWorkbooksTok) {
        send(403, { code: "FORBIDDEN", message: "Missing workbooks grant" });
        return;
      }
      if (req.method === "GET") {
        send(200, { items: [...workbooks.values()], next_cursor: null, has_more: false, limit: 20 });
        return;
      }
      if (req.method === "POST") {
        readJsonBody((body) => {
          if (token === unapprovedTok) {
            send(403, { code: "APPROVAL_REQUIRED", message: "Approval required" });
            return;
          }
          const wbUid = `wb-${workbooks.size + 1}`;
          const sUid = `sht-${workbooks.size + 1}-1`;
          const wb = {
            workbook_uid: wbUid,
            name: body.name,
            current_version: 1,
            active_sheet_uid: sUid,
            sheets: [{ sheet_uid: sUid, name: "Sheet1" }],
            versions: [{ version: 1, label: "init" }],
            b2: "10",
          };
          workbooks.set(wbUid, wb);
          send(201, { workbook: wb });
        });
        return;
      }
    }

    if (/^\/api\/v1\/ext\/projects\/[^/]+\/workbooks\/[^/]+\/sheets$/.test(url.pathname)) {
      const wbUid = url.pathname.split("/")[7];
      const wb = workbooks.get(wbUid);
      if (req.method === "GET") {
        send(200, { workbook_uid: wbUid, current_version: wb.current_version, active_sheet_uid: wb.active_sheet_uid, sheets: wb.sheets });
        return;
      }
      if (req.method === "POST") {
        readJsonBody((body) => {
          const s = { sheet_uid: `sht-${wb.sheets.length + 1}`, name: body.name || "Sheet2" };
          wb.sheets.push(s);
          wb.current_version += 1;
          send(201, { workbook_uid: wbUid, current_version: wb.current_version, sheet: s });
        });
        return;
      }
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/workbooks\/[^/]+\/ranges\/write$/.test(url.pathname)) {
      const wbUid = url.pathname.split("/")[7];
      const wb = workbooks.get(wbUid);
      readJsonBody((body) => {
        if (body.expected_version !== undefined && body.expected_version !== wb.current_version) {
          send(409, { code: "VERSION_CONFLICT", current_version: wb.current_version });
          return;
        }
        wb.current_version += 1;
        send(200, { mutation: { workbook_uid: wbUid, version: wb.current_version, dataset_hash: "h1", cycles: [], updated_cells: 6 } });
      });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/workbooks\/[^/]+\/ranges\/read$/.test(url.pathname)) {
      const wbUid = url.pathname.split("/")[7];
      const wb = workbooks.get(wbUid);
      send(200, { range: { workbook_uid: wbUid, current_version: wb.current_version, rows: [[wb.b2]] } });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/workbooks\/[^/]+\/ranges\/append$/.test(url.pathname)) {
      const wbUid = url.pathname.split("/")[7];
      const wb = workbooks.get(wbUid);
      wb.current_version += 1;
      send(200, { append: { workbook_uid: wbUid, version: wb.current_version, appended_range: "A3:C3" } });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/workbooks\/[^/]+\/ranges\/(format|formula)$/.test(url.pathname)) {
      const wbUid = url.pathname.split("/")[7];
      const wb = workbooks.get(wbUid);
      wb.current_version += 1;
      send(200, { mutation: { workbook_uid: wbUid, version: wb.current_version } });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/workbooks\/[^/]+\/recalc$/.test(url.pathname)) {
      const wbUid = url.pathname.split("/")[7];
      const wb = workbooks.get(wbUid);
      wb.current_version += 1;
      send(200, { recalc: { job_id: "job-1", status: "succeeded", workbook_uid: wbUid, published_version: wb.current_version } });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/workbooks\/[^/]+\/verify$/.test(url.pathname)) {
      const wbUid = url.pathname.split("/")[7];
      const wb = workbooks.get(wbUid);
      send(200, { verification: { ok: true, workbook_uid: wbUid, current_version: wb.current_version, checked_count: 4, passed_count: 4, failed_count: 0, formula_error_cells: [] } });
      return;
    }

    if (/^\/api\/v1\/ext\/projects\/[^/]+\/workbooks\/[^/]+\/versions$/.test(url.pathname)) {
      const wbUid = url.pathname.split("/")[7];
      const wb = workbooks.get(wbUid);
      if (req.method === "GET") {
        send(200, { workbook_uid: wbUid, current_version: wb.current_version, versions: wb.versions });
        return;
      }
      if (req.method === "POST") {
        readJsonBody((body) => {
          const v = { version: wb.current_version, label: body.label || "snap" };
          wb.versions.push(v);
          send(201, { workbook_uid: wbUid, version: v });
        });
        return;
      }
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/workbooks\/[^/]+\/export$/.test(url.pathname)) {
      const wbUid = url.pathname.split("/")[7];
      const wb = workbooks.get(wbUid);
      if (token === noExportTok) {
        send(403, { code: "FORBIDDEN", message: "Export denied" });
        return;
      }
      readJsonBody((body) => {
        const fmt = body.format || "xlsx";
        const contentB64 = Buffer.from("PK\x03\x04mock-xlsx-payload").toString("base64");
        send(200, {
          export: {
            workbook_uid: wbUid,
            format: fmt,
            filename: `${wb.name}.${fmt}`,
            size_bytes: 20,
            content_base64: contentB64,
            calamine_verified: true,
            formula_count: 4,
            sheet_count: wb.sheets.length,
          },
        });
      });
      return;
    }

    // --- T134 Mock Routes ---
    if (req.method === "GET" && /^\/api\/v1\/ext\/result-refs\/[^/]+$/.test(url.pathname)) {
      const refUid = url.pathname.split("/")[5];
      if (refUid === "ref_expired") {
        send(410, { code: "RESULT_REF_EXPIRED", message: "Expired" });
        return;
      }
      send(200, { ref_uid: refUid, project_uid: "prj-auth-1", content_type: "application/json", payload: { steps: [] }, expires_at_ms: Date.now() + 60_000 });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/files\/upload-sessions$/.test(url.pathname)) {
      readJsonBody((body) => {
        if (token === unapprovedTok) {
          send(403, { code: "APPROVAL_REQUIRED", message: "Approval required" });
          return;
        }
        const suid = `ups_${uploadSessions.size + 1}`;
        const sess = { session_uid: suid, file_name: body.file_name, target_file_uid: body.target_file_uid || null, chunks: [] };
        uploadSessions.set(suid, sess);
        send(201, { session: { session_uid: suid, status: "open" } });
      });
      return;
    }

    if (req.method === "PUT" && /^\/api\/v1\/ext\/projects\/[^/]+\/files\/upload-sessions\/[^/]+\/chunks\/\d+$/.test(url.pathname)) {
      const suid = url.pathname.split("/")[8];
      const sess = uploadSessions.get(suid);
      const bufs = [];
      req.on("data", (c) => bufs.push(Buffer.from(c)));
      req.on("end", () => {
        sess.chunks.push(Buffer.concat(bufs));
        send(200, { session: { session_uid: suid, status: "uploading" } });
      });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/files\/upload-sessions\/[^/]+\/complete$/.test(url.pathname)) {
      const suid = url.pathname.split("/")[8];
      const sess = uploadSessions.get(suid);
      const data = Buffer.concat(sess.chunks);
      let rec = sess.target_file_uid ? files.get(sess.target_file_uid) : null;
      if (!rec) {
        const fuid = `fil_${files.size + 1}`;
        rec = { file_uid: fuid, name: sess.file_name, versions: [] };
        files.set(fuid, rec);
      }
      const verNo = rec.versions.length + 1;
      const vuid = `fver_${rec.file_uid}_${verNo}`;
      rec.versions.push({ version_uid: vuid, version_no: verNo, bytes: data });
      send(201, { file: { file_uid: rec.file_uid, version_uid: vuid, version_no: verNo, name: rec.name } });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/files$/.test(url.pathname)) {
      send(200, { items: [...files.values()].map((f) => ({ file_uid: f.file_uid, name: f.name })), next_cursor: null, has_more: false, limit: 20 });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/files\/[^/]+\/versions$/.test(url.pathname)) {
      const fuid = url.pathname.split("/")[7];
      const f = files.get(fuid);
      send(200, { file_uid: fuid, current_version: f.versions.length, versions: f.versions.map((v) => ({ version_uid: v.version_uid, version_no: v.version_no })) });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/files\/[^/]+\/parse-status$/.test(url.pathname)) {
      const fuid = url.pathname.split("/")[7];
      const f = files.get(fuid);
      send(200, { parse: { file_uid: fuid, version_no: f.versions.length, storage_status: "ready", parse_status: "succeeded" } });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/files\/[^/]+\/download$/.test(url.pathname)) {
      if (token === noDownloadTok) {
        send(403, { code: "FORBIDDEN", message: "No download grant" });
        return;
      }
      const fuid = url.pathname.split("/")[7];
      const f = files.get(fuid);
      const wantVuid = url.searchParams.get("version_uid");
      const ver = wantVuid ? f.versions.find((v) => v.version_uid === wantVuid) : f.versions[f.versions.length - 1];
      res.writeHead(200, {
        "Content-Type": "text/plain",
        "X-Request-Id": String(reqId),
        "X-File-Version": String(ver.version_no),
      });
      res.end(ver.bytes);
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/ai\/change-plans$/.test(url.pathname)) {
      readJsonBody((body) => {
        const puid = `pln_${changePlans.size + 1}`;
        const p = { plan_uid: puid, title: body.title, status: "draft" };
        changePlans.set(puid, p);
        send(201, { plan: p });
      });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/ai\/change-plans\/[^/]+\/submit-for-approval$/.test(url.pathname)) {
      const puid = url.pathname.split("/")[8];
      const p = changePlans.get(puid);
      p.status = "pending_approval";
      const auid = `apr_${approvals.size + 1}`;
      const a = { approval_uid: auid, plan_uid: puid, status: "pending" };
      approvals.set(auid, a);
      send(201, { plan: p, approval: a });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/ai\/approvals\/[^/]+$/.test(url.pathname)) {
      const auid = url.pathname.split("/")[8];
      send(200, { approval: approvals.get(auid) });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/ai\/runs\/[^/]+$/.test(url.pathname)) {
      const ruid = url.pathname.split("/")[8];
      send(200, {
        run: { run_uid: ruid, status: "partial_failed" },
        steps: [{ step_uid: "stp_1", status: "succeeded" }],
        total_steps: 2,
        next_step_cursor: "cur_1",
        has_more_steps: true,
        result_ref_uid: "ref_live_1",
      });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/ai\/runs\/[^/]+\/cancel$/.test(url.pathname)) {
      const ruid = url.pathname.split("/")[8];
      const already = canceledRuns.has(ruid);
      canceledRuns.add(ruid);
      send(200, { run: { run_uid: ruid, status: "canceled" }, already_canceled: already, canceled_steps_count: already ? 0 : 1 });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/ai\/runs\/[^/]+\/retry$/.test(url.pathname)) {
      const ruid = url.pathname.split("/")[8];
      readJsonBody((body) => {
        const key = body.idempotency_key || "";
        const replay = Boolean(key && retryKeys.has(key));
        if (key) retryKeys.add(key);
        send(200, { run: { run_uid: ruid, status: "succeeded" }, retried_step_uids: ["stp_2"], untouched_succeeded_step_uids: ["stp_1"], idempotent_replay: replay });
      });
      return;
    }

    if (req.method === "POST" && /^\/api\/v1\/ext\/projects\/[^/]+\/ai\/runs\/[^/]+\/restore-request$/.test(url.pathname)) {
      const ruid = url.pathname.split("/")[8];
      send(201, {
        restore_request: {
          run_uid: ruid,
          restore_plan_uid: "pln_restore_1",
          approval_uid: "apr_restore_1",
          approval_status: "pending",
          target_step_count: 1,
          direct_mutation_performed: false,
        },
      });
      return;
    }

    if (req.method === "GET" && /^\/api\/v1\/ext\/projects\/[^/]+\/resources\/[^/]+\/[^/]+\/versions$/.test(url.pathname)) {
      const kind = url.pathname.split("/")[7];
      const uid = url.pathname.split("/")[8];
      const f = files.get(uid);
      send(200, { resource_kind: kind, resource_uid: uid, current_version: f ? f.versions.length : 1, versions: f ? f.versions.map((v) => ({ version: v.version_no })) : [{ version: 1 }] });
      return;
    }

    if (req.method === "GET" && (url.pathname === "/api/v1/ext/projects" || url.pathname === "/api/v1/ext/ping-items")) {
      const limit = Number(url.searchParams.get("limit") ?? "20");
      const cursor = url.searchParams.get("cursor");
      if (!Number.isInteger(limit) || limit < 1 || limit > 100) {
        send(400, {
          code: "VALIDATION_ERROR",
          message_id: "ext.validation.limit",
          message: locale === "en" ? "Limit must be between 1 and 100" : "分页大小必须在 1 到 100 之间",
          locale,
          retryable: false,
          request_id: String(reqId),
        });
        return;
      }
      let offset = 0;
      if (cursor) {
        if (!/^off:\d+$/.test(cursor)) {
          send(400, {
            code: "VALIDATION_ERROR",
            message_id: "ext.validation.cursor",
            message: locale === "en" ? "Invalid cursor" : "无效游标",
            locale,
            retryable: false,
            request_id: String(reqId),
          });
          return;
        }
        offset = Number(cursor.slice(4));
      }
      const slice = items.slice(offset, offset + limit);
      const nextOffset = offset + slice.length;
      const hasMore = nextOffset < items.length;
      send(200, {
        items: slice,
        next_cursor: hasMore ? `off:${nextOffset}` : null,
        has_more: hasMore,
        limit,
      });
      return;
    }

    if (req.method === "POST" && url.pathname === "/api/v1/ext/echo-idempotent") {
      const idemKey = String(req.headers["idempotency-key"] || "").trim();
      let rawBody = "";
      req.on("data", (chunk) => {
        rawBody += chunk;
      });
      req.on("end", () => {
        if (!idemKey) {
          send(400, {
            code: "VALIDATION_ERROR",
            message_id: "ext.idempotency.missing",
            message: locale === "en" ? "Idempotency-Key required" : "缺少幂等键",
            locale,
            retryable: false,
            request_id: String(reqId),
          });
          return;
        }
        const existing = idemStore.get(idemKey);
        if (existing) {
          if (existing.rawBody !== rawBody) {
            send(409, {
              code: "IDEMPOTENCY_KEY_CONFLICT",
              message_id: "ext.idempotency.conflict",
              message: locale === "en" ? "Idempotency conflict" : "幂等键冲突",
              locale,
              retryable: false,
              request_id: String(reqId),
            });
            return;
          }
          send(
            200,
            { ...existing.resp, replayed: true },
            { "X-Idempotency-Replayed": "true" },
          );
          return;
        }
        const parsed = JSON.parse(rawBody || "{}");
        const resp = {
          echo_uid: `echo_${idemStore.size + 1}`,
          payload: parsed.payload ?? null,
          agent_uid: "agt_mock_1",
          replayed: false,
        };
        idemStore.set(idemKey, { rawBody, resp });
        send(200, resp);
      });
      return;
    }

    send(404, { code: "NOT_FOUND", message_id: "ext.not_found", message: "Not Found", retryable: false, request_id: String(reqId) });
  });

  const FETCH_BAD_PORTS = new Set([1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6697, 10080]);
  return new Promise((resolve) => {
    const tryListen = () => {
      server.listen(0, "127.0.0.1", () => {
        const addr = server.address();
        if (FETCH_BAD_PORTS.has(addr.port)) {
          server.close(() => tryListen());
          return;
        }
        resolve({
          server,
          baseUrl: `http://127.0.0.1:${addr.port}`,
          tokens: { validTok, rlTok, noCreateTok, unapprovedTok, noSchemaTok, noExportTok, noWorkbooksTok, noDownloadTok, revokedTok, expiredTok, mcpTok, modelKey },
        });
      });
    };
    tryListen();
  });
}

test("nk-rest-client verifies full T129 contract cleanly and redacts secrets", async () => {
  assert.equal(redactSecret("abcdefghijkl"), "abcd***kl");
  assert.equal(redactSecret(""), "<none>");

  const { server, baseUrl, tokens } = await startMockRestGateway();
  try {
    const summary = await verifyT129({
      baseUrl,
      token: tokens.validTok,
      revokedToken: tokens.revokedTok,
      expiredToken: tokens.expiredTok,
      mcpToken: tokens.mcpTok,
      modelKey: tokens.modelKey,
      rateLimitToken: tokens.rlTok,
    });
    assert.equal(summary.ok, true);
    assert.ok(summary.total_checks >= 20);

    const client = new NookrelRestClient({ baseUrl, token: tokens.validTok, locale: "en" });
    const meta = await client.getMeta();
    assert.equal(meta.status, 200);
    assert.equal(meta.json.locale, "en");

    const t130Summary = await verifyT130({
      baseUrl,
      token: tokens.validTok,
      authorizedProject: "prj-auth-1",
      unauthorizedProject: "prj-secret-999",
      canarySecret: "TOP_SECRET_CANARY",
      noCreateToken: tokens.noCreateTok,
      createToken: tokens.validTok,
      humanCookie: "human_ok=1",
      humanCsrf: "csrf-placeholder",
    });
    assert.equal(t130Summary.ok, true);
    assert.ok(t130Summary.total_checks >= 20);

    const t131Summary = await verifyT131({
      baseUrl,
      token: tokens.validTok,
      projectUid: "prj-auth-1",
      rejectedApprovalUid: "apr_rejected",
      unapprovedToken: tokens.unapprovedTok,
    });
    assert.equal(t131Summary.ok, true);
    assert.ok(t131Summary.total_checks >= 25);

    const t132Summary = await verifyT132({
      baseUrl,
      token: tokens.validTok,
      projectUid: "prj-auth-1",
      noSchemaToken: tokens.noSchemaTok,
      noExportToken: tokens.noExportTok,
      unapprovedToken: tokens.unapprovedTok,
    });
    assert.equal(t132Summary.ok, true);
    assert.ok(t132Summary.total_checks >= 30);

    const tmpXlsx = path.join(os.tmpdir(), `nk-t133-test-${Date.now()}.xlsx`);
    try {
      const t133Summary = await verifyT133({
        baseUrl,
        token: tokens.validTok,
        projectUid: "prj-auth-1",
        saveXlsxPath: tmpXlsx,
        noWorkbooksToken: tokens.noWorkbooksTok,
        noExportToken: tokens.noExportTok,
        unapprovedToken: tokens.unapprovedTok,
      });
      assert.equal(t133Summary.ok, true);
      assert.ok(t133Summary.total_checks >= 30);
      assert.equal(fs.existsSync(tmpXlsx), true);
    } finally {
      if (fs.existsSync(tmpXlsx)) fs.unlinkSync(tmpXlsx);
    }

    const t134Summary = await verifyT134({
      baseUrl,
      token: tokens.validTok,
      projectUid: "prj-auth-1",
      noDownloadToken: tokens.noDownloadTok,
      revokedDownloadToken: tokens.revokedTok,
      unapprovedToken: tokens.unapprovedTok,
      runUid: "run_1",
      cancelRunUid: "run_cancel_1",
      retryRunUid: "run_retry_1",
      restoreRunUid: "run_1",
      expiredRefUid: "ref_expired",
    });
    assert.equal(t134Summary.ok, true);
    assert.ok(t134Summary.total_checks >= 35);
  } finally {
    await new Promise((r) => server.close(r));
  }
});
